<p align="center">
  <img src="assets/icon.png" width="96" height="96" alt="Aniwatch-rs" />
</p>

<h1 align="center">Aniwatch-rs</h1>

Кроссплатформенное приложение для просмотра и учёта аниме на Rust (`aniwatch-desktop` для Linux и Windows) и Android (`Kotlin` + `Jetpack Compose` поверх UniFFI, статус **BETA**).

Вся бизнес-логика, локальное хранилище, кэширование, сетевой стек и работа с источниками видео сосредоточены в едином ядре на Rust; UI-слои отвечают только за отображение снимков состояния и воспроизведение.

---

## Скриншоты

### Главная (тёмная и светлая темы)
| Тёмная тема | Светлая тема |
|---|---|
| ![Главная — тёмная тема](.github/screenshots/home-dark.png) | ![Главная — светлая тема](.github/screenshots/home-light.png) |

### Каталог и карточка тайтла
| Каталог и фильтры | Страница тайтла |
|---|---|
| ![Каталог](.github/screenshots/catalog.png) | ![Страница тайтла](.github/screenshots/detail.png) |

### Библиотека и календарь онгоингов
| Библиотека (история просмотра) | Календарь выхода серий |
|---|---|
| ![Библиотека](.github/screenshots/library.png) | ![Календарь](.github/screenshots/calendar.png) |

---

## Основные возможности

- **Local-first и быстрый старт:** SQLite в режиме WAL с SWR-кэшем и джиттером TTL, дисковый `BlobStore` с LRU-вытеснением, индексированная база русских названий и сопоставления `MAL ↔ AniList`.
- **Умная загрузка обложек:** приоритеты по видимому диапазону экрана (`Visible` → `Preload` → `Background`) с отменой устаревших задач при прокрутке, декодирование через `zune-jpeg` и `fast_image_resize`.
- **Улучшение видео в `mpv`** с помощью Anime4K, AMD Video SR (Linux и Windows) и NVIDIA RTX VSR (Windows).
- **Каталог, календарь и библиотека:** поиск с историей запросов, фильтрами по жанрам, формату, сезону и году, выбор случайного тайтла, расписание онгоингов с поиском и фильтром «Только мои», история просмотра (продолжение/удаление/очистка), пользовательские списки (поиск, личные оценки `1–10`, экспорт/импорт JSON), статистика (время просмотра и гистограмма оценок) и офлайн-загрузки серий.
- **Источники данных и видео:** AniList (batched GraphQL), Shikimori (автоматическая ротация зеркал и резервный режим при блокировке AniList), Aniliberty, Kodik, AnimeThemes, AniSkip (OP/ED таймкоды), локальный HTTP/2 HLS-прокси.
- **Синхронизация аккаунтов:** OAuth2-интеграция с AniList и Shikimori (шифрованное хранение токенов через `TokenVault` и `AndroidKeyStore`).
- **Совместный просмотр (Watch Party):** P2P-лобби без собственного сервера поверх QUIC (`iroh` с NAT traversal и автоматическим relay-fallback), синхронизация воспроизведения/перемотки/скорости по мини-NTP, барьер буферизации, чат лобби, права управления (все/только хост) и пригласительные ссылки (`aniwatch://party` / `https://myasorybov.github.io/Aniwatch-rs/open?p=...`).
- **Синхронизация по Wi-Fi (Desktop ↔ Android):** локальное UDP-обнаружение, сопряжение по 6-значному PIN-коду и зашифрованный обмен коллекциями, историей, позициями просмотра, тегами, озвучками, настройками плеера и скачанными офлайн-сериями.
- **Плееры:**
  - **Desktop:** встроенный `libmpv` (`embedded-mpv`) или внешний `mpv` по IPC (Unix-сокеты на Linux и Named Pipes на Windows) с полноэкранным режимом, выбором аудио/субтитров, автопереключением серий, автопропуском OP/ED и передачей во внешний `mpv`.
  - **Android (BETA):** `Media3` (`ExoPlayer`) с HLS, режимом «картинка в картинке» (PiP), выбором дорожек/субтитров, OP/ED таймкодами, автопропуском опенинга и эндинга, жестами и офлайн-воспроизведением.

---

## Быстрая установка

### Linux (Bash)

Установить последний релиз (бинарник + ярлык `.desktop` и обработчик `aniwatch://`):

```bash
curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash
```

Установить конкретную версию релиза:

```bash
curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --version v0.2.1
```

Собрать и установить актуальную git-версию из исходников (требуются `git` и `cargo`):

```bash
curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --git
```

Сборка git-версии без встроенного `libmpv` (для внешнего `mpv` по IPC):

```bash
curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --git --no-default-features
```

Удаление:

```bash
curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --uninstall
```

### Windows (PowerShell)

Установить последний релиз (в `%LOCALAPPDATA%\Programs\Aniwatch`, с добавлением в `PATH` и ярлыком меню Пуск):

```powershell
irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1 | iex
```

Установить конкретную версию релиза:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1))) -Version v0.2.1
```

Собрать и установить актуальную git-версию из исходников (требуются `git` и `cargo`, по умолчанию без `libmpv` под внешний `mpv`):

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1))) -Mode Git
```

Удаление:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1))) -Uninstall
```

---

## Скачать

Готовые сборки доступны на странице [Releases](https://github.com/Myasorybov/Aniwatch-rs/releases):

- **Linux (`aniwatch-v0.2.1-linux-x86_64.tar.gz`)** — релизный бинарник `aniwatch-desktop` со встроенным плеером (`embedded-mpv`, требует системные `libmpv`, `EGL`, `GL` и `glibc >= 2.44`).
- **Windows (`aniwatch-v0.2.1-windows-x86_64.zip`)** — автономный `aniwatch-desktop.exe` (для воспроизведения видео установите `mpv` в `PATH` или поместите `mpv.exe` рядом с `aniwatch-desktop.exe`).
- **Android BETA (`aniwatch-android-v0.2.1-beta.apk`)** — тестовый APK (`arm64-v8a` + `x86_64`, `minSdk = 26`).

---

## Сборка из исходников

### Требования
- Rust (`1.90+`, edition 2021/2024) и Cargo.
- Для десктопной сборки со встроенным плеером на Linux нужны `libmpv`, `EGL` и `GL`.
- Для Android: JDK 21, Android SDK (Platform 35), NDK `28.2.13676358`, `cargo-ndk` и Rust-таргеты `aarch64-linux-android`, `x86_64-linux-android`.

### Desktop (Linux)

Сборка по умолчанию использует встроенный плеер `libmpv`.

```bash
cargo build --release -p aniwatch-desktop
```

Для работы с внешним `mpv` через IPC соберите приложение без `libmpv`.

```bash
cargo build --release -p aniwatch-desktop --no-default-features
```

### AMD Video SR на десктопе

Выберите **Настройки → Плеер и апскейлинг → Апскейлер видео → AMD Video SR** или переключите режим в плеере. Нужны совместимая видеокарта AMD, установленная среда AMF и сборка mpv или libmpv с фильтром [FFmpeg `sr_amf`](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/wiki/FFmpeg-and-AMF-HW-Acceleration). Для внешнего плеера наличие фильтра можно проверить командой `mpv --no-config --vf=help`.

[AMD Video SR 1.0](https://github.com/GPUOpen-LibrariesAndSDKs/AMF/blob/master/amf/doc/AMF_HQ_Scaler_API.md) увеличивает кадр до 2× с сохранением пропорций. Для фильтра задан предел 3840×2160, для вывода встроенного плеера — 2560×1440. Если размер кадра не увеличился, плеер отключает апскейл на текущий сеанс и сохраняет выбор для следующего запуска.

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
| `crates/aniwatch-desktop` | Десктопный GPU-интерфейс (`rust-glass`) и интеграция с `mpv` |
| `crates/aniwatch-ffi` | UniFFI-мост для генерации Kotlin-привязок |
| `android/` | Android-приложение на Kotlin + Jetpack Compose + Media3 |
| `vendor/rust-glass` | Локально пропатченная версия UI-фреймворка `rust-glass` |
| `scripts/` | Скрипты установки (bash/PowerShell), проверок, сборки FFI и установки шейдеров |

---

## Лицензия

Проект распространяется под лицензией [MIT](Cargo.toml).
