# Архитектура Aniwatch-rs — Общий обзор

## 1. Трёхслойная схема

```text
┌──────────────────────────────────────────────────────────────────────────┐
│  UI Layer (Тонкая оболочка — ноль бизнес-логики, сети и БД)               │
│  ├─ Desktop (Primary): Rust + GPUI 0.2.2 (aniwatch-desktop)              │
│  │   └─ uniform_list, Entity<T> подписки, RenderImage LRU, ViewportRange │
│  └─ Android (Фаза 6): Kotlin + Jetpack Compose                           │
│      └─ UniFFI (Flow/suspend), Media3 ExoPlayer слот, системный пикер    │
└──────────────────────────▲───────────────────────────▲───────────────────┘
                           │ UiCommand / Snapshot      │ UniFFI (Фаза 6)
┌──────────────────────────▼───────────────────────────▼───────────────────┐
│  Rust Core (aniwatch-core — единый источник истины)                      │
│  ├─ SWR-движок (<50 ms local-first старт) + планировщик приоритетов       │
│  ├─ Multi-tier Image Pipeline (L1 RenderImage / L2 Disk / L3 Network)    │
│  ├─ aniwatch-store: SQLite WAL (SWR, индекс датасета), BlobStore         │
│  └─ aniwatch-net: HTTP/2 + GraphQL batching, singleflight, rate-limiter  │
│      └─ Источники: AniList, Shikimori, Kodik, Aniliberty, AnimeThemes    │
└──────────────────────────────────────────────────────────────────────────┘
```

## 2. Ответственность слоёв

### 2.1. Rust Core (`aniwatch-core`, `aniwatch-store`, `aniwatch-net`, `aniwatch-types`)
- **Единый источник истины:** вся доменная логика, состояние экранов, валидация, кэширование, загрузка медиа и работа с внешними API живут исключительно в Rust.
- **Локальное хранилище (`aniwatch-store`):** SQLite в режиме WAL (транзакции, миграции, SWR-записи, индексированный датасет `animori-data`), дисковый `BlobStore` для сжатых обложек с LRU-вытеснением по бюджету (`256 MiB`).
- **Сеть (`aniwatch-net`):** `reqwest` + `rustls` с **HTTP/2** мультиплексированием, единый **singleflight** коалесцер запросов, адаптивный rate-limiter с сохранением backoff в SQLite, потоковая загрузка ассетов в `bytes::Bytes` (без base64).
- **Асинхронность:** `tokio` с ограниченными каналами `mpsc` / `watch` для явного backpressure. Никаких безлимитных очередей и удержания блокировок через `.await`.

### 2.2. Desktop UI (`aniwatch-desktop`, Primary)
- Построен на `gpui = "0.2.2"`.
- Отрисовывает иммутабельные view-модели/снимки, подписан на точечные `Entity<T>` обновления.
- Сообщает в `aniwatch-core` текущий `ViewportRange` видимых карточек для приоритетной загрузки и отмены устаревших загрузок при быстрой прокрутке.
- Декодирование и ресайз изображений выполняются строго вне UI-потока.

### 2.3. Android UI (`android/`, Фаза 6)
- Тонкая оболочка на Kotlin + Jetpack Compose поверх `aniwatch-ffi` (UniFFI).
- Нативный плеер `Media3` (ExoPlayer) для воспроизведения видео с передачей прогресса в Rust.

---

## 3. Аудит узких мест `Animori/` и архитектурные решения Aniwatch-rs

При аудите референсного проекта `Animori/` выявлены конкретные причины медленной работы на слабом интернете и задержек при прокрутке:

| Проблема в `Animori/` (источник) | Корневая причина | Решение в `Aniwatch-rs` |
|---|---|---|
| **Base64-транспорт и JS-декод**<br>(`core/posters.ts`, `core/banner-cache.ts`, `api/dataset.ts`) | Мост `Bridge.http.requestBytes` возвращает `bytesBase64`, который декодируется в JS через `atob` побайтово в цикле + `URL.createObjectURL(Blob)` и `Image.decode()` в WebView. | Нулевой base64: `reqwest` скачивает `bytes::Bytes` напрямую на диск/в память, декод и ресайз идут в Rust (`image` crate) на `background_executor` сразу в `RenderImage` (или файл/FD для Android). |
| **Отсутствие приоритета вьюпорта и отмены при скролле**<br>(`core/posters.ts`: `prefetchCovers`) | Фиксированное окно `FETCH_CONCURRENCY = 4` качает весь переданный массив подряд. При быстром скролле скачиваются уже ушедшие с экрана постеры; у `banner-cache.ts` также нет отмены при уходе с экрана. | **Viewport Priority + Cancel-on-Scroll-Away:** UI передаёт `ViewportRange`. Планировщик качает сначала `Visible`, затем `Preload` (соседние строки), затем `Background`. При уходе карточки из окна скролла её `Task` / `CancellationToken` отменяется. |
| **Загрузка тяжёлых вариантов обложек сразу**<br>(`core/posters.ts`, `api/anilist-catalog.ts`) | Загружается один URL (часто `large` или тяжёлый `bannerImage`), нет прогрессивной подгрузки от меньшего варианта. | **Smallest Variant First + Bounded Slots:** сначала запрашивается минимальный достаточный вариант (`medium` для сетки, `large` только для открытой карточки/баннера), число одновременных сетевых слотов и слотов декодирования жёстко ограничено. |
| **Глобальная инвалидация UI при загрузке постера**<br>(`apps/windows/src/app/covers.ts`, `posters.ts`: `onCoversChanged`) | `coversStamp = ref(0)` инкрементируется на каждую пачку постеров, вызывая пересборку всех подписанных строк и виджетов. | **Точечная реактивность:** обновление конкретной карточки (`Entity<CardState>` в GPUI / точечный `NodeId` в Compose) без перерисовки всего дерева и соседних полок. |
| **Медленный старт IndexedDB и последовательная цепочка**<br>(`core/db.ts`, `core/store-chain.ts`) | `openDB` с таймаутом 7 с, курсоры `loadCoversFromStore()` до 400 `Blob` на старте; `store-chain.ts` выстраивает все чтения/записи в одну глобальную `Promise`-цепочку без транзакций. | **SWR Local-First (`<50 ms`):** SQLite WAL открывается за миллисекунды, сразу отдаёт кэшированные полки и метаданные в UI; устаревшие записи (`stale`) обновляются в фоне с ±20% джиттером TTL (`cache-life`). |
| **Полный `JSON.parse` датасета на старте**<br>(`core/dataset-names.ts`, `api/dataset.ts`) | Читает весь `animori-dataset.json` в строку и строит две JS `Map` в памяти при каждом запуске; обновление распаковывает `.json.gz` в WebView. | **Индексированный SQLite-датасет:** скачивание `.json.gz` с проверкой SHA-256 и потоковой распаковкой в Rust, атомарная заливка в индексированную таблицу SQLite. Поиск русского имени и `MAL ↔ AniList` за `<1 ms` без загрузки всего датасета в RAM. |
| **Раздутые GraphQL-запросы и старт-залпы**<br>(`api/anilist-catalog.ts`, `api/rate-limit.ts`) | `BRIEF_FIELDS` тащит `tags { name rank }` и `relations` для `SHELF_PAGE = 50` карточек на полку; холодный старт слал 11+ запросов (урезано костылём `BURST_START_LIMIT = 3`). | **Batched Compact GraphQL + HTTP/2 + Singleflight:** отдельные компактные проекции для полок (без лишних вложенных списков), объединение полок в один HTTP/2 GraphQL-запрос с алиасами и единый singleflight-коалесцер. |

---

## 4. Планируемая структура крейтов

```text
Aniwatch-rs/
├── Cargo.toml                     # Единый workspace, профили релиза, clippy-гейты
├── rust-toolchain.toml            # Закреплённая версия Rust
├── deny.toml                      # Аудит лицензий и уязвимостей (cargo-deny)
├── crates/
│   ├── aniwatch-types/            # NonZero* ID, newtypes + TryFrom, ViewportRange, UiCommand, layout asserts
│   ├── aniwatch-store/            # SQLite WAL, миграции, SWR-кэш, индекс animori-data, BlobStore обложек
│   ├── aniwatch-net/              # HTTP/2 (reqwest + rustls), singleflight, rate-limiter, API-клиенты
│   ├── aniwatch-core/             # SWR-оркестрация, планировщик обложек, состояние экранов, плеер-логика
│   ├── aniwatch-desktop/          # Основной Desktop UI на GPUI 0.2.2
│   └── aniwatch-ffi/              # (Фаза 6) UniFFI-фасад для Android
├── android/                       # (Фаза 6) Gradle-проект Kotlin + Jetpack Compose + Media3
└── scripts/                       # Скрипты проверки правил (check-rust-rules.sh) и бенчмарков
```
