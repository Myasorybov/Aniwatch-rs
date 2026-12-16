use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{compiler_fence, Ordering};

use sha2::{Digest, Sha256};

use crate::error::StoreError;

const VAULT_VERSION: u8 = 1;
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 16;
const MAC_LEN: usize = 32;
const HEADER_LEN: usize = 1 + NONCE_LEN;
const MIN_CIPHERTEXT_LEN: usize = HEADER_LEN + MAC_LEN;

/// Lightweight authenticated encryption vault for OAuth tokens using SHA-256 CTR + HMAC-SHA256.
#[derive(Clone)]
pub struct TokenVault {
    key: [u8; KEY_LEN],
}

impl Drop for TokenVault {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.key);
    }
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned, mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

impl TokenVault {
    /// Loads or creates a 32-byte master key in `<db_dir>/.aniwatch_vault.key` with `0600` permissions on Unix.
    pub fn open_for_db(db_path: &Path) -> Result<Self, StoreError> {
        let dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir)?;
        let key_path = dir.join(".aniwatch_vault.key");

        match std::fs::read(&key_path) {
            Ok(mut bytes) if bytes.len() == KEY_LEN => {
                let mut key = [0u8; KEY_LEN];
                key.copy_from_slice(&bytes);
                zeroize_bytes(&mut bytes);
                return Ok(Self { key });
            }
            Ok(mut bytes) => {
                zeroize_bytes(&mut bytes);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }

        let key = generate_entropy_32()?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&key_path) {
            Ok(mut file) => {
                file.write_all(&key)?;
                file.sync_all()?;
                Ok(Self { key })
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let mut bytes = std::fs::read(&key_path)?;
                if bytes.len() != KEY_LEN {
                    zeroize_bytes(&mut bytes);
                    return Err(StoreError::Vault("invalid vault key file length"));
                }
                let mut existing = [0u8; KEY_LEN];
                existing.copy_from_slice(&bytes);
                zeroize_bytes(&mut bytes);
                Ok(Self { key: existing })
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Creates an ephemeral in-memory vault for isolated tests.
    #[must_use]
    pub fn ephemeral() -> Self {
        let mut key = [0u8; KEY_LEN];
        if getrandom::getrandom(&mut key).is_err() {
            // In-memory test fallback only if OS CSPRNG is unavailable.
            let mut hasher = Sha256::new();
            hasher.update(std::process::id().to_le_bytes());
            key.copy_from_slice(&hasher.finalize());
        }
        Self { key }
    }

    /// Encrypts `plaintext` into `v1 || nonce(16) || ciphertext || hmac_sha256(32)`.
    #[must_use]
    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        let nonce = next_nonce();
        let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + MAC_LEN);
        out.push(VAULT_VERSION);
        out.extend_from_slice(&nonce);

        let mut enc_key = derive_subkey(&self.key, b"enc");
        let mut mac_key = derive_subkey(&self.key, b"mac");

        xor_keystream(&enc_key, &nonce, plaintext, &mut out);
        let mac = hmac_sha256(&mac_key, &out);
        out.extend_from_slice(&mac);

        zeroize_bytes(&mut enc_key);
        zeroize_bytes(&mut mac_key);
        out
    }

    /// Verifies MAC in constant time and decrypts `blob`.
    pub fn decrypt(&self, blob: &[u8]) -> Result<Vec<u8>, StoreError> {
        if blob.len() < MIN_CIPHERTEXT_LEN || blob[0] != VAULT_VERSION {
            return Err(StoreError::Vault("invalid or unsupported token vault format"));
        }

        let mac_offset = blob.len() - MAC_LEN;
        let (body, tag) = blob.split_at(mac_offset);
        let mut mac_key = derive_subkey(&self.key, b"mac");
        let expected_mac = hmac_sha256(&mac_key, body);
        zeroize_bytes(&mut mac_key);
        if !ct_eq(&expected_mac, tag) {
            return Err(StoreError::Vault("token vault authentication failed"));
        }

        let nonce = &body[1..HEADER_LEN];
        let ciphertext = &body[HEADER_LEN..];
        let mut enc_key = derive_subkey(&self.key, b"enc");
        let mut plaintext = Vec::with_capacity(ciphertext.len());
        xor_keystream(&enc_key, nonce, ciphertext, &mut plaintext);
        zeroize_bytes(&mut enc_key);
        Ok(plaintext)
    }
}

fn next_nonce() -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    if getrandom::getrandom(&mut nonce).is_err() {
        static FALLBACK_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        let seq = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
    }
    nonce
}

fn generate_entropy_32() -> Result<[u8; KEY_LEN], StoreError> {
    let mut key = [0u8; KEY_LEN];
    getrandom::getrandom(&mut key).map_err(|_| StoreError::Vault("OS CSPRNG unavailable"))?;
    Ok(key)
}

fn derive_subkey(master: &[u8; KEY_LEN], domain: &[u8]) -> [u8; KEY_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(master);
    hasher.update(domain);
    let digest = hasher.finalize();
    let mut out = [0u8; KEY_LEN];
    out.copy_from_slice(&digest);
    out
}

fn xor_keystream(enc_key: &[u8; KEY_LEN], nonce: &[u8], input: &[u8], out: &mut Vec<u8>) {
    let mut counter: u32 = 0;
    for chunk in input.chunks(32) {
        let mut hasher = Sha256::new();
        hasher.update(enc_key);
        hasher.update(nonce);
        hasher.update(counter.to_le_bytes());
        let block = hasher.finalize();
        for (idx, b) in chunk.iter().enumerate() {
            out.push(b ^ block[idx]);
        }
        counter = counter.wrapping_add(1);
    }
}

fn hmac_sha256(key: &[u8; KEY_LEN], data: &[u8]) -> [u8; MAC_LEN] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (i, &k) in key.iter().enumerate() {
        ipad[i] ^= k;
        opad[i] ^= k;
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let outer_digest = outer.finalize();
    let mut mac = [0u8; MAC_LEN];
    mac.copy_from_slice(&outer_digest);
    mac
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
