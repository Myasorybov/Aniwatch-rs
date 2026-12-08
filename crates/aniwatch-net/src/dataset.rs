use std::borrow::Cow;
use std::io::Read;
use std::sync::Arc;

use bytes::{Bytes, BytesMut};
use flate2::read::GzDecoder;
use reqwest::StatusCode;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;

pub const ANIMORI_DATA_RELEASE_BASE: &str =
    "https://github.com/foulnike/animori-data/releases/latest/download";

const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_COMPRESSED_DATASET_BYTES: usize = 8 * 1024 * 1024;
const MAX_DECOMPRESSED_DATASET_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetFileRef {
    pub name: Box<str>,
    #[serde(default)]
    pub bytes: u64,
    pub sha256: Box<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetManifest {
    #[serde(default)]
    pub version: u32,
    pub built_at: Box<str>,
    #[serde(default)]
    pub source: Box<str>,
    #[serde(default)]
    pub source_tag: Box<str>,
    #[serde(default)]
    pub license: Box<str>,
    pub files: Vec<DatasetFileRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetPayload {
    pub built_at: Box<str>,
    pub titles: Vec<(u32, SmolStr)>,
    pub mal_map: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatasetFetchResult {
    Unchanged,
    Updated {
        etag: Option<Box<str>>,
        payload: DatasetPayload,
    },
}

/// Client for fetching and stream-decompressing `animori-data` releases.
pub struct DatasetClient {
    net: Arc<NetClient>,
    base_url: Box<str>,
}

impl DatasetClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_base_url(net, ANIMORI_DATA_RELEASE_BASE)
    }

    #[must_use]
    pub fn with_base_url(net: Arc<NetClient>, base_url: impl Into<Box<str>>) -> Self {
        Self {
            net,
            base_url: base_url.into(),
        }
    }

    /// Checks `index.json` with `If-None-Match` and downloads + decompresses
    /// `titles-anime.json.gz` & `map-mal-anilist.json.gz` only when updated.
    pub async fn fetch_if_updated(
        &self,
        cached_etag: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<DatasetFetchResult, NetError> {
        let index_url = format!("{}/index.json", self.base_url.trim_end_matches('/'));
        let (status, etag, manifest_bytes) = self
            .get_bytes_with_etag(&index_url, cached_etag, MAX_MANIFEST_BYTES, cancel)
            .await?;

        if status == StatusCode::NOT_MODIFIED {
            return Ok(DatasetFetchResult::Unchanged);
        }

        let manifest: DatasetManifest = serde_json::from_slice(&manifest_bytes)?;
        if manifest.built_at.is_empty() {
            return Err(NetError::Decode(SmolStr::new_inline(
                "dataset manifest missing builtAt",
            )));
        }

        let titles_ref = manifest
            .files
            .iter()
            .find(|f| f.name.as_ref() == "titles-anime.json.gz")
            .ok_or_else(|| NetError::Decode(SmolStr::new_inline("missing titles-anime.json.gz")))?;
        let map_ref = manifest
            .files
            .iter()
            .find(|f| f.name.as_ref() == "map-mal-anilist.json.gz")
            .ok_or_else(|| {
                NetError::Decode(SmolStr::new_inline("missing map-mal-anilist.json.gz"))
            })?;

        let titles_url = format!("{}/{}", self.base_url.trim_end_matches('/'), titles_ref.name);
        let map_url = format!("{}/{}", self.base_url.trim_end_matches('/'), map_ref.name);

        let ((_, _, titles_gz), (_, _, map_gz)) = tokio::try_join!(
            self.get_bytes_with_etag(&titles_url, None, MAX_COMPRESSED_DATASET_BYTES, cancel),
            self.get_bytes_with_etag(&map_url, None, MAX_COMPRESSED_DATASET_BYTES, cancel),
        )?;

        verify_sha256(&titles_gz, &titles_ref.sha256)?;
        verify_sha256(&map_gz, &map_ref.sha256)?;

        let titles_json = gunzip_limited(&titles_gz, MAX_DECOMPRESSED_DATASET_BYTES)?;
        let map_json = gunzip_limited(&map_gz, MAX_DECOMPRESSED_DATASET_BYTES)?;

        let titles = decode_titles_json(&titles_json)?;
        let mal_map = decode_map_json(&map_json)?;

        Ok(DatasetFetchResult::Updated {
            etag,
            payload: DatasetPayload {
                built_at: manifest.built_at,
                titles,
                mal_map,
            },
        })
    }

    async fn get_bytes_with_etag(
        &self,
        url: &str,
        if_none_match: Option<&str>,
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<(StatusCode, Option<Box<str>>, Bytes), NetError> {
        let etag_hdr = if_none_match.map(str::to_owned);
        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let mut req = self.net.http().get(url);
                if let Some(tag) = etag_hdr.as_deref() {
                    if !tag.is_empty() {
                        req = req.header(reqwest::header::IF_NONE_MATCH, tag);
                    }
                }
                let mut resp = req.send().await?;
                let status = resp.status();
                if status == StatusCode::NOT_MODIFIED {
                    return Ok((status, None, Bytes::new()));
                }
                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: status.canonical_reason().unwrap_or("HTTP error").into(),
                    });
                }

                let etag = resp
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().into());

                if let Some(len) = resp.content_length() {
                    if len as usize > max_bytes {
                        return Err(NetError::ResponseTooLarge { limit: max_bytes });
                    }
                }

                let cap = resp
                    .content_length()
                    .and_then(|l| usize::try_from(l).ok())
                    .map_or(8192, |l| l.min(max_bytes));
                let mut buf = BytesMut::with_capacity(cap);
                while let Some(chunk) = resp.chunk().await? {
                    if buf.len().saturating_add(chunk.len()) > max_bytes {
                        return Err(NetError::ResponseTooLarge { limit: max_bytes });
                    }
                    buf.extend_from_slice(&chunk);
                }

                Ok((status, etag, buf.freeze()))
            })
            .await
    }
}

/// Verifies lowercase hex SHA-256 of `bytes` against `expected_hex`.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), NetError> {
    if expected_hex.is_empty() {
        return Ok(());
    }
    let digest = Sha256::digest(bytes);
    let mut actual = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut actual, "{b:02x}");
    }
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(NetError::IntegrityMismatch("dataset sha256 mismatch"))
    }
}

/// Stream-decompresses gzip bytes using `flate2::read::GzDecoder` with a strict output cap.
pub fn gunzip_limited(gz_bytes: &[u8], max_out: usize) -> Result<Vec<u8>, NetError> {
    let decoder = GzDecoder::new(gz_bytes);
    let mut out = Vec::with_capacity((gz_bytes.len() * 3).min(max_out));
    let mut limited = decoder.take(u64::try_from(max_out + 1).unwrap_or(u64::MAX));
    limited
        .read_to_end(&mut out)
        .map_err(|e| NetError::Decompress(SmolStr::from(e.to_string())))?;
    if out.len() > max_out {
        return Err(NetError::ResponseTooLarge { limit: max_out });
    }
    Ok(out)
}

/// Decodes `titles-anime.json` into `(mal_id, russian_title)` pairs (skipping empty Russian titles).
pub fn decode_titles_json(json_bytes: &[u8]) -> Result<Vec<(u32, SmolStr)>, NetError> {
    #[derive(Deserialize)]
    struct Payload<'a> {
        #[serde(default, borrow)]
        titles: Vec<Row<'a>>,
    }

    #[derive(Deserialize)]
    struct Row<'a> {
        id: u32,
        #[serde(default, borrow)]
        russian: Option<Cow<'a, str>>,
    }

    let parsed: Payload<'_> = serde_json::from_slice(json_bytes)?;
    let mut out = Vec::with_capacity(parsed.titles.len());
    for row in parsed.titles {
        if let Some(raw_ru) = row.russian {
            let ru = raw_ru.trim();
            if row.id > 0 && !ru.is_empty() {
                out.push((row.id, SmolStr::from(ru)));
            }
        }
    }
    Ok(out)
}

/// Decodes `map-mal-anilist.json` into `(mal_id, anilist_id)` pairs.
pub fn decode_map_json(json_bytes: &[u8]) -> Result<Vec<(u32, u32)>, NetError> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        pairs: Vec<[u32; 2]>,
    }

    let parsed: Payload = serde_json::from_slice(json_bytes)?;
    let mut out = Vec::with_capacity(parsed.pairs.len());
    for [mal_id, anilist_id] in parsed.pairs {
        if mal_id > 0 && anilist_id > 0 {
            out.push((mal_id, anilist_id));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::write::GzEncoder;
    use flate2::Compression;

    use super::*;

    #[test]
    fn decompresses_and_decodes_titles_and_mal_map_fixtures() {
        let titles_json = r#"{
          "v": 1,
          "tag": "2026-12-01",
          "builtAt": "2026-12-01T00:00:00Z",
          "count": 2,
          "titles": [
            { "id": 52991, "name": "Sousou no Frieren", "russian": "Провожающая в последний путь Фрирен", "kind": "tv" },
            { "id": 1, "name": "Cowboy Bebop", "russian": "", "kind": "tv" },
            { "id": 2, "name": "Null Title", "russian": null, "kind": "tv" }
          ]
        }"#
        .as_bytes();

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(titles_json).unwrap();
        let gz = enc.finish().unwrap();

        let raw = gunzip_limited(&gz, 1024 * 1024).unwrap();
        let titles = decode_titles_json(&raw).unwrap();
        assert_eq!(titles.len(), 1);
        assert_eq!(titles[0].0, 52991);
        assert_eq!(titles[0].1, "Провожающая в последний путь Фрирен");

        let map_json = br#"{ "v": 1, "pairs": [[52991, 154587], [0, 10]] }"#;
        let pairs = decode_map_json(map_json).unwrap();
        assert_eq!(pairs, vec![(52991, 154587)]);
    }

    #[test]
    fn gunzip_rejects_oversized_payload() {
        let data = vec![b'a'; 4096];
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&data).unwrap();
        let gz = enc.finish().unwrap();

        let err = gunzip_limited(&gz, 1024).unwrap_err();
        assert!(matches!(err, NetError::ResponseTooLarge { limit: 1024 }));
    }
}
