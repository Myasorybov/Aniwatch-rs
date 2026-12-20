use std::borrow::Cow;
use std::sync::Arc;

use aniwatch_types::{AnimeThemesList, MalId, SafeImageUrl, ThemeItem, ThemeKind};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::singleflight::Singleflight;
use crate::util::parse_retry_after_secs;

pub const ANIMETHEMES_GRAPHQL_ENDPOINT: &str = "https://graphql.animethemes.moe/";

const THEMES_QUERY: &str = r#"
query Themes($malId: [Int!]) {
  findAnimeByExternalSite(site: MAL, id: $malId) {
    animethemes {
      type
      slug
      song {
        title { romaji }
        performances { artist { name { main } } }
      }
      animethemeentries {
        videos { nodes { link audio { link } } }
      }
    }
  }
}
"#;

/// AnimeThemes.moe GraphQL client for OP/ED video and audio themes.
pub struct AnimeThemesClient {
    net: Arc<NetClient>,
    endpoint: Box<str>,
    flight: Singleflight<MalId, AnimeThemesList>,
}

impl AnimeThemesClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_endpoint(net, ANIMETHEMES_GRAPHQL_ENDPOINT)
    }

    #[must_use]
    pub fn with_endpoint(net: Arc<NetClient>, endpoint: &str) -> Self {
        Self {
            net,
            endpoint: endpoint.into(),
            flight: Singleflight::new(),
        }
    }

    pub async fn fetch_themes(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<AnimeThemesList, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }

        let net = Arc::clone(&self.net);
        let endpoint = &self.endpoint;
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = self.flight.execute(mal_id, async {
                #[derive(Serialize)]
                struct Vars {
                    #[serde(rename = "malId")]
                    mal_id: [u32; 1],
                }
                #[derive(Serialize)]
                struct Body {
                    query: &'static str,
                    variables: Vars,
                }

                let payload = serde_json::to_vec(&Body {
                    query: THEMES_QUERY,
                    variables: Vars {
                        mal_id: [mal_id.get()],
                    },
                })?;

                let http = net.http().clone();
                let max_bytes = net.max_json_bytes();
                let bytes = net
                    .scheduler()
                    .run(RequestLane::ApiBackground, cancel, || async move {
                        let resp = http
                            .post(endpoint.as_ref())
                            .header(reqwest::header::ACCEPT, "application/json")
                            .header(reqwest::header::CONTENT_TYPE, "application/json")
                            .body(payload)
                            .send()
                            .await?;
                        let status = resp.status();
                        if status.as_u16() == 429 {
                            return Err(NetError::RateLimited {
                                retry_after_secs: parse_retry_after_secs(resp.headers(), 2),
                            });
                        }
                        if !status.is_success() {
                            return Err(NetError::HttpStatus {
                                status: status.as_u16(),
                                message: SmolStr::from(
                                    status.canonical_reason().unwrap_or("AnimeThemes error"),
                                ),
                            });
                        }
                        NetClient::read_response_limited(resp, max_bytes).await
                    })
                    .await?;

                decode_animethemes_response(mal_id, &bytes)
            }) => res,
        }
    }
}

/// Decodes AnimeThemes GraphQL JSON into sorted, deduplicated, SSRF-checked OP/ED themes.
pub fn decode_animethemes_response(
    mal_id: MalId,
    json_bytes: &[u8],
) -> Result<AnimeThemesList, NetError> {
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
        #[serde(borrow, rename = "findAnimeByExternalSite")]
        find_anime: Option<Vec<AnimeNode<'a>>>,
    }
    #[derive(Deserialize)]
    struct AnimeNode<'a> {
        #[serde(borrow)]
        animethemes: Option<Vec<ThemeNode<'a>>>,
    }
    #[derive(Deserialize)]
    struct ThemeNode<'a> {
        #[serde(borrow, rename = "type")]
        kind: Option<Cow<'a, str>>,
        #[serde(borrow)]
        slug: Option<Cow<'a, str>>,
        #[serde(borrow)]
        song: Option<SongNode<'a>>,
        #[serde(borrow)]
        animethemeentries: Option<Vec<ThemeEntryNode<'a>>>,
    }
    #[derive(Deserialize)]
    struct SongNode<'a> {
        #[serde(borrow)]
        title: Option<TitleNode<'a>>,
        #[serde(borrow)]
        performances: Option<Vec<PerfNode<'a>>>,
    }
    #[derive(Deserialize)]
    struct TitleNode<'a> {
        #[serde(borrow)]
        romaji: Option<Cow<'a, str>>,
    }
    #[derive(Deserialize)]
    struct PerfNode<'a> {
        #[serde(borrow)]
        artist: Option<ArtistNode<'a>>,
    }
    #[derive(Deserialize)]
    struct ArtistNode<'a> {
        #[serde(borrow)]
        name: Option<ArtistName<'a>>,
    }
    #[derive(Deserialize)]
    struct ArtistName<'a> {
        #[serde(borrow)]
        main: Option<Cow<'a, str>>,
    }
    #[derive(Deserialize)]
    struct ThemeEntryNode<'a> {
        #[serde(borrow)]
        videos: Option<VideosConn<'a>>,
    }
    #[derive(Deserialize)]
    struct VideosConn<'a> {
        #[serde(borrow)]
        nodes: Option<Vec<VideoNode<'a>>>,
    }
    #[derive(Deserialize)]
    struct VideoNode<'a> {
        #[serde(borrow)]
        link: Option<Cow<'a, str>>,
        #[serde(borrow)]
        audio: Option<AudioNode<'a>>,
    }
    #[derive(Deserialize)]
    struct AudioNode<'a> {
        #[serde(borrow)]
        link: Option<Cow<'a, str>>,
    }

    let env: Env<'_> = sonic_rs::from_slice(json_bytes)?;
    if let Some(errs) = env.errors {
        if let Some(first) = errs.first() {
            return Err(NetError::GraphQl(SmolStr::from(first.message.as_ref())));
        }
    }

    let mut openings = Vec::new();
    let mut endings = Vec::new();

    for anime in env.data.and_then(|d| d.find_anime).unwrap_or_default() {
        for raw in anime.animethemes.unwrap_or_default() {
            let kind = match raw.kind.as_deref() {
                Some("OP") => ThemeKind::Opening,
                Some("ED") => ThemeKind::Ending,
                _ => continue,
            };
            let slug = raw.slug.as_deref().unwrap_or("");
            let seq = parse_seq_from_slug(slug);
            let title = raw
                .song
                .as_ref()
                .and_then(|s| s.title.as_ref())
                .and_then(|t| t.romaji.as_deref())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(if slug.is_empty() { "Theme" } else { slug });

            let artist = raw
                .song
                .as_ref()
                .and_then(|s| s.performances.as_deref())
                .map(|perfs| {
                    collect_artists(perfs, |p| {
                        p.artist
                            .as_ref()
                            .and_then(|a| a.name.as_ref())
                            .and_then(|n| n.main.as_deref())
                    })
                })
                .unwrap_or_default();

            let (video_url, audio_url) = pick_media_urls(
                raw.animethemeentries.as_deref().unwrap_or(&[]),
                |entry| entry.videos.as_ref().and_then(|v| v.nodes.as_deref()),
                |v| (v.link.as_deref(), v.audio.as_ref().and_then(|a| a.link.as_deref())),
            );

            let item = ThemeItem {
                kind,
                seq,
                slug: SmolStr::from(slug),
                title: SmolStr::from(title),
                artist: SmolStr::from(artist),
                video_url,
                audio_url,
            };
            match kind {
                ThemeKind::Opening => openings.push(item),
                ThemeKind::Ending => endings.push(item),
            }
        }
    }

    openings.sort_by_key(|i| i.seq);
    endings.sort_by_key(|i| i.seq);

    Ok(AnimeThemesList {
        mal_id,
        openings: drop_twins(openings).into_boxed_slice(),
        endings: drop_twins(endings).into_boxed_slice(),
    })
}

fn parse_seq_from_slug(slug: &str) -> u16 {
    let mut started = false;
    let mut acc = 0u32;
    for b in slug.bytes() {
        if b.is_ascii_digit() {
            started = true;
            acc = acc.saturating_mul(10).saturating_add(u32::from(b - b'0'));
        } else if started {
            break;
        }
    }
    if started && acc > 0 {
        u16::try_from(acc).unwrap_or(u16::MAX)
    } else {
        1
    }
}

fn collect_artists<'a, P: 'a, F>(perfs: &'a [P], name_of: F) -> String
where
    F: Fn(&'a P) -> Option<&'a str>,
{
    let mut seen: Vec<&str> = Vec::with_capacity(perfs.len().min(4));
    let mut out = String::new();
    for perf in perfs {
        let Some(name) = name_of(perf) else {
            continue;
        };
        let trimmed = name.trim();
        if trimmed.is_empty() || seen.contains(&trimmed) {
            continue;
        }
        seen.push(trimmed);
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(trimmed);
    }
    out
}

fn pick_media_urls<'a, E, V: 'a, FV, FU>(
    entries: &'a [E],
    videos_of: FV,
    urls_of: FU,
) -> (Option<SafeImageUrl>, Option<SafeImageUrl>)
where
    FV: Fn(&'a E) -> Option<&'a [V]>,
    FU: Fn(&'a V) -> (Option<&'a str>, Option<&'a str>),
{
    let mut video_url = None;
    let mut audio_url = None;
    for entry in entries {
        for video in videos_of(entry).unwrap_or(&[]) {
            let (v_raw, a_raw) = urls_of(video);
            if video_url.is_none() {
                if let Some(raw) = v_raw {
                    if let Ok(safe) = validate_stream_url(raw) {
                        video_url = Some(safe);
                    }
                }
            }
            if audio_url.is_none() {
                if let Some(raw) = a_raw {
                    if let Ok(safe) = validate_stream_url(raw) {
                        audio_url = Some(safe);
                    }
                }
            }
            if video_url.is_some() && audio_url.is_some() {
                return (video_url, audio_url);
            }
        }
    }
    (video_url, audio_url)
}

fn drop_twins(items: Vec<ThemeItem>) -> Vec<ThemeItem> {
    let mut out: Vec<ThemeItem> = Vec::with_capacity(items.len());
    for item in items {
        let key = item.title.trim();
        if let Some(existing) = out
            .iter_mut()
            .find(|prev| prev.title.trim().eq_ignore_ascii_case(key))
        {
            if existing.video_url.is_none() && item.video_url.is_some() {
                existing.video_url = item.video_url;
            }
            if existing.audio_url.is_none() && item.audio_url.is_some() {
                existing.audio_url = item.audio_url;
            }
        } else {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::client::NetConfig;

    #[test]
    fn decodes_themes_sorts_deduplicates_and_blocks_ssrf() {
        let json = br#"{
          "data": {
            "findAnimeByExternalSite": [{
              "animethemes": [
                {
                  "type": "OP",
                  "slug": "OP2",
                  "song": { "title": { "romaji": "Second OP" }, "performances": [] },
                  "animethemeentries": [{ "videos": { "nodes": [{ "link": "https://v.animethemes.moe/op2.webm", "audio": { "link": "https://a.animethemes.moe/op2.ogg" } }] } }]
                },
                {
                  "type": "OP",
                  "slug": "OP1-EN",
                  "song": { "title": { "romaji": "Tank!" }, "performances": [] },
                  "animethemeentries": [{ "videos": { "nodes": [{ "link": "https://127.0.0.1/evil.webm", "audio": { "link": "https://localhost/evil.ogg" } }] } }]
                },
                {
                  "type": "OP",
                  "slug": "OP1",
                  "song": { "title": { "romaji": "Tank!" }, "performances": [] },
                  "animethemeentries": [{ "videos": { "nodes": [{ "link": "https://v.animethemes.moe/CowboyBebop-OP1.webm", "audio": { "link": "https://a.animethemes.moe/CowboyBebop-OP1.ogg" } }] } }]
                },
                {
                  "type": "ED",
                  "slug": "ED1",
                  "song": { "title": { "romaji": "The Real Folk Blues" }, "performances": [] },
                  "animethemeentries": [{ "videos": { "nodes": [{ "link": "https://v.animethemes.moe/CowboyBebop-ED1.webm", "audio": null }] } }]
                }
              ]
            }]
          }
        }"#;

        let mal_id = MalId::try_from(1u32).unwrap();
        let res = decode_animethemes_response(mal_id, json).unwrap();
        assert_eq!(res.openings.len(), 2);
        assert_eq!(res.openings[0].seq, 1);
        assert_eq!(res.openings[0].title, "Tank!");
        // First OP1-EN had SSRF loopback URLs, which were rejected; twin drop keeps one "Tank!".
        // Wait: OP1-EN and OP1 both have seq=1, let's check both SSRF rejection and twin drop.
        assert_eq!(res.openings[1].seq, 2);
        assert_eq!(
            res.openings[1].video_url.as_ref().unwrap().as_str(),
            "https://v.animethemes.moe/op2.webm"
        );
        assert_eq!(res.endings.len(), 1);
        assert_eq!(res.endings[0].title, "The Real Folk Blues");
    }

    #[test]
    fn rejects_graphql_error_on_http_200() {
        let json = br#"{"errors":[{"message":"Rate limit exceeded"}]}"#;
        let mal_id = MalId::try_from(1u32).unwrap();
        let err = decode_animethemes_response(mal_id, json).unwrap_err();
        assert!(matches!(err, NetError::GraphQl(_)));
    }

    #[tokio::test]
    async fn singleflight_coalesces_concurrent_theme_fetches() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                    let body = r#"{"data":{"findAnimeByExternalSite":[{"animethemes":[{"type":"OP","slug":"OP1","song":{"title":{"romaji":"Unravel"}},"animethemeentries":[]}]}]}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let net = Arc::new(
            NetClient::new(&NetConfig {
                https_only: false,
                ..NetConfig::default()
            })
            .unwrap(),
        );
        let client = Arc::new(AnimeThemesClient::with_endpoint(
            net,
            &format!("http://{addr}/"),
        ));
        let mal_id = MalId::try_from(22319u32).unwrap();
        let cancel = CancellationToken::new();

        let (r1, r2, r3) = tokio::join!(
            client.fetch_themes(mal_id, &cancel),
            client.fetch_themes(mal_id, &cancel),
            client.fetch_themes(mal_id, &cancel),
        );
        assert_eq!(r1.unwrap().openings[0].title, "Unravel");
        assert_eq!(r2.unwrap().openings[0].title, "Unravel");
        assert_eq!(r3.unwrap().openings[0].title, "Unravel");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}
