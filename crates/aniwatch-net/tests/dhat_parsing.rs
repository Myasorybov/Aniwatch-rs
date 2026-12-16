use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use aniwatch_net::{decode_home_shelves, decode_shiki_comments, encode_graphql_body_into, Singleflight};
use serde::Serialize;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn sonic_rs_parsing_and_reused_graphql_encode_buffer_allocations() {
    let mut cards = String::from("[");
    for i in 1..=10 {
        if i > 1 {
            cards.push(',');
        }
        let _ = write!(
            cards,
            r#"{{"id":{i},"idMal":{},"title":{{"romaji":"Anime {i}","english":"Anime EN {i}","native":"アニメ {i}"}},"coverImage":{{"medium":"https://s4.anilist.co/m/{i}.jpg","large":"https://s4.anilist.co/l/{i}.jpg","extraLarge":"https://s4.anilist.co/xl/{i}.jpg"}},"genres":["Action"],"episodes":12,"seasonYear":2025,"averageScore":84,"format":"TV"}}"#,
            i + 1000
        );
    }
    cards.push(']');
    let home_json = format!(
        r#"{{"data":{{"trending":{{"pageInfo":{{"hasNextPage":true}},"media":{cards}}},"seasonal":{{"pageInfo":{{"hasNextPage":true}},"media":{cards}}},"popular":{{"pageInfo":{{"hasNextPage":true}},"media":{cards}}}}}}}"#
    );

    #[derive(Serialize)]
    struct Vars {
        page: u16,
        per_page: u16,
    }
    let vars = Vars {
        page: 1,
        per_page: 20,
    };
    let mut body_buf = Vec::with_capacity(512);
    encode_graphql_body_into("query ($page: Int) { Page(page: $page) { id } }", &vars, &mut body_buf)
        .unwrap();

    // Verify steady-state GraphQL request encoding allocates 0 blocks.
    {
        let _profiler = dhat::Profiler::builder().testing().build();
        for _ in 0..100 {
            encode_graphql_body_into(
                "query ($page: Int) { Page(page: $page) { id } }",
                &vars,
                &mut body_buf,
            )
            .unwrap();
        }
        let stats = dhat::HeapStats::get();
        assert_eq!(
            stats.total_blocks, 0,
            "reused GraphQL body buffer should allocate 0 blocks, got {}",
            stats.total_blocks
        );
    }

    // Verify sonic-rs home shelves decode keeps allocations tightly bounded.
    {
        let _profiler = dhat::Profiler::builder().testing().build();
        let shelves = decode_home_shelves(home_json.as_bytes()).unwrap();
        assert_eq!(shelves.len(), 3);
        let stats = dhat::HeapStats::get();
        assert!(
            stats.max_bytes < 128 * 1024,
            "expected bounded peak heap for 30-card GraphQL decode, got {} bytes",
            stats.max_bytes
        );
    }

    // Verify Shikimori HTML comment decode keeps heap tightly bounded.
    {
        let shiki_comments = r#"[{"id":1,"html_body":"<p>&laquo;Привет&raquo; &mdash; тест</p><div class=\"b-replies\"><span>Reply</span></div>","created_at":"2026-01-01T00:00:00Z","user":{"nickname":"Tester"}}]"#.as_bytes();
        let _profiler = dhat::Profiler::builder().testing().build();
        let (comments, _) =
            decode_shiki_comments(shiki_comments, "https://shikimori.io", 10).unwrap();
        assert_eq!(comments.len(), 1);
        let stats = dhat::HeapStats::get();
        assert!(
            stats.max_bytes < 32 * 1024,
            "expected bounded peak heap for Shikimori comment decode, got {} bytes",
            stats.max_bytes
        );
    }

    // Verify uncontended Singleflight::execute performs 0 payload clones.
    {
        static CLONE_COUNT: AtomicUsize = AtomicUsize::new(0);
        #[derive(Debug)]
        struct Counted(u32);
        impl Clone for Counted {
            fn clone(&self) -> Self {
                CLONE_COUNT.fetch_add(1, Ordering::SeqCst);
                Self(self.0)
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let sf = Singleflight::<u32, Counted>::new();
        let res = rt.block_on(sf.execute(1, async { Ok(Counted(7)) })).unwrap();
        assert_eq!(res.0, 7);
        assert_eq!(
            CLONE_COUNT.load(Ordering::SeqCst),
            0,
            "uncontended Singleflight must not clone payload"
        );
    }
}
