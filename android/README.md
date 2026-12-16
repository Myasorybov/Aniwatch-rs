# Запуск Aniwatch в Android Studio

1. Выберите **File → Open** и откройте папку `Aniwatch-rs/android` с файлом `settings.gradle.kts`.
2. Дождитесь Gradle Sync. Если проект уже был открыт, нажмите **File → Sync Project with Gradle Files**.
3. Выберите конфигурацию **app** и устройство с Android 8.0 или новее. Подойдут телефон ARM64 с включённой отладкой по USB или эмулятор x86_64.
4. Нажмите **▶ Run**. При первой сборке Gradle соберёт нативные библиотеки и сгенерирует Kotlin-код UniFFI в `app/build/generated/aniwatch/`. При изменениях только в Compose этот шаг пропускается.

## Подготовка новой машины с Linux

- Установите JDK 21. Если Studio предлагает скачать другую Java, выберите локальную JDK 21 в **Settings → Build, Execution, Deployment → Build Tools → Gradle → Gradle JDK**.
- Через **SDK Manager** установите Android SDK Platform 35 и NDK (Side by side) 28.2.13676358. Для выбора версии NDK включите **Show Package Details**.
- Установите Rust через rustup и один раз подготовьте инструменты для сборки.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
```

Для проверки из каталога `android/` выполните `./gradlew :app:testDebugUnitTest :app:assembleDebug`.
