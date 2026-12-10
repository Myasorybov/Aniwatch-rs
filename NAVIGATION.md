# NAVIGATION — Карта проекта Aniwatch-rs

> Назначение: точка входа для быстрого поиска любой спецификации, архитектуры, правила, целевого крейта или референса в `Animori/` без сканирования всего репозитория.

---

## 1. Быстрая маршрутизация по задаче

| Что нужно найти / сделать | Куда смотреть |
|---|---|
| Общие правила работы агента | [AGENTS.md](AGENTS.md) |
| Текущий прогресс, фазы 0–6 и следующий шаг | [PLAN.md](PLAN.md) |
| Архитектура слоёв, аудит `Animori/` и решения для медленной сети | [docs/architecture/overview.md](docs/architecture/overview.md) |
| Бюджеты запуска (`<50ms`), кадров, памяти, `criterion` и `dhat` | [docs/architecture/performance-and-sizes.md](docs/architecture/performance-and-sizes.md) |
| Контракт UI ↔ Core (GPUI `UiCommand`/`ViewportRange` и UniFFI Android) | [docs/architecture/ui-bridge.md](docs/architecture/ui-bridge.md) |
| Модель угроз, токены OAuth, сетевые границы и целостность датасета | [docs/architecture/security.md](docs/architecture/security.md) |
| Правила Rust: zero-copy, layout, `NonZero*`, запрет `dyn`/`async_trait` | [docs/rules/rust-performance.md](docs/rules/rust-performance.md) |
| Правила GPUI (`0.2.2`): `Entity<T>`, `uniform_list`, `RenderImage`, frame budget | [docs/rules/gpui-performance.md](docs/rules/gpui-performance.md) |
| Валидация на границах, newtype, `TryFrom`, тесты инвариантов | [docs/rules/value-validation.md](docs/rules/value-validation.md) |
| Правила Android/Kotlin (Фаза 6): тонкий UI, Compose, UniFFI, Media3 | [docs/rules/android-thin-ui.md](docs/rules/android-thin-ui.md) |

---

## 2. Целевая структура репозитория

> Статус создания каждого узла отслеживается в [PLAN.md](PLAN.md).

| Область | Планируемый путь | Назначение | Статус |
|---|---|---|---|
| **Rust Workspace** | [Cargo.toml](Cargo.toml) | Единый workspace, профили релиза (`lto = "thin"`), clippy-гейты и `[workspace.dependencies]` | `[x]` Создан |
| Типы и контракты | `crates/aniwatch-types/` (`ids.rs`, `media.rs`, `soa.rs`, `video.rs`, `ui.rs`) | `NonZero*` ID (`MediaId`, `MalId`, `ImageId`), newtypes + `TryFrom`, SoA-таблицы (`MediaCardTable`, `CollectionTable`, `AiringTable`, `EpisodeTable`), видео-типы, `ViewportRange`, `UiCommand`, layout asserts | `[x]` Создан |
| Хранилище и кэш | `crates/aniwatch-store/` (`sqlite.rs`, `blob.rs`, `error.rs`) | SQLite WAL (миграции v2, SWR-кэш с ±20% джиттером, индекс `animori-data`, `watch_positions`, коллекции, настройки), дисковый `BlobStore` с LRU-вытеснением | `[x]` Создан |
| Сеть и API-клиенты | `crates/aniwatch-net/` (`client.rs`, `singleflight.rs`, `scheduler.rs`, `anilist.rs`, `shikimori.rs`, `dataset.rs`, `aniliberty.rs`, `kodik.rs`, `error.rs`) | `reqwest` + `rustls` (HTTP/2 + proxy), singleflight coalescing, приоритетный планировщик с отменой, batched AniList GraphQL + 429, Shikimori mirror rotation, `animori-data`, Aniliberty, Kodik | `[x]` Создан |
| Ядро приложения | `crates/aniwatch-core/` (`core.rs`, `images.rs`, `events.rs`, `error.rs`) | `CoreHandle` / `AppCore`, SWR-оркестрация (`<50ms` старт), AniList → Shikimori circuit breaker, live proxy hot-reload, `ImagePipeline` + `update_viewport`, фоновый `sync_dataset()`, видео-источники и прогресс просмотра | `[x]` Создан |
| Desktop UI (GPUI) | `crates/aniwatch-desktop/` (`main.rs`, `build.rs`, `runtime.rs`, `player.rs`, `theme.rs`, `image_cache.rs`, `upscaler.rs`, `views/{shell,home,catalog,calendar,lists,stats,history,detail,settings,card}.rs`) | Основной интерфейс на `gpui = "0.2.2"` в стиле Animori (Dark/Light/AMOLED): `uniform_list`, SIMD `zune-jpeg` + `fast_image_resize` + NCNN Vulkan 2× апскейлер, `RenderImage` LRU, тонкие `Entity<T>`, MPV IPC плеер, статистика, история, диагностика прокси | `[x]` Создан |
| Мост UniFFI (Фаза 6) | `crates/aniwatch-ffi/` | Proc-macro экспорт в Kotlin (`Flow`/`suspend`), `BlobId`/URI медиа-граница, `panic_hook` | `[ ]` Фаза 6 |
| Android App (Фаза 6) | `android/` | Gradle-проект Kotlin + Jetpack Compose (тонкий UI + Media3 ExoPlayer) | `[ ]` Фаза 6 |
| Скрипты и CI | [scripts/check-rust-rules.sh](scripts/check-rust-rules.sh), [scripts/convert-upscale-model.sh](scripts/convert-upscale-model.sh) | Статический гейт на запрет `#[async_trait]`, `dyn Trait`, `SmolStr::new_inline`; конвертация ONNX → FP16 NCNN для 2× апскейла | `[x]` Создан |

---

## 3. Референс предметной логики (`Animori/`)

> **Только для изучения протоколов, GraphQL-запросов и доменных сценариев.** Код не копировать — переписывать чисто под стек Aniwatch-rs. Каталог `Animori/` исключён из Git через `.gitignore`.

| Что изучить | Путь в `Animori/` |
|---|---|
| AniList GraphQL (клиент, паузы, лимиты, полки, карточки, списки, расписание) | `Animori/packages/core/src/api/anilist*.ts`, `rate-limit.ts` |
| Shikimori API (история, списки, медиа, поиск, пользователь) | `Animori/packages/core/src/api/shikimori*.ts` |
| Источники видео и эндинги/опенинги | `Animori/packages/core/src/api/{kodik,aniliberty,animethemes,video-sources}.ts` |
| Датасет русских названий и карта MAL ↔ AniList | `Animori/packages/core/src/api/dataset.ts`, `Animori/packages/core/src/core/dataset-names.ts` |
| Сроки жизни кэша (TTL + ±20% джиттер) | `Animori/packages/core/src/core/cache-life.ts` |
| Прежние узкие места (для понимания, чего избегать) | `Animori/packages/core/src/core/{posters,banner-cache,db,store-chain}.ts`, `Animori/apps/windows/src/app/covers.ts` |
