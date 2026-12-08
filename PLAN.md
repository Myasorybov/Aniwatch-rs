# PLAN — План разработки Aniwatch-rs

## Resume Header
- **Current Phase:** Phase 0 — Foundation (Stage B: Workspace & Crate Skeleton)
- **Next Step:** Implement `aniwatch-core` (`CoreHandle`, `UiCommand` loop, SWR orchestration, viewport-priority image scheduler) and wire it to `aniwatch-desktop`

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
- [ ] Implement `crates/aniwatch-core`: `CoreHandle`, `UiCommand` loop, bounded channels (`mpsc`/`watch`), SWR orchestration
- [x] Implement `crates/aniwatch-desktop`: minimal `gpui = "0.2.2"` `Application` window booting `<50ms` from core snapshot (theme, shell, card, L1 image cache)

---

## Phase 1: Local-First Storage, SWR Engine & Batched API
- [ ] Implement SQLite SWR cache (`fresh` / `stale` / `miss`) with per-key ±20% TTL jitter (`cache-life` rules)
- [ ] Implement `animori-data` downloader (SHA-256 + gzip stream) and SQLite indexer (replace full-JSON startup parse with indexed `MAL <-> AniList` & Russian title lookups `<1ms`)
- [ ] Implement HTTP/2 AniList GraphQL client with compact queries (strip unused `tags`/`relations` from shelf cards) and multi-shelf query batching (`alias0: Page...`)
- [ ] Implement singleflight request coalescing + 429/backoff state persisted in SQLite
- [ ] Wire `<50ms` cold start: emit cached shelves/collection immediately on boot, revalidate stale entries in background

---

## Phase 2: Multi-Tier Image Pipeline & Viewport Priority
- [ ] Implement 3-tier image cache: L1 decoded `RenderImage` LRU (GPUI), L2 compressed disk `BlobStore` (bounded 256 MiB LRU, zero base64), L3 network
- [ ] Implement `ViewportRange` tracking from GPUI `uniform_list` to `aniwatch-core`
- [ ] Implement priority image scheduler: `Visible` > `Preload` (adjacent rows) > `Background`, with `CancellationToken` / dropped `Task` cancellation on scroll-away
- [ ] Implement smallest-variant-first loading (`medium` thumbnail before `large` cover/banner) with bounded concurrent download + decode slots (e.g. 4 network, 2–4 CPU decode)
- [ ] Implement per-card `Entity<CardState>` or targeted image-ready events (eliminate global reactive stamp invalidation)

---

## Phase 3: GPUI Desktop Core Screens
- [ ] Implement Home screen: hero banner + virtualized horizontal/vertical shelves (`uniform_list`)
- [ ] Implement Catalog & Search screen: filters, debounced search, infinite scroll `LoadMore`
- [ ] Implement Media Details screen: synopsis, Russian title from indexed dataset, episodes, recommendations, relations
- [ ] Implement User Lists / Collection screen (AniList / Shikimori sync + offline optimistic updates)
- [ ] Implement Settings screen: cache stats/eviction, network health, OAuth account connection (OS keyring)

---

## Phase 4: Video Sources & Playback
- [ ] Implement Aniliberty API client & release matcher in `aniwatch-net` / `aniwatch-core`
- [ ] Implement Kodik & AnimeThemes clients with safe URL/HTML parsing and mirror fallback
- [ ] Implement Desktop playback integration (embedded/external MPV IPC with position tracking & auto-next)
- [ ] Implement watch progress & episode tracking in SQLite + AniList/Shikimori mutation queue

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
