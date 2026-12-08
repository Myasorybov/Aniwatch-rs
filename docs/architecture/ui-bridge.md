# Контракт UI ↔ Core (GPUI Desktop и Android UniFFI)

## 1. Общий принцип: Тонкий UI

Ни GPUI Desktop (`aniwatch-desktop`), ни Android (`android/`) не содержат бизнес-логики, сетевых вызовов, SQL-запросов или парсинга API. Взаимодействие с `aniwatch-core` строится строго по схеме:

```text
UI ──( UiCommand / ViewportRange )──▶ aniwatch-core
UI ◀──( Снимки / Entity-дельты / События )── aniwatch-core
```

---

## 2. Primary Desktop UI: GPUI (`0.2.2`)

### 2.1. Команды и события
- **UI → Core:** ограниченный `tokio::sync::mpsc::Sender<UiCommand>`:
  - навигация и фильтры (`LoadHome`, `Search { query, filters }`, `OpenMedia(MediaId)`, `LoadMore { shelf_id }`);
  - управление вьюпортом (`UpdateViewport { surface_id, visible: Range<usize>, preload: Range<usize> }`);
  - пользовательские действия (`SetProgress`, `ToggleFavorite`, `PlayEpisode`, `LoginOAuth`).
- **Core → UI:**
  - глобальное состояние навигации/экрана через `tokio::sync::watch` или целевые каналы;
  - точечные обновления карточек и изображений через per-item события (`ImageReady { key, revision }` / `CardUpdated(MediaId)`), чтобы GPUI-виджеты обновляли только конкретную `Entity<CardState>`, не вызывая `cx.notify()` на корневом окне.

### 2.2. Виртуализация и конвейер изображений
- Все длинные списки, сетки каталога и полки строятся на `uniform_list` (см. [gpui-performance.md](../rules/gpui-performance.md)).
- При скролле вычисляется видимый диапазон индексов и отправляется в `aniwatch-core` через `UpdateViewport`.
- Изображения передаются в GPUI без base64: `aniwatch-core` возвращает путь к локальному файлу в `BlobStore` или `bytes::Bytes`, а декодирование в `RenderImage` с ресайзом до пиксельного размера карточки происходит на `cx.background_executor()` с хранением `Task<()>` для мгновенной отмены при скролле.

---

## 3. Android UI (Фаза 6): UniFFI (`aniwatch-ffi`)

### 3.1. Механизм моста
- Proc-macro экспорт в `aniwatch-ffi`, генерация Kotlin-биндингов через `cargo-ndk` для `arm64-v8a` (основная) и `x86_64` (эмулятор).
- **UI → Rust:** `suspend`-функции с типизированными ошибками (`AniwatchError`).
- **Rust → UI:** callback-интерфейсы, адаптируемые в Kotlin `Flow` / `StateFlow`.
- **Граница медиа:** передача обложек и ассетов только через `BlobId` или локальный путь / файловый дескриптор (никаких `bytesBase64` или больших бинарных массивов в JSON).

### 3.2. Политика паник и нативный плеер
- В `aniwatch-ffi` запрещены `clippy::unwrap_used`, `clippy::expect_used` и `clippy::panic`.
- При старте устанавливается `panic_hook` для безопасного логирования без падения с нечитаемым стектрейсом.
- Видеоплеер реализуется как нативный слот `Media3` (ExoPlayer) на стороне Android с поддержкой PiP, субтитров, аудиодорожек и троттлингом событий прогресса обратно в `aniwatch-core`.
