use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_types::{
    AccountProfile, CollectionEntry, MalId, MediaId, OAuthProvider, OAuthToken, SafeImageUrl,
    Score100, WatchStatus,
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::anilist::ANILIST_GRAPHQL_ENDPOINT;
use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::util::{parse_iso8601_unix_secs, parse_retry_after_secs, url_encode_component};

pub const ANILIST_OAUTH_AUTHORIZE: &str = "https://anilist.co/api/v2/oauth/authorize";
pub const ANILIST_OAUTH_BASE: &str = "https://anilist.co";
pub const SHIKIMORI_OAUTH_BASE: &str = "https://shikimori.one";

const VIEWER_QUERY_JSON: &[u8] = br#"{"query":"query { Viewer { id name avatar { medium } } }"}"#;

const ANILIST_COLLECTION_QUERY: &str = r#"
query ($userId: Int) {
  MediaListCollection(userId: $userId, type: ANIME) {
    lists {
      entries {
        mediaId
        status
        score(format: POINT_100)
        progress
        updatedAt
        media { idMal }
      }
    }
  }
}
"#;

const ANILIST_SAVE_ENTRY_MUTATION: &str = r#"
mutation SaveMediaListEntry($mediaId: Int, $status: MediaListStatus, $progress: Int, $scoreRaw: Int) {
  SaveMediaListEntry(mediaId: $mediaId, status: $status, progress: $progress, scoreRaw: $scoreRaw) {
    id
    mediaId
    status
    progress
    score(format: POINT_100)
    updatedAt
  }
}
"#;

/// Builds the AniList OAuth2 authorization URL for implicit or code grant.
#[must_use]
pub fn anilist_authorize_url(client_id: &str, redirect_uri: Option<&str>) -> String {
    match redirect_uri {
        Some(uri) if !uri.trim().is_empty() => format!(
            "{ANILIST_OAUTH_AUTHORIZE}?client_id={}&redirect_uri={}&response_type=code",
            url_encode_component(client_id),
            url_encode_component(uri),
        ),
        _ => format!(
            "{ANILIST_OAUTH_AUTHORIZE}?client_id={}&response_type=token",
            url_encode_component(client_id),
        ),
    }
}

/// Builds the Shikimori OAuth2 authorization URL.
#[must_use]
pub fn shikimori_authorize_url(client_id: &str, redirect_uri: &str) -> String {
    format!(
        "{SHIKIMORI_OAUTH_BASE}/oauth/authorize?client_id={}&redirect_uri={}&response_type=code&scope=user_rates",
        url_encode_component(client_id),
        url_encode_component(redirect_uri),
    )
}

/// OAuth2 and account-sync client for AniList and Shikimori.
pub struct OAuthClient {
    net: Arc<NetClient>,
    anilist_graphql: Box<str>,
    anilist_oauth_base: Box<str>,
    shikimori_base: Box<str>,
    shikimori_oauth_base: Box<str>,
}

impl OAuthClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self {
            net,
            anilist_graphql: ANILIST_GRAPHQL_ENDPOINT.into(),
            anilist_oauth_base: ANILIST_OAUTH_BASE.into(),
            shikimori_base: SHIKIMORI_OAUTH_BASE.into(),
            shikimori_oauth_base: SHIKIMORI_OAUTH_BASE.into(),
        }
    }

    #[must_use]
    pub fn with_endpoints(
        net: Arc<NetClient>,
        anilist_graphql: &str,
        anilist_oauth_base: &str,
        shikimori_base: &str,
        shikimori_oauth_base: &str,
    ) -> Self {
        Self {
            net,
            anilist_graphql: anilist_graphql.trim_end_matches('/').into(),
            anilist_oauth_base: anilist_oauth_base.trim_end_matches('/').into(),
            shikimori_base: shikimori_base.trim_end_matches('/').into(),
            shikimori_oauth_base: shikimori_oauth_base.trim_end_matches('/').into(),
        }
    }

    pub async fn exchange_anilist_code(
        &self,
        client_id: &str,
        client_secret: &OAuthToken,
        code: &OAuthToken,
        redirect_uri: &str,
        cancel: &CancellationToken,
    ) -> Result<OAuthToken, NetError> {
        #[derive(Serialize)]
        struct Body<'a> {
            grant_type: &'static str,
            client_id: &'a str,
            client_secret: &'a str,
            redirect_uri: &'a str,
            code: &'a str,
        }
        #[derive(Deserialize)]
        struct Resp {
            access_token: String,
        }

        let url = format!("{}/api/v2/oauth/token", self.anilist_oauth_base);
        let payload = serde_json::to_vec(&Body {
            grant_type: "authorization_code",
            client_id,
            client_secret: client_secret.expose_secret(),
            redirect_uri,
            code: code.expose_secret(),
        })?;
        let bytes = self.post_json(&url, None, payload, cancel).await?;
        let parsed: Resp = sonic_rs::from_slice(&bytes)?;
        Ok(OAuthToken::try_from(parsed.access_token)?)
    }

    pub async fn fetch_anilist_viewer(
        &self,
        token: &OAuthToken,
        cancel: &CancellationToken,
    ) -> Result<AccountProfile, NetError> {
        #[derive(Deserialize)]
        struct Env<'a> {
            #[serde(borrow)]
            data: Option<Data<'a>>,
            #[serde(borrow)]
            errors: Option<Vec<GqlErr<'a>>>,
        }
        #[derive(Deserialize)]
        struct GqlErr<'a> {
            #[serde(borrow)]
            message: Cow<'a, str>,
        }
        #[derive(Deserialize)]
        struct Data<'a> {
            #[serde(borrow, rename = "Viewer")]
            viewer: Option<Viewer<'a>>,
        }
        #[derive(Deserialize)]
        struct Viewer<'a> {
            id: u64,
            #[serde(borrow)]
            name: Option<Cow<'a, str>>,
            #[serde(borrow)]
            avatar: Option<Avatar<'a>>,
        }
        #[derive(Deserialize)]
        struct Avatar<'a> {
            #[serde(borrow)]
            medium: Option<Cow<'a, str>>,
        }

        let bytes = self
            .post_json(&self.anilist_graphql, Some(token), VIEWER_QUERY_JSON.to_vec(), cancel)
            .await?;
        let env: Env<'_> = sonic_rs::from_slice(&bytes)?;
        if let Some(errs) = env.errors {
            if let Some(first) = errs.first() {
                return Err(NetError::GraphQl(SmolStr::from(first.message.as_ref())));
            }
        }
        let viewer = env
            .data
            .and_then(|d| d.viewer)
            .ok_or_else(|| NetError::Decode(SmolStr::new_static("missing AniList Viewer")))?;
        let username = viewer
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(|| SmolStr::new(format!("user_{}", viewer.id)), SmolStr::from);
        let avatar_url = viewer
            .avatar
            .and_then(|a| a.medium)
            .and_then(|u| SafeImageUrl::try_from(u.as_ref()).ok());

        Ok(AccountProfile {
            provider: OAuthProvider::AniList,
            user_id: viewer.id,
            username,
            avatar_url,
            synced_at_ms: None,
        })
    }

    pub async fn fetch_anilist_collection(
        &self,
        user_id: u64,
        token: &OAuthToken,
        cancel: &CancellationToken,
    ) -> Result<Vec<CollectionEntry>, NetError> {
        #[derive(Serialize)]
        struct Vars {
            #[serde(rename = "userId")]
            user_id: u64,
        }
        #[derive(Serialize)]
        struct GqlReq {
            query: &'static str,
            variables: Vars,
        }
        #[derive(Deserialize)]
        struct Env<'a> {
            #[serde(borrow)]
            data: Option<Data<'a>>,
            #[serde(borrow)]
            errors: Option<Vec<GqlErr<'a>>>,
        }
        #[derive(Deserialize)]
        struct GqlErr<'a> {
            #[serde(borrow)]
            message: Cow<'a, str>,
        }
        #[derive(Deserialize)]
        struct Data<'a> {
            #[serde(borrow, rename = "MediaListCollection")]
            collection: Option<Collection<'a>>,
        }
        #[derive(Deserialize)]
        struct Collection<'a> {
            #[serde(borrow)]
            lists: Option<Vec<List<'a>>>,
        }
        #[derive(Deserialize)]
        struct List<'a> {
            #[serde(borrow)]
            entries: Option<Vec<RawEntry<'a>>>,
        }
        #[derive(Deserialize)]
        struct RawMedia {
            #[serde(rename = "idMal")]
            id_mal: Option<u32>,
        }
        #[derive(Deserialize)]
        struct RawEntry<'a> {
            #[serde(rename = "mediaId")]
            media_id: u32,
            #[serde(borrow)]
            status: Option<Cow<'a, str>>,
            score: Option<f64>,
            progress: Option<u32>,
            #[serde(rename = "updatedAt")]
            updated_at: Option<u64>,
            media: Option<RawMedia>,
        }

        let payload = serde_json::to_vec(&GqlReq {
            query: ANILIST_COLLECTION_QUERY,
            variables: Vars { user_id },
        })?;
        let bytes = self
            .post_json(&self.anilist_graphql, Some(token), payload, cancel)
            .await?;
        let env: Env<'_> = sonic_rs::from_slice(&bytes)?;
        if let Some(errs) = env.errors {
            if let Some(first) = errs.first() {
                return Err(NetError::GraphQl(SmolStr::from(first.message.as_ref())));
            }
        }

        let mut by_media: HashMap<u32, CollectionEntry> = HashMap::new();
        let lists = env
            .data
            .and_then(|d| d.collection)
            .and_then(|c| c.lists)
            .unwrap_or_default();

        for list in lists {
            for raw in list.entries.unwrap_or_default() {
                let Ok(media_id) = MediaId::try_from(raw.media_id) else {
                    continue;
                };
                let mal_id = raw
                    .media
                    .and_then(|m| m.id_mal)
                    .and_then(|v| MalId::try_from(v).ok());
                let status = map_anilist_status(raw.status.as_deref());
                let progress = u16::try_from(raw.progress.unwrap_or(0)).unwrap_or(u16::MAX);
                let score = raw
                    .score
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .and_then(|s| Score100::try_from(s.round().clamp(0.0, 100.0) as u8).ok());
                let updated_at_ms = raw.updated_at.unwrap_or(0).saturating_mul(1000);
                let entry = CollectionEntry {
                    media_id,
                    mal_id,
                    status,
                    progress,
                    score,
                    updated_at_ms,
                };
                by_media
                    .entry(raw.media_id)
                    .and_modify(|prev| {
                        if entry.updated_at_ms >= prev.updated_at_ms {
                            *prev = entry.clone();
                        }
                    })
                    .or_insert(entry);
            }
        }

        Ok(by_media.into_values().collect())
    }

    pub async fn push_anilist_entry(
        &self,
        token: &OAuthToken,
        entry: &CollectionEntry,
        cancel: &CancellationToken,
    ) -> Result<(), NetError> {
        #[derive(Serialize)]
        struct Vars {
            #[serde(rename = "mediaId")]
            media_id: u32,
            status: &'static str,
            progress: u16,
            #[serde(rename = "scoreRaw", skip_serializing_if = "Option::is_none")]
            score_raw: Option<u8>,
        }
        #[derive(Serialize)]
        struct GqlReq {
            query: &'static str,
            variables: Vars,
        }

        let payload = serde_json::to_vec(&GqlReq {
            query: ANILIST_SAVE_ENTRY_MUTATION,
            variables: Vars {
                media_id: entry.media_id.get(),
                status: to_anilist_status(entry.status),
                progress: entry.progress,
                score_raw: entry.score.map(Score100::get),
            },
        })?;
        let resp_bytes = self
            .post_json(&self.anilist_graphql, Some(token), payload, cancel)
            .await?;
        #[derive(Deserialize)]
        struct GqlErr<'a> {
            #[serde(borrow)]
            message: Cow<'a, str>,
        }
        #[derive(Deserialize)]
        struct ErrEnv<'a> {
            #[serde(borrow)]
            errors: Option<Vec<GqlErr<'a>>>,
        }
        if let Ok(env) = sonic_rs::from_slice::<ErrEnv<'_>>(&resp_bytes) {
            if let Some(first) = env.errors.and_then(|e| e.into_iter().next()) {
                return Err(NetError::GraphQl(SmolStr::from(first.message.as_ref())));
            }
        }
        Ok(())
    }

    pub async fn exchange_shikimori_code(
        &self,
        client_id: &str,
        client_secret: &OAuthToken,
        code: &OAuthToken,
        redirect_uri: &str,
        cancel: &CancellationToken,
    ) -> Result<(OAuthToken, Option<OAuthToken>, Option<u64>), NetError> {
        #[derive(Serialize)]
        struct Body<'a> {
            grant_type: &'static str,
            client_id: &'a str,
            client_secret: &'a str,
            code: &'a str,
            redirect_uri: &'a str,
        }
        #[derive(Deserialize)]
        struct Resp {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: Option<u64>,
        }

        let url = format!("{}/oauth/token", self.shikimori_oauth_base);
        let payload = serde_json::to_vec(&Body {
            grant_type: "authorization_code",
            client_id,
            client_secret: client_secret.expose_secret(),
            code: code.expose_secret(),
            redirect_uri,
        })?;
        let bytes = self.post_json(&url, None, payload, cancel).await?;
        let parsed: Resp = sonic_rs::from_slice(&bytes)?;
        let access = OAuthToken::try_from(parsed.access_token)?;
        let refresh = parsed
            .refresh_token
            .filter(|s| !s.trim().is_empty())
            .map(OAuthToken::try_from)
            .transpose()?;
        let expires_at_ms = parsed
            .expires_in
            .map(|secs| now_unix_ms().saturating_add(secs.saturating_mul(1000)));
        Ok((access, refresh, expires_at_ms))
    }

    pub async fn fetch_shikimori_whoami(
        &self,
        token: &OAuthToken,
        cancel: &CancellationToken,
    ) -> Result<AccountProfile, NetError> {
        let url = format!("{}/api/users/whoami", self.shikimori_base);
        let bytes = self.get_json(&url, Some(token), cancel).await?;
        decode_shiki_user(&bytes)
    }

    pub async fn find_shikimori_user_by_nick(
        &self,
        nick: &str,
        cancel: &CancellationToken,
    ) -> Result<AccountProfile, NetError> {
        let clean = clean_shiki_nick(nick);
        if clean.is_empty() {
            return Err(NetError::InvalidUrl("empty Shikimori nickname"));
        }
        let url = format!(
            "{}/api/users/{}?is_nickname=1",
            self.shikimori_base,
            url_encode_component(clean)
        );
        let bytes = self.get_json(&url, None, cancel).await?;
        decode_shiki_user(&bytes)
    }

    pub async fn fetch_shikimori_rates(
        &self,
        user_id: u64,
        token: Option<&OAuthToken>,
        cancel: &CancellationToken,
    ) -> Result<Vec<(MalId, CollectionEntry)>, NetError> {
        #[derive(Deserialize)]
        struct RateAnime {
            id: Option<u32>,
        }
        #[derive(Deserialize)]
        struct RateRow<'a> {
            #[serde(borrow)]
            status: Option<Cow<'a, str>>,
            score: Option<u8>,
            episodes: Option<u32>,
            #[serde(borrow)]
            updated_at: Option<Cow<'a, str>>,
            anime: Option<RateAnime>,
        }

        const LIMIT: usize = 1000;
        const MAX_PAGES: usize = 20;
        let mut out = Vec::new();

        for page in 1..=MAX_PAGES {
            let url = format!(
                "{}/api/users/{user_id}/anime_rates?limit={LIMIT}&page={page}",
                self.shikimori_base
            );
            let bytes = self.get_json(&url, token, cancel).await?;
            let rows: Vec<RateRow<'_>> = sonic_rs::from_slice(&bytes)?;
            let count = rows.len();
            if count == 0 {
                break;
            }
            for row in rows {
                let Some(raw_mal) = row.anime.and_then(|a| a.id) else {
                    continue;
                };
                let Ok(mal_id) = MalId::try_from(raw_mal) else {
                    continue;
                };
                let Some(media_id) = MediaId::try_from(raw_mal).ok() else {
                    continue;
                };
                let status = map_shiki_status(row.status.as_deref());
                let progress = u16::try_from(row.episodes.unwrap_or(0)).unwrap_or(u16::MAX);
                let score = row
                    .score
                    .filter(|s| *s > 0)
                    .and_then(|s| Score100::try_from(s.saturating_mul(10).min(100)).ok());
                let updated_at_ms = row
                    .updated_at
                    .as_deref()
                    .map_or(0, parse_iso8601_millis);

                out.push((
                    mal_id,
                    CollectionEntry {
                        media_id,
                        mal_id: Some(mal_id),
                        status,
                        progress,
                        score,
                        updated_at_ms,
                    },
                ));
            }
            if count < LIMIT {
                break;
            }
        }
        Ok(out)
    }

    pub async fn push_shikimori_rate(
        &self,
        user_id: u64,
        mal_id: MalId,
        token: &OAuthToken,
        entry: &CollectionEntry,
        cancel: &CancellationToken,
    ) -> Result<(), NetError> {
        #[derive(Serialize)]
        struct RatePayload {
            user_id: u64,
            target_id: u32,
            target_type: &'static str,
            status: &'static str,
            episodes: u16,
            #[serde(skip_serializing_if = "Option::is_none")]
            score: Option<u8>,
        }
        #[derive(Serialize)]
        struct Body {
            user_rate: RatePayload,
        }

        let url = format!("{}/api/v2/user_rates", self.shikimori_base);
        let payload = serde_json::to_vec(&Body {
            user_rate: RatePayload {
                user_id,
                target_id: mal_id.get(),
                target_type: "Anime",
                status: to_shiki_status(entry.status),
                episodes: entry.progress,
                score: entry.score.map(|s| (s.get() + 5) / 10),
            },
        })?;
        let _ = self.post_json(&url, Some(token), payload, cancel).await?;
        Ok(())
    }

    async fn post_json(
        &self,
        url: &str,
        token: Option<&OAuthToken>,
        body: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<Bytes, NetError> {
        self.send_json_request(reqwest::Method::POST, url, token, Some(body), cancel)
            .await
    }

    async fn get_json(
        &self,
        url: &str,
        token: Option<&OAuthToken>,
        cancel: &CancellationToken,
    ) -> Result<Bytes, NetError> {
        self.send_json_request(reqwest::Method::GET, url, token, None, cancel)
            .await
    }

    async fn send_json_request(
        &self,
        method: reqwest::Method,
        url: &str,
        token: Option<&OAuthToken>,
        body: Option<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Result<Bytes, NetError> {
        let http = self.net.http().clone();
        let url_owned = url.to_owned();
        let auth_header = token.map(|t| format!("Bearer {}", t.expose_secret()));
        let max_bytes = self.net.max_json_bytes();

        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async move {
                let mut req = http
                    .request(method, &url_owned)
                    .header(reqwest::header::ACCEPT, "application/json");
                if let Some(payload) = body {
                    req = req
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .body(payload);
                }
                if let Some(auth) = auth_header {
                    req = req.header(reqwest::header::AUTHORIZATION, auth);
                }
                let resp = req.send().await?;
                let status = resp.status();
                if status.as_u16() == 429 {
                    return Err(NetError::RateLimited {
                        retry_after_secs: parse_retry_after_secs(resp.headers(), 60),
                    });
                }
                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: SmolStr::from(
                            status.canonical_reason().unwrap_or("OAuth request failed"),
                        ),
                    });
                }
                NetClient::read_response_limited(resp, max_bytes).await
            })
            .await
    }
}

fn decode_shiki_user(json_bytes: &[u8]) -> Result<AccountProfile, NetError> {
    #[derive(Deserialize)]
    struct ShikiUser<'a> {
        id: u64,
        #[serde(borrow)]
        nickname: Option<Cow<'a, str>>,
        #[serde(borrow)]
        avatar: Option<Cow<'a, str>>,
    }

    let u: ShikiUser<'_> = sonic_rs::from_slice(json_bytes)?;
    let username = u
        .nickname
        .as_deref()
        .filter(|s| !s.is_empty())
        .map_or_else(|| SmolStr::new(format!("shiki_{}", u.id)), SmolStr::from);
    let avatar_url = u
        .avatar
        .as_deref()
        .and_then(|s| SafeImageUrl::try_from(s).ok());
    Ok(AccountProfile {
        provider: OAuthProvider::Shikimori,
        user_id: u.id,
        username,
        avatar_url,
        synced_at_ms: None,
    })
}

fn clean_shiki_nick(raw: &str) -> &str {
    let trimmed = raw.trim().trim_end_matches('/');
    let tail = trimmed.rsplit('/').next().unwrap_or("");
    tail.strip_prefix('@').unwrap_or(tail)
}

fn map_anilist_status(raw: Option<&str>) -> WatchStatus {
    match raw {
        Some("CURRENT") => WatchStatus::Watching,
        Some("REPEATING") => WatchStatus::Repeating,
        Some("COMPLETED") => WatchStatus::Completed,
        Some("PAUSED") => WatchStatus::Paused,
        Some("DROPPED") => WatchStatus::Dropped,
        _ => WatchStatus::Planning,
    }
}

const fn to_anilist_status(status: WatchStatus) -> &'static str {
    match status {
        WatchStatus::Watching => "CURRENT",
        WatchStatus::Completed => "COMPLETED",
        WatchStatus::Paused => "PAUSED",
        WatchStatus::Dropped => "DROPPED",
        WatchStatus::Planning => "PLANNING",
        WatchStatus::Repeating => "REPEATING",
    }
}

fn map_shiki_status(raw: Option<&str>) -> WatchStatus {
    match raw {
        Some("watching") => WatchStatus::Watching,
        Some("rewatching") => WatchStatus::Repeating,
        Some("completed") => WatchStatus::Completed,
        Some("on_hold") => WatchStatus::Paused,
        Some("dropped") => WatchStatus::Dropped,
        _ => WatchStatus::Planning,
    }
}

const fn to_shiki_status(status: WatchStatus) -> &'static str {
    match status {
        WatchStatus::Watching => "watching",
        WatchStatus::Completed => "completed",
        WatchStatus::Paused => "on_hold",
        WatchStatus::Dropped => "dropped",
        WatchStatus::Planning => "planned",
        WatchStatus::Repeating => "rewatching",
    }
}

fn parse_iso8601_millis(raw: &str) -> u64 {
    parse_iso8601_unix_secs(raw)
        .and_then(|s| u64::try_from(s.max(0)).ok())
        .map_or(0, |s| s.saturating_mul(1000))
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::client::NetConfig;

    async fn spawn_mock_oauth_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");

        let handle = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("POST /graphql") && req.contains("Viewer") {
                        r#"{"data":{"Viewer":{"id":777,"name":"AniTester","avatar":{"medium":"https://s4.anilist.co/avatar.png"}}}}"#
                    } else if first_line.contains("POST /graphql")
                        && req.contains("MediaListCollection")
                    {
                        r#"{"data":{"MediaListCollection":{"lists":[{"entries":[{"mediaId":1,"status":"COMPLETED","score":90,"progress":26,"updatedAt":1700000,"media":{"idMal":1}}]}]}}}"#
                    } else if first_line.contains("POST /graphql")
                        && req.contains("SaveMediaListEntry")
                    {
                        r#"{"data":{"SaveMediaListEntry":{"id":1,"mediaId":1,"status":"CURRENT","progress":5,"score":80,"updatedAt":1700001}}}"#
                    } else if first_line.contains("POST /oauth/token") {
                        r#"{"access_token":"shiki-tok-1","refresh_token":"shiki-ref-1","expires_in":3600}"#
                    } else if first_line.contains("GET /api/users/whoami") {
                        r#"{"id":888,"nickname":"ShikiTester","avatar":"https://shikimori.one/avatar.png"}"#
                    } else if first_line.contains("GET /api/users/888/anime_rates") {
                        r#"[{"status":"watching","score":8,"episodes":5,"updated_at":"2026-01-01T12:00:00Z","anime":{"id":1535}}]"#
                    } else if first_line.contains("POST /api/v2/user_rates") {
                        r#"{"id":1}"#
                    } else {
                        r#"{"error":"unknown"}"#
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        (base, handle)
    }

    #[tokio::test]
    async fn anilist_and_shikimori_oauth_roundtrip_over_mock_http() {
        let (base, _srv) = spawn_mock_oauth_server().await;
        let net = Arc::new(
            NetClient::new(&NetConfig {
                https_only: false,
                ..NetConfig::default()
            })
            .unwrap(),
        );
        let gql = format!("{base}/graphql");
        let oauth = OAuthClient::with_endpoints(net, &gql, &base, &base, &base);
        let cancel = CancellationToken::new();

        let al_token = OAuthToken::try_from("al-secret-token").unwrap();
        let profile = oauth.fetch_anilist_viewer(&al_token, &cancel).await.unwrap();
        assert_eq!(profile.user_id, 777);
        assert_eq!(profile.username, "AniTester");

        let al_list = oauth
            .fetch_anilist_collection(777, &al_token, &cancel)
            .await
            .unwrap();
        assert_eq!(al_list.len(), 1);
        assert_eq!(al_list[0].media_id.get(), 1);
        assert_eq!(al_list[0].score.unwrap().get(), 90);

        oauth
            .push_anilist_entry(&al_token, &al_list[0], &cancel)
            .await
            .unwrap();

        let code = OAuthToken::try_from("auth-code").unwrap();
        let secret = OAuthToken::try_from("client-sec").unwrap();
        let (shiki_tok, shiki_ref, exp) = oauth
            .exchange_shikimori_code("cid", &secret, &code, "urn:ietf:wg:oauth:2.0:oob", &cancel)
            .await
            .unwrap();
        assert_eq!(shiki_tok.expose_secret(), "shiki-tok-1");
        assert_eq!(shiki_ref.unwrap().expose_secret(), "shiki-ref-1");
        assert!(exp.is_some());

        let shiki_prof = oauth
            .fetch_shikimori_whoami(&shiki_tok, &cancel)
            .await
            .unwrap();
        assert_eq!(shiki_prof.user_id, 888);
        assert_eq!(shiki_prof.username, "ShikiTester");

        let rates = oauth
            .fetch_shikimori_rates(888, Some(&shiki_tok), &cancel)
            .await
            .unwrap();
        assert_eq!(rates.len(), 1);
        assert_eq!(rates[0].0.get(), 1535);
        assert_eq!(rates[0].1.status, WatchStatus::Watching);
        assert_eq!(rates[0].1.score.unwrap().get(), 80);

        oauth
            .push_shikimori_rate(888, rates[0].0, &shiki_tok, &rates[0].1, &cancel)
            .await
            .unwrap();
    }
}
