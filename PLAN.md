# PLAN — План разработки Aniwatch-rs

## Resume Header
- **Current Phase:** Phases 0–7 complete (`rust-glass = "0.4.0"` Apple `DESIGN.md` + Liquid Glass Desktop Rewrite, Full SQLite+Blob Cache Clearing, Unified Library, Infinite Scroll Home & Catalog, Offline Episode Downloads, Cinema Player HUD, Tokio Thread-Safe Core)
- **Next Step:** End-to-end QA on physical Android device / desktop release packaging

---

## Общий интерфейс Android и десктопа

- [x] Согласовать палитры AMOLED, тёмной и светлой тем, подписи карточек, расположение рейтинга и статуса, прогресс просмотра и действия в карусели.
- [x] Использовать одну виртуализированную сетку на главной и в каталоге десктопа. Проверить видимый диапазон и предзагрузку на 10 000 карточках.
- [x] Убрать разбиение всей ленты на строки в Compose, синхронное чтение путей обложек и повторное хранение путей без учёта варианта изображения.
- [x] Согласовать фильтры по году и 18 основным жанрам и время ожидания при вводе поискового запроса.
- [ ] Проверить холодный запуск, прокрутку и переходы на физическом Android-устройстве и сравнить с десктопом на одинаковом наборе данных.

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
- [x] Add AniList/Shikimori OAuth account sync

---

## Phase 4: Video Sources & Playback
- [x] Implement Aniliberty API client & release matcher in `aniwatch-net` / `aniwatch-core`
- [x] Implement Kodik client with safe HTTPS/SSRF-guarded stream URL resolution and translation selection
- [x] Implement progressive video sources (`tokio::select!`), strict empty-source hiding, TTL stream cache + `PrefetchStream`, and speculative hover (`120ms`) / idle (`1000ms`) preloading
- [x] Implement AnimeThemes client (OP/ED video themes)
- [x] Implement Desktop playback integration (`MpvController` UNIX socket JSON IPC with 2s position polling & status bar)
- [x] Implement watch progress & episode tracking in SQLite (`watch_positions`, auto-mark watched at >=85% and advance `CollectionEntry.progress`)

---

## Phase 5: Performance Hardening & Verification
- [x] Add `criterion` benchmarks for hot paths (GraphQL response parsing with `sonic-rs`, SWR lookup, dataset lookup, `ViewportRange` diffing)
- [x] Add `dhat` heap allocation tests for hot paths (zero-copy parsing & image key lookup)
- [x] Verify slow-network behavior (simulated 3G/high-latency throttling): `<50ms` local-first boot, zero duplicate in-flight requests, scroll-away cancellation
- [x] Profile GPUI frame times (60/120fps budget) and memory footprint under heavy scrolling

---

## Phase 6: Android Thin UI (UniFFI + Jetpack Compose)
- [x] Create `crates/aniwatch-ffi` with UniFFI proc-macros (`Flow`/`StateFlow` snapshots, `suspend` commands, `BlobId`/URI media boundary, `panic_hook`, feed/spotlight/airing/comments/downloads/proxy/dataset APIs)
- [x] Set up `android/` Gradle project (Kotlin + Jetpack Compose) with `cargo-ndk` build (`arm64-v8a`, `x86_64`)
- [x] Настроить Gradle на JDK 21 и автоматическую сборку Rust и UniFFI при запуске из Android Studio. Проверить чистую и повторную сборки APK.
- [x] Implement mobile-adapted Compose screens with full desktop parity (`Home`, `Catalog`, `Library` [Lists/History/Downloads/Stats], `Calendar`, `Detail`, `Settings`), edge-to-edge painted system bars (AMOLED/Dark/Light + transparent hero + immersive player), and soft keyboard (`IME`) adaptation
- [x] Implement native `Media3` (ExoPlayer) video slot with PiP, mini-player (`NowPlayingBar`), episodes sheet, subtitles/audio tracks, OP skip, gestures, offline file playback, and throttled progress reporting
- [x] Verify `.so` size budget (`arm64-v8a` 6.65 MiB <= 10 MiB) and Android Gradle + unit test builds
