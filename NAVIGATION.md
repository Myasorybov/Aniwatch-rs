# NAVIGATION — Карта проекта Aniwatch-rs

> Назначение: точка входа для быстрого поиска любой спецификации, архитектуры, правила или целевого крейта без сканирования всего репозитория.

---

## 1. Быстрая маршрутизация по задаче

| Что нужно найти / сделать | Куда смотреть |
|---|---|
| Общие правила работы агента | [AGENTS.md](AGENTS.md) |
| Текущий прогресс, фазы 0–7 и следующий шаг | [PLAN.md](PLAN.md) |
| Архитектура слоёв и решения для медленной сети | [docs/architecture/overview.md](docs/architecture/overview.md) |
| Бюджеты запуска (`<50ms`), кадров, памяти, `criterion` и `dhat` | [docs/architecture/performance-and-sizes.md](docs/architecture/performance-and-sizes.md) |
| Контракт UI ↔ Core (GPUI `UiCommand`/`ViewportRange` и UniFFI Android) | [docs/architecture/ui-bridge.md](docs/architecture/ui-bridge.md) |
| Модель угроз, токены OAuth, сетевые границы и целостность датасета | [docs/architecture/security.md](docs/architecture/security.md) |
| Правила Rust: zero-copy, layout, `NonZero*`, запрет `dyn`/`async_trait` | [docs/rules/rust-performance.md](docs/rules/rust-performance.md) |
| Правила GPUI (`gpui-kit = "1.0.0"`): `Entity<T>`, `uniform_list`, `RenderImage`, frame budget | [docs/rules/gpui-performance.md](docs/rules/gpui-performance.md) |
| Валидация на границах, newtype, `TryFrom`, тесты инвариантов | [docs/rules/value-validation.md](docs/rules/value-validation.md) |
| Правила Android/Kotlin (Фаза 6): тонкий UI, Compose, UniFFI, Media3 | [docs/rules/android-thin-ui.md](docs/rules/android-thin-ui.md) |
| Запуск приложения из Android Studio | [android/README.md](android/README.md) |

---

## 2. Целевая структура репозитория

> Статус создания каждого узла отслеживается в [PLAN.md](PLAN.md).

| Область | Планируемый путь | Назначение | Статус |
|---|---|---|---|
| **Rust Workspace** | [Cargo.toml](Cargo.toml) | Единый workspace, профили релиза (`lto = "thin"`), clippy-гейты и `[workspace.dependencies]` | `[x]` Создан |
| Типы и контракты | `crates/aniwatch-types/` (`ids.rs`, `media.rs`, `soa.rs`, `video.rs`, `ui.rs`) | `NonZero*` ID (`MediaId`, `MalId`, `ImageId`), newtypes + `TryFrom`, SoA-таблицы (`MediaCardTable`, `CollectionTable`, `AiringTable`, `EpisodeTable`), видео-типы, `ViewportRange`, `UiCommand`, layout asserts | `[x]` Создан |
| Хранилище и кэш | `crates/aniwatch-store/` (`sqlite/{mod,schema,swr,media,blobs,collection,settings,dataset,downloads,history,oauth,tests}.rs`, `blob.rs`, `vault.rs`, `error.rs`) | SQLite WAL (миграции v5, SWR-кэш с ±20% джиттером, индекс `animori-data`, `downloaded_episodes`, `watch_positions`, коллекции, `TokenVault` OAuth, настройки), дисковый `BlobStore` с LRU-вытеснением | `[x]` Создан |
| Сеть и API-клиенты | `crates/aniwatch-net/` (`client.rs`, `singleflight.rs`, `scheduler.rs`, `hls_proxy.rs`, `anilist/{mod,queries,client,raw,decode,tests}.rs`, `shikimori.rs`, `dataset.rs`, `download.rs`, `aniliberty.rs`, `kodik.rs`, `animethemes.rs`, `oauth.rs`, `error.rs`) | `reqwest` + `rustls` (HTTP/2 + proxy), локальный HTTP/2 HLS-ускоритель (`HlsProxy`), singleflight coalescing, приоритетный планировщик с отменой, batched AniList GraphQL + 429, Shikimori mirror rotation, `animori-data`, HLS/HTTP загрузчик серий, Aniliberty, Kodik, AnimeThemes, OAuth | `[x]` Создан |
| Ядро приложения | `crates/aniwatch-core/` (`core/{mod,catalog,comments,downloads,video,prefetch,collection,auth,settings,tests}.rs`, `images.rs`, `events.rs`, `error.rs`) | `CoreHandle` / `AppCore`, SWR-оркестрация (`<50ms` старт), AniList → Shikimori circuit breaker, live proxy hot-reload, `ImagePipeline` + `update_viewport`, фоновый `sync_dataset()`, менеджер загрузок серий (`ffmpeg` + HTTP fallback), видео-источники, комментарии Shikimori, OAuth sync и прогресс просмотра | `[x]` Создан |
| Desktop UI (Liquid Glass) | `crates/aniwatch-desktop/` (`main.rs`, `build.rs`, `runtime.rs`, `player/{mod,egl_gl,libmpv_ffi,embedded,external}.rs`, `theme.rs`, `image_cache.rs`, `upscaler.rs`, `views/{shell/{mod,events,now_playing},home,catalog,library/{mod,lists,history,downloads,stats},calendar,genres,detail/{mod,hero,episodes,info,comments},player/{mod,controls,drawer},settings,card}.rs`) | Нативный GPU-интерфейс на `rust-glass = "0.4.0"` (`wgpu` + `winit` + `cosmic-text`) в стиле Apple `DESIGN.md` + Liquid Glass (Dark/Light/AMOLED): Spotlight-карусель и лента на главной, `TextEdit`/`Segmented` фильтры в каталоге, единая `Библиотека` (История/Списки/Загрузки/Статистика), виртуализация `CardGrid` и `show_rows`, SIMD `zune-jpeg` + `fast_image_resize` + NCNN Vulkan 2× апскейлер, встроенный `libmpv` плеер с автоскрытием HUD и внешний MPV IPC | `[x]` Создан |
| Мост UniFFI (Фаза 6) | `crates/aniwatch-ffi/` (`lib.rs`, `client.rs`, `types.rs`, `error.rs`, `bin/uniffi_bindgen.rs`) | Proc-macro экспорт в Kotlin (`FfiEventStream` → `Flow`/`StateFlow`, `suspend` команды, фид, прожектор, календарь, комментарии, загрузки, прокси, датасет), `BlobStore` файловый путь (без base64), `panic_hook`, `#![deny(unwrap_used/expect_used/panic)]` | `[x]` Создан |
| Android App (Фаза 6) | `android/` | Gradle-проект Kotlin + Jetpack Compose (`Home`, `Catalog`, `Library`, `Calendar`, `Detail`, `Settings`), edge-to-edge окрашивание системных баров и адаптация под IME-клавиатуру, `KeystoreBridge`, `SyncWorker`, Media3 ExoPlayer (PiP, мини-плеер, серии, дорожки, пропуск OP, жесты, офлайн-файлы, throttled progress) | `[x]` Создан |
| Скрипты и CI | [scripts/check-rust-rules.sh](scripts/check-rust-rules.sh), [scripts/convert-upscale-model.sh](scripts/convert-upscale-model.sh), [scripts/build-android-ffi.sh](scripts/build-android-ffi.sh) | Статический гейт на запрет `#[async_trait]`, `dyn Trait`, `SmolStr::new_inline`; конвертация ONNX → FP16 NCNN; сборка `cargo-ndk` + генерация Kotlin-биндингов (`<= 10 MiB`) | `[x]` Создан |

---

## 3. Общие элементы интерфейса

| Элемент | Desktop · `crates/aniwatch-desktop/src/` | Android · `android/app/src/main/java/dev/aniwatch/` |
|---|---|---|
| Цвета, отступы и типографика | `theme.rs` | `ui/theme/{Palette,Type,Theme}.kt` |
| Карточки, видимые строки и предзагрузка | `views/card.rs`, `views/home.rs`, `views/catalog.rs` | `ui/components/MediaCardItem.kt`, `ui/screens/{Home,Catalog}Screen.kt`, `ui/util/Format.kt`, `core/AniwatchViewModel.kt` |
| Жанры и подписи | `views/genres.rs`, `views/card.rs` | `ui/util/Format.kt` |
| Проверки сетки и подписей | тесты в `views/{card,home}.rs` | `android/app/src/test/java/dev/aniwatch/UiStateReducerTest.kt` |

## 4. Референс предметной логики (`Animori/`)

> **Только для изучения протоколов, GraphQL-запросов и доменных сценариев.** Код не копировать — переписывать чисто под стек Aniwatch-rs. Каталог `Animori/` исключён из Git через `.gitignore`.

| Что изучить | Путь в `Animori/` |
|---|---|
| AniList GraphQL (клиент, паузы, лимиты, полки, карточки, списки, расписание) | `Animori/packages/core/src/api/anilist*.ts`, `rate-limit.ts` |
| Shikimori API (история, списки, медиа, поиск, пользователь) | `Animori/packages/core/src/api/shikimori*.ts` |
| Источники видео и эндинги/опенинги | `Animori/packages/core/src/api/{kodik,aniliberty,animethemes,video-sources}.ts` |
| Датасет русских названий и карта MAL ↔ AniList | `Animori/packages/core/src/api/dataset.ts`, `Animori/packages/core/src/core/dataset-names.ts` |
| Сроки жизни кэша (TTL + ±20% джиттер) | `Animori/packages/core/src/core/cache-life.ts` |
| Прежние узкие места (для понимания, чего избегать) | `Animori/packages/core/src/core/{posters,banner-cache,db,store-chain}.ts`, `Animori/apps/windows/src/app/covers.ts` |
