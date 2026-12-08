# Aniwatch-rs — Инструкции для AI-агентов

## Быстрый старт (экономия контекста)
1. **Сначала открой [NAVIGATION.md](NAVIGATION.md)** — там карта всех документов, правил, целевой структуры кода и ссылок на референсный проект `Animori/`.
2. **Не читай лишние файлы** и не обходи репозиторий вслепую — переходи только в файлы, указанные в навигации под текущую задачу.
3. **Перед началом кодинга** проверь текущий статус и следующий шаг в [PLAN.md](PLAN.md), а также правила соответствующего слоя (`docs/rules/`).

## Базовые принципы проекта
- **Стек:**
  - **Основной Desktop UI:** Rust + GPUI (`gpui = "0.2.2"`) (`aniwatch-desktop`) — тонкая реактивная оболочка.
  - **Мобильный UI (Фаза 6):** Kotlin + Jetpack Compose (тонкий UI) ↔ UniFFI (`Flow`/`suspend`) (`aniwatch-ffi`).
  - **Единый источник истины:** Rust Core (`aniwatch-types`, `aniwatch-store`, `aniwatch-net`, `aniwatch-core`).
- **Единый источник истины в Rust:** вся бизнес-логика, локальное хранилище (SQLite WAL + Blob/Image Cache), SWR-движок, HTTP/2 + GraphQL батчинг, singleflight, планировщик загрузки обложек, работа с источниками видео (Aniliberty, Kodik, AnimeThemes) и синхронизация списков (AniList, Shikimori) живут только в Rust.
- **Тонкий UI (GPUI и Android):** никакой доменной логики, прямых HTTP-запросов, SQLite-вызовов или парсинга JSON/GraphQL в UI-слое. UI рендерит снимки/view-модели от `aniwatch-core` и отправляет `UiCommand` + `ViewportRange`.
- **Жёсткие правила Rust (`Blazing Fast + Zero-Copy`):** запрещены `#[async_trait]` и `dyn Trait`, обязательны `NonZero*`, `const assert` на размеры структур, компактный внутренний ABI (`postcard`/`rkyv`), запрет удержания локов через `.await`. Подробно: [docs/rules/rust-performance.md](docs/rules/rust-performance.md).
- **Правила GPUI Desktop:** виртуализация (`uniform_list`), точечный `cx.notify()`, нулевые блокировки на UI-потоке, off-thread декодирование изображений в `RenderImage`. Подробно: [docs/rules/gpui-performance.md](docs/rules/gpui-performance.md).
- **Правила Android (Фаза 6):** тонкий Compose-клиент, UniFFI-границы, Media3-слот. Подробно: [docs/rules/android-thin-ui.md](docs/rules/android-thin-ui.md).
- **Валидация входных данных:** правила newtype, `TryFrom`, десериализации и границ доверия описаны в [docs/rules/value-validation.md](docs/rules/value-validation.md).
- **Референс предметной логики:** каталог `Animori/` используется **только как справочник предметной логики и внешних API** (запросы AniList/Shikimori, схемы Kodik/Aniliberty/AnimeThemes, формат `animori-data`). **Копировать код запрещено** — вся реализация пишется заново на чистом Rust/GPUI/Kotlin с устранением выявленных узких мест (см. [docs/architecture/overview.md](docs/architecture/overview.md)).
- **Актуальность документов:** при добавлении крейтов, модулей или завершении этапов обновляй [NAVIGATION.md](NAVIGATION.md) и [PLAN.md](PLAN.md). Не создавай временный хлам и лишние файлы в корне.
