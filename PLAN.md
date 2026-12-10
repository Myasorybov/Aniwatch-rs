# PLAN — План разработки Aniwatch-rs

## Resume Header
- **Current Phase:** Phase 4 — Video Sources & Desktop UI complete (Phases 0–4 + SoA + Animori Desktop UI + Shikimori Fallback complete)
- **Next Step:** Phase 5 (Performance Hardening: `criterion` benchmarks, `dhat` allocation gates, slow-network & frame-budget profiling) and Phase 6 (Android Thin UI)

---

## Phase 0: Foundation (Stage A & Stage B)

### Stage A — Architecture, Rules & Planning
- [x] Initialize Git repository and configure `.gitignore` (`Animori/`, `/target`, `*.db*`, `.idea`, `.vscode`, `.DS_Store`)
- [x] Audit `Animori/` slow-internet and lazy-loading bottlenecks
- [x] Write [AGENTS.md](AGENTS.md) and [NAVIGATION.md](NAVIGATION.md)
- [x] Write architecture docs: [overview.md](docs/architecture/overview.md), [performance-and-sizes.md](docs/architecture/performance-and-sizes.md), [ui-bridge.md](docs/architecture/ui-bridge.md), [security.md](docs/architecture/security.md)
- [x] Write engineering rules: [rust-performance.md](docs/rules/rust-performance.md), [value-validation.md](docs/rules/value-validation.md), [android-thin-ui.md](docs/rules/android-thin-ui.md), [gpui-performance.md](docs/rules/gpui-performance.md)
- [x] Write `PLAN.md` with Resume Header and Phases 0–6

### Stage B — Workspace & Crate Skeleton
- [x] Configure root `Cargo.toml` workspace + release/lint profiles (`clippy::large_enum_variant`, `clippy::box_collection`, `clippy::redundant_clone`, `clippy::await_holding_lock`) and `[workspace.dependencies]`
- [x] Create `crates/aniwatch-types`: `NonZero*` IDs (`MediaId`, `MalId`, `ImageId`), validated newtypes (`TryFrom`), `ViewportRange`, `UiCommand`, `UiEvent`, `const assert` layout checks, and unit tests
- [x] Create compiling stubs for `crates/aniwatch-store`, `crates/aniwatch-net`, `crates/aniwatch-core`, `crates/aniwatch-desktop`
- [x] Add `scripts/check-rust-rules.sh` (static gate banning `#[async_trait]` and `dyn Trait`) and verify `cargo test -p aniwatch-types` + `cargo clippy --workspace --all-targets -- -D warnings`
- [x] Implement `crates/aniwatch-store`: SQLite WAL connection pool, schema migrations, SWR cache table, `BlobStore` / poster disk store
- [x] Implement `crates/aniwatch-net`: `reqwest` (`rustls`, HTTP/2), singleflight coalescing, adaptive rate-limiter
- [x] Implement `crates/aniwatch-core`: `CoreHandle`, `UiCommand` loop, bounded channels (`mpsc`/`watch`), SWR orchestration
- [x] Implement `crates/aniwatch-desktop`: minimal `gpui = "0.2.2"` `Application` window booting `<50ms` from core snapshot (theme, shell, card, L1 image cache)

---

## Phase 1: Local-First Storage, SWR Engine & Batched API
- [x] Implement SQLite SWR cache (`fresh` / `stale` / `miss`) with per-key ±20% TTL jitter (`cache-life` rules)
- [x] Implement `animori-data` downloader (SHA-256 + gzip stream) and SQLite indexer (replace full-JSON startup parse with indexed `MAL <-> AniList` & Russian title lookups `<1ms`)
- [x] Implement HTTP/2 AniList GraphQL client with compact queries (strip unused `tags`/`relations` from shelf cards) and multi-shelf query batching (`alias0: Page...`)
- [x] Implement singleflight request coalescing + 429/backoff state persisted in SQLite
- [x] Wire `<50ms` cold start: emit cached shelves/collection immediately on boot, revalidate stale entries in background

---

## Phase 2: Multi-Tier Image Pipeline & Viewport Priority
- [x] Implement 3-tier image cache: L1 decoded `RenderImage` LRU (GPUI), L2 compressed disk `BlobStore` (bounded 256 MiB LRU, zero base64), L3 network
- [x] Implement `ViewportRange` tracking from GPUI `uniform_list` to `aniwatch-core`
- [x] Implement priority image scheduler: `Visible` > `Preload` (adjacent rows) > `Background`, with `CancellationToken` / dropped `Task` cancellation on scroll-away
- [x] Implement smallest-variant-first loading (`medium` thumbnail before `large` cover/banner) with bounded concurrent download + decode slots (4 network, bounded CPU decode)
- [x] Implement SIMD image pipeline (`zune-jpeg` direct BGRA decode + `fast_image_resize` SIMD scaling) + optional tiled NCNN Vulkan/CPU 2× upscaler (`2x_adore_renarchi_fp16`, toggleable in Settings)
- [x] Implement per-card `Entity<MediaCardView>` targeted updates (eliminate global reactive stamp invalidation)

---

## Phase 3: GPUI Desktop Core Screens
- [x] Implement Home screen: virtualized `uniform_list` shelves (Trending/Popular/Top/Airing/Calendar/Continue) with `ViewportRange` reporting
- [x] Implement Catalog & Search screen: format filters, debounced search (`Task` cancellation), virtualized results grid
- [x] Implement Media Details screen: Hero banner, `AL`/`SH` ratings, synopsis, episodes, franchise (`related`), `characters`, Add/Edit/Remove My List controls
- [x] Implement User Lists / Collection screen: offline-first tabs (`Смотрю`/`Пересматриваю`/`В планах`/`Просмотрено`/`Отложено`/`Брошено`), `+1` episode, sort & grid/list toggle, SQLite persistence
- [x] Implement Statistics (`views/stats.rs`) & Watch History (`views/history.rs`) screens over SoA `CollectionTable` and `WatchHistoryEntry`
- [x] Implement Settings screen: 3-column Animori layout, Dark/Light/AMOLED skins, catalog source (`Auto`/`Shikimori`/`AniList`), disk cache stats + Clear Cache, live proxy hot-reload + `ProxyDiagnostics`, live `NetHealth` + circuit-breaker reset
- [x] Implement Shikimori API mirror rotation (`shikimori.{one,io,rip}`) + 5-min AniList circuit-breaker automatic regional failover
- [x] Russian title dataset (`animori-data`) integration across Home, Catalog, Calendar, Lists, History, and Details (with `prefer_russian_titles` toggle)
- [ ] Add AniList/Shikimori OAuth account sync

---

## Phase 4: Video Sources & Playback
- [x] Implement Aniliberty API client & release matcher in `aniwatch-net` / `aniwatch-core`
- [x] Implement Kodik client with safe HTTPS/SSRF-guarded stream URL resolution and translation selection
- [x] Implement progressive video sources (`tokio::select!`), strict empty-source hiding, TTL stream cache + `PrefetchStream`, and speculative hover (`120ms`) / idle (`1000ms`) preloading
- [ ] Implement AnimeThemes client (OP/ED video themes)
- [x] Implement Desktop playback integration (`MpvController` UNIX socket JSON IPC with 2s position polling & status bar)
- [x] Implement watch progress & episode tracking in SQLite (`watch_positions`, auto-mark watched at >=85% and advance `CollectionEntry.progress`)

---

## Phase 5: Performance Hardening & Verification
- [ ] Add `criterion` benchmarks for hot paths (GraphQL response parsing with `sonic-rs`, SWR lookup, dataset lookup, `ViewportRange` diffing)
- [ ] Add `dhat` heap allocation tests for hot paths (zero-copy parsing & image key lookup)
- [ ] Verify slow-network behavior (simulated 3G/high-latency throttling): `<50ms` local-first boot, zero duplicate in-flight requests, scroll-away cancellation
- [ ] Profile GPUI frame times (60/120fps budget) and memory footprint under heavy scrolling

---

## Phase 6: Android Thin UI (UniFFI + Jetpack Compose)
- [ ] Create `crates/aniwatch-ffi` with UniFFI proc-macros (`Flow`/`StateFlow` snapshots, `suspend` commands, `BlobId`/URI media boundary, `panic_hook`)
- [ ] Set up `android/` Gradle project (Kotlin + Jetpack Compose) with `cargo-ndk` build (`arm64-v8a`, `x86_64`)
- [ ] Implement thin Compose screens (Home, Search, Details, Lists, Settings) consuming `aniwatch-ffi`
- [ ] Implement native `Media3` (ExoPlayer) video slot with PiP, subtitles, audio tracks, and throttled progress reporting
- [ ] Verify `.so` size budget and end-to-end Android performance
