use std::fmt::Write;

use aniwatch_net::{
    decode_animethemes_response, decode_ftor_link, decode_home_shelves, decode_release_json,
    decode_search_results, decode_shiki_cards, decode_shiki_comments, decode_shiki_detail,
    decode_titles_json, strip_shikimori_bbcode, validate_stream_url, verify_sha256, Singleflight,
};
use aniwatch_types::MalId;
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use sha2::{Digest, Sha256};

fn build_cards_json(count: usize) -> String {
    let mut out = String::from("[");
    for i in 1..=count {
        if i > 1 {
            out.push(',');
        }
        let _ = write!(
            out,
            r#"{{"id":{i},"idMal":{},"title":{{"romaji":"Anime {i}","english":"Anime EN {i}","native":"アニメ {i}"}},"coverImage":{{"medium":"https://s4.anilist.co/m/{i}.jpg","large":"https://s4.anilist.co/l/{i}.jpg","extraLarge":"https://s4.anilist.co/xl/{i}.jpg"}},"genres":["Action","Drama"],"episodes":12,"seasonYear":2025,"averageScore":84,"format":"TV"}}"#,
            i + 1000
        );
    }
    out.push(']');
    out
}

fn bench_net_hot_paths(c: &mut Criterion) {
    let shelf10 = build_cards_json(10);
    let home_json = format!(
        r#"{{"data":{{"trending":{{"pageInfo":{{"hasNextPage":true}},"media":{shelf10}}},"seasonal":{{"pageInfo":{{"hasNextPage":true}},"media":{shelf10}}},"popular":{{"pageInfo":{{"hasNextPage":true}},"media":{shelf10}}}}}}}"#
    );
    let search50 = format!(
        r#"{{"data":{{"Page":{{"pageInfo":{{"hasNextPage":true}},"media":{}}}}}}}"#,
        build_cards_json(50)
    );
    let themes_json = br#"{"data":{"findAnimeByExternalSite":[{"animethemes":[{"type":"OP","slug":"OP1","song":{"title":{"romaji":"Tank!"},"performances":[{"artist":{"name":{"main":"Seatbelts"}}}]},"animethemeentries":[{"videos":{"nodes":[{"link":"https://v.animethemes.moe/op1.webm","audio":{"link":"https://a.animethemes.moe/op1.ogg"}}]}}]},{"type":"ED","slug":"ED1","song":{"title":{"romaji":"The Real Folk Blues"},"performances":[{"artist":{"name":{"main":"Mai Yamane"}}}]},"animethemeentries":[]}]}]}}"#;
    let mal_id = MalId::try_from(1u32).unwrap();

    c.bench_function("sonic_parse_home_shelves_30_cards", |b| {
        b.iter(|| {
            let shelves = decode_home_shelves(black_box(home_json.as_bytes())).unwrap();
            black_box(shelves.len());
        });
    });

    c.bench_function("sonic_parse_search_50_cards", |b| {
        b.iter(|| {
            let res = decode_search_results(black_box(search50.as_bytes()), "anime".into()).unwrap();
            black_box(res.cards.len());
        });
    });

    c.bench_function("sonic_parse_animethemes", |b| {
        b.iter(|| {
            let res = decode_animethemes_response(mal_id, black_box(themes_json)).unwrap();
            black_box(res.openings.len());
        });
    });

    // Shikimori 50 cards
    let mut shiki_cards = String::from("[");
    for i in 1..=50u32 {
        if i > 1 {
            shiki_cards.push(',');
        }
        let _ = write!(
            shiki_cards,
            r#"{{"id":{i},"name":"Anime {i}","russian":"Аниме {i}","image":{{"original":"/system/animes/original/{i}.jpg","preview":"/system/animes/preview/{i}.jpg"}},"kind":"tv","score":"8.52","episodes":12,"aired_on":"2024-04-01"}}"#
        );
    }
    shiki_cards.push(']');
    c.bench_function("sonic_parse_shiki_cards_50", |b| {
        b.iter(|| {
            let t = decode_shiki_cards(black_box(shiki_cards.as_bytes()), "https://shikimori.io")
                .unwrap();
            black_box(t.len());
        });
    });

    // Shikimori detail + BBCode
    let shiki_detail = r#"{"id":52991,"name":"Sousou no Frieren","russian":"Фрирен","image":{"original":"/system/animes/original/52991.jpg"},"kind":"tv","score":"9.32","episodes":28,"duration":24,"aired_on":"2023-09-29","description":"История [character=1]Фрирен[/character] и [b]отряда[/b].","genres":[{"id":2,"name":"Adventure","russian":"Приключения"}],"studios":[{"id":11,"name":"Madhouse"}],"screenshots":[]}"#.as_bytes();
    c.bench_function("sonic_parse_shiki_detail", |b| {
        b.iter(|| {
            let d = decode_shiki_detail(black_box(shiki_detail), "https://shikimori.io").unwrap();
            black_box(d.card.id);
        });
    });

    // Shikimori 30 HTML-heavy comments
    let mut shiki_comments = String::from("[");
    for i in 1..=30u32 {
        if i > 1 {
            shiki_comments.push(',');
        }
        let _ = write!(
            shiki_comments,
            r#"{{"id":{i},"html_body":"<div class=\"b-comment\"><p>&laquo;Комментарий #{i}&raquo; &mdash; отличный сериал!</p><div class=\"b-replies\"><span>Ответ</span></div><br/><p>Второй абзац &amp; концовка.</p></div>","created_at":"2026-01-15T12:30:00+03:00","is_offtopic":false,"is_summary":false,"user":{{"nickname":"User{i}"}}}}"#
        );
    }
    shiki_comments.push(']');
    c.bench_function("sonic_parse_shiki_comments_30", |b| {
        b.iter(|| {
            let (c_list, _) = decode_shiki_comments(
                black_box(shiki_comments.as_bytes()),
                "https://shikimori.io",
                30,
            )
            .unwrap();
            black_box(c_list.len());
        });
    });

    let bbcode_sample = "[character=123]Фрирен[/character] — [b]сильнейший[/b] маг, победивший [spoiler]Короля демонов[/spoiler].";
    c.bench_function("shiki_strip_bbcode", |b| {
        b.iter(|| {
            let s = strip_shikimori_bbcode(black_box(bbcode_sample));
            black_box(s.len());
        });
    });

    // Aniliberty 24-ep release
    let mut ani_eps = String::from("[");
    for i in 1..=24u32 {
        if i > 1 {
            ani_eps.push(',');
        }
        let _ = write!(
            ani_eps,
            r#"{{"name":"Серия {i}","ordinal":{i},"duration":1440,"opening":{{"start":90,"stop":180}},"hls_480":"https://cache.libria.fun/480/{i}.m3u8","hls_720":"https://cache.libria.fun/720/{i}.m3u8","hls_1080":"https://cache.libria.fun/1080/{i}.m3u8"}}"#
        );
    }
    ani_eps.push(']');
    let ani_release = format!(
        r#"{{"id":9612,"alias":"frieren","name":{{"main":"Фрирен","english":"Frieren"}},"episodes":{ani_eps}}}"#
    );
    c.bench_function("aniliberty_decode_release_24eps", |b| {
        b.iter(|| {
            let r = decode_release_json(black_box(ani_release.as_bytes())).unwrap();
            black_box(r.episodes.len());
        });
    });

    // Kodik /ftor Caesar-shifted base64 decode (shift 18)
    let plain_url = b"//cloud.kodik-storage.com/useruploads/abc123/720p.mp4:hls:manifest.m3u8";
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for chunk in plain_url.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(B64[((n >> 18) & 63) as usize] as char);
        b64.push(B64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            b64.push(B64[((n >> 6) & 63) as usize] as char);
        } else {
            b64.push('=');
        }
        if chunk.len() > 2 {
            b64.push(B64[(n & 63) as usize] as char);
        } else {
            b64.push('=');
        }
    }
    // Shift by 8 so decoding tries shift 18 to recover (26 - 8 = 18)
    let ftor_encoded: String = b64
        .bytes()
        .map(|c| match c {
            b'A'..=b'Z' => (b'A' + (c - b'A' + 8) % 26) as char,
            b'a'..=b'z' => (b'a' + (c - b'a' + 8) % 26) as char,
            _ => c as char,
        })
        .collect();
    c.bench_function("kodik_decode_ftor_link", |b| {
        b.iter(|| {
            let url = decode_ftor_link(black_box(&ftor_encoded)).unwrap();
            black_box(url.len());
        });
    });

    // Dataset 10k titles JSON decode + 1 MiB SHA-256 verify
    let mut ds_titles = String::from(r#"{"v":1,"titles":["#);
    for i in 1..=10_000u32 {
        if i > 1 {
            ds_titles.push(',');
        }
        let _ = write!(ds_titles, r#"{{"id":{i},"russian":"Аниме #{i}"}}"#);
    }
    ds_titles.push_str("]}");
    c.bench_function("dataset_decode_titles_10k", |b| {
        b.iter(|| {
            let rows = decode_titles_json(black_box(ds_titles.as_bytes())).unwrap();
            black_box(rows.len());
        });
    });

    let sha_payload = vec![0x5Au8; 1024 * 1024];
    let digest = Sha256::digest(&sha_payload);
    let mut sha_hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut sha_hex, "{byte:02x}");
    }
    c.bench_function("dataset_verify_sha256_1mb", |b| {
        b.iter(|| {
            verify_sha256(black_box(&sha_payload), black_box(&sha_hex)).unwrap();
        });
    });

    c.bench_function("validate_stream_url_https", |b| {
        b.iter(|| {
            let u = validate_stream_url(black_box("https://cdn.example.com/hls/1080p/index.m3u8"))
                .unwrap();
            black_box(u);
        });
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sf = Singleflight::<u32, u64>::new();
    c.bench_function("singleflight_uncontended_exec", |b| {
        b.iter(|| {
            let v = rt.block_on(sf.execute(black_box(1), async { Ok(42u64) })).unwrap();
            black_box(v);
        });
    });
}

criterion_group!(benches, bench_net_hot_paths);
criterion_main!(benches);
