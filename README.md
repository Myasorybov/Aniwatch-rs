# Aniwatch-rs

Кроссплатформенное приложение для просмотра и учёта аниме на Rust (`aniwatch-desktop` для Linux и Windows) и Android (`Kotlin` + `Jetpack Compose` поверх UniFFI, статус **BETA**).

Вся бизнес-логика, локальное хранилище, кэширование, сетевой стек и работа с источниками видео сосредоточены в едином ядре на Rust; UI-слои отвечают только за отображение снимков состояния и воспроизведение.

---

## Скриншоты

### Главная (тёмная и светлая темы)
| Тёмная тема | Светлая тема |
|---|---|
| ![Главная — тёмная тема](docs/screenshots/home-dark.png) | ![Главная — светлая тема](docs/screenshots/home-light.png) |

### Каталог и карточка тайтла
| Каталог и фильтры | Страница тайтла |
|---|---|
| ![Каталог](docs/screenshots/catalog.png) | ![Страница тайтла](docs/screenshots/detail.png) |

### Библиотека и календарь онгоингов
| Библиотека (история просмотра) | Календарь выхода серий |
|---|---|
| ![Библиотека](docs/screenshots/library.png) | ![Календарь](docs/screenshots/calendar.png) |

---

## Основные возможности

- **Local-first и быстрый старт:** SQLite в режиме WAL с SWR-кэшем и джиттером TTL, дисковый `BlobStore` с LRU-вытеснением, индексированная база русских названий и сопоставления `MAL ↔ AniList`.
- **Умная загрузка обложек:** приоритеты по видимому диапазону экрана (`Visible` → `Preload` → `Background`) с отменой устаревших задач при прокрутке, декодирование через `zune-jpeg` и `fast_image_resize`.
- **Опциональный апскейлинг:** 2× тайловый NCNN-апскейлер обложек (Vulkan / CPU) и поддержка GLSL-шейдеров Anime4K в `mpv`.
- **Каталог, календарь и библиотека:** поиск с фильтрами по жанрам, формату, сезону и году, расписание онгоингов по дням недели, история просмотра, пользовательские списки, статистика и офлайн-загрузки серий.
- **Источники данных и видео:** AniList (batched GraphQL), Shikimori (автоматическая ротация зеркал и резервный режим при блокировке AniList), Aniliberty, Kodik, AnimeThemes, локальный HTTP/2 HLS-прокси.
- **Синхронизация аккаунтов:** OAuth2-интеграция с AniList и Shikimori (шифрованное хранение токенов через `TokenVault` и `AndroidKeyStore`).
- **Плееры:**
  - **Desktop:** встроенный `libmpv` (`embedded-mpv`) или внешний `mpv` по IPC (Unix-сокеты на Linux и Named Pipes на Windows) с сохранением позиции и автопропуском опенингов.
  - **Android (BETA):** `Media3` (`ExoPlayer`) с HLS, режимом «картинка в картинке» (PiP), выбором дорожек/субтитров, жестами и офлайн-воспроизведением.

---

## Скачать

Готовые сборки доступны на странице [Releases](https://github.com/Myasorybov/Aniwatch-rs/releases):

- **Linux (`aniwatch-v0.1.0-linux-x86_64.tar.gz`)** — релизный бинарник `aniwatch-desktop` (`embedded-mpv` + `ncnn-upscale`; требует системные `libmpv`, `libncnn`, `EGL`, `GL` и `glibc >= 2.44`).
- **Windows (`aniwatch-v0.1.0-windows-x86_64.zip`)** — автономный `aniwatch-desktop.exe` (для воспроизведения видео установите `mpv` в `PATH` или поместите `mpv.exe` рядом с `aniwatch-desktop.exe`).
- **Android BETA (`aniwatch-android-v0.1.0-beta.apk`)** — тестовый APK (`arm64-v8a` + `x86_64`, `minSdk = 26`).

---

## Сборка из исходников

### Требования
- Rust (`1.90+`, edition 2021/2024) и Cargo.
- Для десктопной сборки со встроенным плеером и NCNN на Linux: установленные `libmpv`, `libncnn`, `EGL`, `GL`.
- Для Android: JDK 21, Android SDK (Platform 35), NDK `28.2.13676358`, `cargo-ndk` и Rust-таргеты `aarch64-linux-android`, `x86_64-linux-android`.

### Desktop (Linux)

Полная сборка (со встроенным `libmpv` и `ncnn-upscale`):

```bash
cargo build --release -p aniwatch-desktop
```

Сборка без привязки к системным `libmpv` и `libncnn` (использует внешний `mpv` через IPC):

```bash
cargo build --release -p aniwatch-desktop --no-default-features
```

### Кросс-сборка под Windows (из Linux с MinGW)

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu -p aniwatch-desktop --no-default-features
```

### Android (BETA)

Подробная инструкция по настройке окружения находится в [android/README.md](android/README.md). Быстрая сборка из каталога `android/`:

```bash
cd android
./gradlew :app:testDebugUnitTest :app:assembleDebug
```

### Проверки и тесты

```bash
./scripts/check-rust-rules.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## Структура проекта

| Путь | Назначение |
|---|---|
| `crates/aniwatch-types` | Базовые типы, `NonZero*` ID, валидация, SoA-таблицы и команды UI ↔ Core |
| `crates/aniwatch-store` | SQLite WAL, SWR-кэш, `BlobStore`, индекс датасета, `TokenVault` |
| `crates/aniwatch-net` | HTTP/2 клиент, singleflight, планировщик, HLS-прокси, API источников |
| `crates/aniwatch-core` | Ядро приложения, пайплайн изображений, загрузки, прогресс и синк |
| `crates/aniwatch-desktop` | Десктопный GPU-интерфейс (`rust-glass`) и интеграция с `mpv` / `ncnn` |
| `crates/aniwatch-ffi` | UniFFI-мост для генерации Kotlin-привязок |
| `android/` | Android-приложение на Kotlin + Jetpack Compose + Media3 |
| `vendor/rust-glass` | Локально пропатченная версия UI-фреймворка `rust-glass` |
| `scripts/` | Скрипты проверок, сборки FFI, установки шейдеров и конвертации моделей |
| `docs/` | Архитектурные заметки и правила производительности |

---

## Лицензия

Проект распространяется под лицензией [MIT](Cargo.toml).
