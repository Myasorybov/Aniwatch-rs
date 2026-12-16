# Aniwatch-rs — Инструкции для AI-агентов

## Быстрый старт
1. **Карта проекта:** [NAVIGATION.md](NAVIGATION.md) — структура крейтов, документов и правил.
2. **Поиск по коду:** используй `rg` (учитывает `.gitignore` и пропускает `target/`) и читай нужный диапазон строк.
3. **Перед правками:** сверься со статусом в [PLAN.md](PLAN.md) и правилами нужного слоя (`docs/rules/`). Для GPUI (`gpui-kit = "1.0.0"`) опирайся на работающие view в `crates/aniwatch-desktop/src/views/`.
4. **Инкрементальная проверка:** во время работы запускай `cargo check -p <crate> --message-format=short` и точечные `cargo test -p <crate> <test>`, а в финале — `./scripts/check-rust-rules.sh`, `cargo clippy --workspace --all-targets -- -D warnings` и `cargo test --workspace`.

## Базовые принципы проекта
- **Стек:**
  - **Desktop UI:** Rust + `gpui-kit` (`gpui-kit = "1.0.0"`, `gpui-component` + `gpui-kit-assets`) (`aniwatch-desktop`) — тонкая реактивная оболочка.
  - **Мобильный UI:** Kotlin + Jetpack Compose ↔ UniFFI (`aniwatch-ffi`).
  - **Ядро:** Rust Core (`aniwatch-types`, `aniwatch-store`, `aniwatch-net`, `aniwatch-core`).
- **Единый источник истины в Rust:** бизнес-логика, SQLite WAL, кэш, SWR-движок, HTTP/2 + GraphQL, singleflight, планировщик обложек, загрузки серий, источники видео (Aniliberty, Kodik, AnimeThemes) и синхронизация списков (AniList, Shikimori) живут только в Rust.
- **Тонкий UI (GPUI и Android):** никакой доменной логики, прямых HTTP-запросов или SQLite-вызовов в UI-слое. UI рендерит снимки/view-модели от `aniwatch-core` и отправляет `CoreCommand` / `UiCommand`.
- **Производительность и безопасность Rust:** без `#[async_trait]` и `dyn Trait`, без удержания локов через `.await`, `NonZero*` для ID, валидация на границах доверия (`TryFrom`). Подробно: [docs/rules/rust-performance.md](docs/rules/rust-performance.md), [docs/rules/gpui-performance.md](docs/rules/gpui-performance.md), [docs/rules/value-validation.md](docs/rules/value-validation.md).
- **Актуальность документов:** при добавлении крейтов, модулей или завершении этапов обновляй [NAVIGATION.md](NAVIGATION.md) и [PLAN.md](PLAN.md). Не создавай временный хлам в корне.
