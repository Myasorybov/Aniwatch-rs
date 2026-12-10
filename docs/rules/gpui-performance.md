# GPUI Desktop Performance Rules (`gpui = "0.2.2"`)

> Applies to `aniwatch-desktop` and all GPUI views, elements, image caches, and bridge adapters. Target: **< 4 ms** CPU frame time (120+ FPS headroom), **< 50 ms** cold start to first painted frame from local cache, **zero** UI-thread stalls.

---

## 1. Thin UI Boundary (`aniwatch-desktop` <-> `aniwatch-core`)

- **Zero domain/I/O logic in GPUI:** No `reqwest`, `sqlx`/`rusqlite`, GraphQL/JSON parsing, cache TTL math, or playback state machines in UI crates.
- **Snapshot-in, `UiCommand`-out:**
  - `aniwatch-core` owns all state, networking, SQLite, and image pipelines, and publishes immutable UI snapshots / deltas (using `Arc<T>`, `SharedString`, compact `Copy` structs).
  - GPUI views only project snapshots into elements and dispatch typed `UiCommand` variants (e.g. `OpenAnime(AnimeId)`, `SelectEpisode(...)`, `ViewportChanged { surface, range }`, `SeekTo(u32)`).
- **No `Application::new().run(...)` blocking:** Initialize `aniwatch-core` async runtime on a dedicated `tokio` runtime/thread; bridge updates into GPUI via bounded channels (`tokio::sync::watch` / `mpsc`) consumed by `cx.spawn(...)` / `cx.foreground_executor()`.

---

## 2. Fine-Grained `Entity<T>` Subscriptions & `cx.notify()` Discipline

- **Scope state to leaf entities:** Split views into focused `Entity<T>` models (e.g. `HomeShelfEntity`, `AnimeCardEntity`, `PlayerHudEntity`, `SearchBarEntity`). Never keep all app state in a single root `Entity<AppView>` that calls `cx.notify()` on every change.
- **Never notify the root view on card image loads, hover, or progress ticks:**
  - An image decode completion or hover state change must call `cx.notify()` only on the affected card/slot `Entity<T>` (or use `RenderImage` / `ImageCache` readiness per-slot).
  - Player timecode/progress updates must update only the narrow `PlayerBarEntity` (throttled to ~4–10 Hz for text, or GPU-interpolated progress bar), never triggering layout/paint of the episode list or catalog behind it.
- **Targeted `cx.observe` / `cx.subscribe`:**
  - Subscribe only to the specific `Entity<T>` slices a view actually renders.
  - Store `Subscription` handles if lifetime-bound, or `.detach()` only when tied to the entity's own lifecycle.
- **Batch state mutations:** Mutate multiple fields inside one `entity.update(cx, |state, cx| { ...; cx.notify(); })` call—never emit multiple `cx.notify()` calls in a loop.

---

## 3. Mandatory Virtualization & Viewport Priority Reporting

- **No unvirtualized `.children(items.iter().map(...))` for dynamic lists/grids:**
  - All scrollable catalogs, search results, shelves, history, and episode lists **must** use `uniform_list(id, item_count, render_range)` (with `UniformListScrollHandle` and `ScrollStrategy`) for uniform-height rows/grid-rows, or `list(ListState, render_item)` (`ListSizingBehavior`) for variable-height rows.
  - For poster grids, virtualize **by row** (`row_count = items.len().div_ceil(cols)` inside `uniform_list`) so only visible rows + 1–2 overscan rows are laid out per frame.
- **Report visible range to `aniwatch-core`:**
  - Inside the `uniform_list` range callback (or on scroll delta), emit `UiCommand::ViewportChanged { surface, visible_range, overscan_range }` **only when the range actually changes** (deduplicate against `last_reported_range`).
  - `aniwatch-core` uses this range to prioritize visible poster fetches, prefetch `overscan_range` (e.g. +1–2 rows), and **cancel** in-flight image/metadata requests that scrolled out of view.

---

## 4. Zero Blocking Work on the UI Thread

- **UI thread = layout + prepaint + paint + input dispatch only:**
  - Never perform file I/O, SQLite queries, HTTP requests, `image::load_from_memory`, image resizing, or heavy sorting/filtering inside `Render::render(&mut self, window: &mut Window, cx: &mut Context<Self>)` or `RenderOnce::render(self, window: &mut Window, cx: &mut App)`.
- **Offload all async & CPU work:**
  - Async I/O runs on `aniwatch-core`'s `tokio` runtime; CPU-bound UI-side work (e.g. decoding/resizing) runs on `cx.background_executor().spawn(...)` or `aniwatch-core` worker pools.
  - UI state updates return to the foreground via `cx.spawn(async move |this, cx| ...)` and `this.update(cx, |state, cx| { ...; cx.notify(); })`.
- **Cancellable `Task<()>` handles:**
  - Store active `Task<()>` handles on the owning `Entity<T>` (e.g. `search_task: Option<Task<()>>`, `detail_task: Option<Task<()>>`).
  - Assigning a new `Task<()>` (or setting `None` on close/scroll-away) automatically drops and cancels the previous in-flight task. Never `.detach()` user-driven search/detail/image tasks that become stale.

---

## 5. High-Performance Image Pipeline in GPUI

- **Decode and resize off-thread to exact display pixels:**
  - Decode (WebP/JPEG/PNG) and downscale to target card dimensions (`width * scale_factor`, `height * scale_factor`) on a background thread **before** constructing `RenderImage` (which expects BGRA `SmallVec<[image::Frame; 1]>` via `RenderImage::new(...)`).
  - **SIMD Image Pipeline (`zune-jpeg` → `fast_image_resize` → optional tiled `ncnn` 2x):**
    - Decode JPEG posters/banners via `zune-jpeg` (SIMD IDCT directly into BGRA/RGB), falling back to `image` for PNG/WebP.
    - Scale to the exact display pixel target (`width * scale_factor`) using `fast_image_resize` (AVX2/SSE4.1/NEON SIMD Lanczos3/CatmullRom) rather than scalar resizing.
    - When `AppSettings::enable_ncnn_upscale` is enabled and an NCNN 2x model is installed, run optional tiled 2x upscaling (Vulkan/CPU) on `background_executor` before final `fast_image_resize` downscale to slot size, keeping tile sizes bounded and converting output to BGRA8 for `RenderImage`.
  - Never decode full-resolution (e.g. 1000x1500+) posters for 180x260 cards on the UI thread or upload oversized textures to the GPU atlas.
- **Bounded LRU `RenderImage` cache (never `RetainAllImageCache`):**
  - GPUI's built-in `retain_all(...)` / `RetainAllImageCache` retains every loaded image in an unbounded `HashMap`. **Do not use it** for anime catalogs.
  - Implement a custom bounded LRU `Entity<T>` implementing `ImageCache` (or serve pre-decoded `Arc<RenderImage>` from `aniwatch-core` via `img(render_image)` / `ImageSource::Render(Arc<RenderImage>)`), capped by both entry count and decoded byte budget (e.g. 128–256 MB).
  - On LRU eviction, **must** call `cx.drop_image(image, Some(window))` (or `None` in `observe_release`) so GPUI frees the GPU texture atlas slot immediately.
- **Instant cache hit & non-blocking placeholder:**
  - Render a lightweight solid/theme-colored placeholder box immediately on cache miss (`0 ms` stall); never block `render()` waiting for disk or network.
  - Check in-memory `RenderImage` LRU first (O(1)), then disk-cached thumbnail on background executor, then network fetch via `aniwatch-core` with `Singleflight` coalescing.
- **Never allocate or re-decode in `render()`:**
  - `img(source)` must receive a cheap `Clone` handle (`Arc<RenderImage>` or `SharedUri`/`SharedString` key), never raw `Vec<u8>` decoding or `AssetSource::load` synchronous disk reads inside `render()`.

---

## 6. Allocation Hygiene Inside `render()`

- **`SharedString` everywhere:** Store titles, studio names, episode labels, and badge text as `SharedString` (`ArcCow<'static, str>`) in snapshots/view-models so cloning into `.child(...)` is an atomic refcount bump (`O(1)`), never `String::clone()` or `format!(...)` per frame.
- **Pre-format static/numeric strings on state update:** Format `"Ep 12 • 24m"` or `"8.7 ★"` once when snapshot data arrives, not inside `render()` on every scroll frame.
- **No per-frame `Vec` / struct cloning:**
  - Iterate by reference (`&self.items[range]`) inside `uniform_list` callbacks; avoid `.to_vec()` or sorting/filtering inside `render()`.
  - Keep `RenderOnce` card props small (`Copy` IDs, `SharedString`, `Option<Arc<RenderImage>>`, `Copy` flags).
- **Precomputed `Copy` theme structs:**
  - Define theme palettes as `Copy` structs of `Hsla` / `Rgba` values (`ThemeColors`) passed by value/reference—never allocate `String` keys or `HashMap` lookups per element in `render()`.
- **Avoid expensive paint layers on scrolled cards:**
  - Avoid stacked `shadow(...)` / multi-pass blur / complex nested `svg()` paths on every card in a scrolling `uniform_list`. Prefer crisp 1px borders (`border_1()`), flat surfaces, and pre-rasterized or simple geometric badges.

---

## 7. Keyboard, Focus & Action Ergonomics

- **Typed `actions!` + keybindings:** Declare navigation and player commands via GPUI `actions!(aniwatch, [NavigateUp, NavigateDown, Activate, Back, TogglePlay, SeekForward, SeekBack, FocusSearch])` instead of ad-hoc `on_key_down` string matching across views.
- **Stable `FocusHandle` ownership:**
  - Store `FocusHandle` in owning `Entity<T>` structs (implementing `Focusable`), never recreate `cx.focus_handle()` inside `render()`.
  - Preserve focus across data refreshes and `uniform_list` updates; use `UniformListScrollHandle::scroll_to_item(idx, ScrollStrategy::Center)` for keyboard grid/list navigation.

---

## 8. Frame-Budget Verification Checklist

Before marking any GPUI screen or component complete:
- [ ] **Cold start < 50 ms:** First frame paints from local SQLite/disk cache without waiting on network.
- [ ] **Virtualization verified:** All lists/grids > 20 items use `uniform_list` or `list`; `ViewportChanged` range deduplicated and wired to `aniwatch-core`.
- [ ] **Bounded image memory:** Custom LRU `ImageCache` / `RenderImage` cache enforces byte/count cap and calls `cx.drop_image(...)` on eviction; `retain_all` is unused.
- [ ] **Zero UI-thread blocking:** No `std::fs`, `reqwest`, `sqlx`, `serde_json`, or `image` decode/resize calls inside `render()` or synchronous UI handlers.
- [ ] **Targeted `cx.notify()`:** Hovering or loading a single card poster re-renders only that card/slot, not the root window view.
- [ ] **Zero per-frame `format!`/clones:** Hot `render()` paths use `SharedString`, `Copy` `Hsla`/`Rgba` theme tokens, and borrowed slices.
- [ ] **Cancel on scroll/drop:** Stale `Task<()>` handles are dropped when superseded or scrolled out of viewport.
