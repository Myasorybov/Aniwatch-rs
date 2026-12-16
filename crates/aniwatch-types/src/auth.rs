use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::{OAuthToken, SafeImageUrl};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OAuthProvider {
    AniList = 0,
    Shikimori = 1,
}

const _: () = assert!(std::mem::size_of::<OAuthProvider>() == 1);

/// Public profile summary for a connected account. Never holds OAuth tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub provider: OAuthProvider,
    pub user_id: u64,
    pub username: SmolStr,
    pub avatar_url: Option<SafeImageUrl>,
    pub synced_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    pub anilist: Option<AccountProfile>,
    pub shikimori: Option<AccountProfile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSyncSummary {
    pub provider: OAuthProvider,
    pub imported: u32,
    pub pushed: u32,
    pub skipped: u32,
    pub synced_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectAccountRequest {
    AniListToken {
        token: OAuthToken,
    },
    AniListCode {
        client_id: SmolStr,
        client_secret: OAuthToken,
        code: OAuthToken,
        redirect_uri: Box<str>,
    },
    ShikimoriToken {
        token: OAuthToken,
        refresh_token: Option<OAuthToken>,
        expires_at_ms: Option<u64>,
    },
    ShikimoriCode {
        client_id: SmolStr,
        client_secret: OAuthToken,
        code: OAuthToken,
        redirect_uri: Box<str>,
    },
    ShikimoriNickname {
        nickname: SmolStr,
    },
}

const _: () = assert!(std::mem::size_of::<AccountSyncSummary>() <= 24);
