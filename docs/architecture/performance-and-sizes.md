# Производительность, аллокации и бюджеты

> Документ фиксирует целевые метрики запуска, рендера, сетевого стека, профили сборки и автоматические гейты производительности (`criterion` и `dhat`) для Aniwatch-rs.

---

## 1. Профили сборки и CI-гейты

В корневом `Cargo.toml` закрепляются профили релиза с межмодульной оптимизацией (`LTO`):

```toml
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
panic = "abort"
strip = true
```

Для мобильной сборки (`aniwatch-ffi` под Android `arm64-v8a`, Фаза 6) используется профиль оптимизации размера с точечным `opt-level = 3` для горячих крейтов:
- `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- Точечный `opt-level = 3` для: `aniwatch-types`, `aniwatch-core`, `aniwatch-store`, `sonic-rs`, `postcard`, `bytes`, `smallvec`, `smol_str`, `image`.

Автоматическая проверка правил Rust (`#[async_trait]`, `dyn Trait`) выполняется скриптом `scripts/check-rust-rules.sh` и обязательными `clippy`-линтами (см. [rust-performance.md](../rules/rust-performance.md)).

---

## 2. Целевые бюджеты времени и памяти

| Метрика | Целевой бюджет | Способ обеспечения |
|---|---|---|
| **Холодный старт (Local-First SWR)** | **`< 50 ms`** до первого кадра с кэшированными полками | SQLite WAL + чтение только видимых полок, без парсинга `animori-dataset.json` в RAM |
| **Фильтрация и срез коллекций / полок (SoA)** | **`0` строковых/URL копий** | SoA-таблицы (`MediaCardTable`, `CollectionTable`, `AiringTable`, `EpisodeTable`) с плотными скалярными колонками и заимствованными `*Ref<'a>` |
| **Поиск в датасете (`MAL ↔ AniList`, RU-название)** | **`< 1 ms`** | Индексированные таблицы SQLite (`WITHOUT ROWID` / B-tree индекс) |
| **Кадр Desktop UI (GPUI)** | **`< 8.3 ms`** (120 fps) / **`< 16.6 ms`** (60 fps) | `uniform_list` виртуализация, ноль I/O и декода изображений в `render()`, точечный `cx.notify()` |
| **Сетевые слоты изображений** | **`<= 4`** одновременно | Приоритетная очередь (`Visible` > `Preload` > `Background`) + отмена при уходе из вьюпорта |
| **Слоты декодирования изображений** | **`<= 4`** на `background_executor` | Ресайз до точного размера слота до создания `RenderImage` |
| **L1 кэш декодированных `RenderImage` (RAM)** | Ограниченный LRU (напр. `128–256` слотов / ~`100 MiB`) | Вытеснение старых `RenderImage` при скролле |
| **L2 дисковый кэш обложек (`BlobStore`)** | **`256 MiB`** (настраиваемый потолок) | Хранение сжатых байтов JPEG/WebP (без base64), LRU-очистка в фоне |
| **Android `.so` (`libaniwatch_ffi.so`, Фаза 6)** | **`<= 10 MiB`** (`arm64-v8a`) | `Fat LTO + strip`, отсутствие WASM/LLM-рантаймов, компактный Rust Core |

---

## 3. Микро-бенчмарки горячих путей (`criterion`, Фаза 5)

Регрессионные смоук-прогоны запускаются через `cargo bench --locked --workspace -- --test`. Ключевые цели:
- **Zero-copy парсинг GraphQL (`sonic-rs` + `#[serde(borrow)]`):** разбор ответа полки из 20–50 карточек без лишних строковых аллокаций.
- **SWR-кэш lookup + TTL jitter:** чтение и проверка свежести записи в `aniwatch-store`.
- **Диффинг `ViewportRange` и планировщик:** пересчёт приоритетов `Visible`/`Preload` и генерация списка отмен при скролле 1000+ карточек.
- **Поиск по индексу `animori-data`:** точечный lookup по `MediaId`/`MalId`.

---

## 4. Контроль кучи и Zero-Copy (`dhat`, Фаза 5)

Изолированные интеграционные тесты с `#[global_allocator] static ALLOC: dhat::Alloc = dhat::Alloc;` проверяют:
- Разбор сетевого JSON через `sonic-rs` с заимствованием `&'a str` / `Cow<'a, str>` для неизменяемых полей.
- Переиспользование буферов `&mut Vec<u8>` / `&mut String` при кодировании GraphQL-запросов и внутренних бинарных записей (`postcard`).
- Нулевые heap-аллокации при обновлении `ViewportRange` и проверке ключей кэша на горячем пути UI.
