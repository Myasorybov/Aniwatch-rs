#!/usr/bin/env bash
set -euo pipefail

REPO="${ANIWATCH_REPO:-Myasorybov/Aniwatch-rs}"
MODE="release"
VERSION=""
GIT_REF=""
PREFIX="${PREFIX:-$HOME/.local}"
NO_DEFAULT_FEATURES=0
NO_DESKTOP_ENTRY=0
UNINSTALL=0

usage() {
    cat <<'EOF'
Установка Aniwatch-rs (десктопный клиент)

Использование:
  install.sh [ОПЦИИ]

Опции:
  --release              Установить готовый релиз с GitHub (по умолчанию)
  --git                  Склонировать репозиторий и собрать из исходников (cargo)
  --version <ver>        Указать конкретный тег релиза (например: v0.1.3 или 0.1.3)
  --ref <branch|tag>     Ветка, тег или коммит для --git (по умолчанию основная ветка)
  --prefix <dir>         Префикс установки (по умолчанию: ~/.local)
  --no-default-features  Для --git: собрать без встроенного libmpv (внешний mpv по IPC)
  --no-desktop-entry     Не создавать ярлык .desktop и ассоциацию aniwatch://
  --uninstall            Удалить бинарник и .desktop файл из указанного префикса
  -h, --help             Показать эту справку

Примеры:
  curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash
  curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --version v0.1.3
  curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --git
  curl -fsSL https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.sh | bash -s -- --git --no-default-features
EOF
}

die() {
    printf 'Ошибка: %s\n' "$*" >&2
    exit 1
}

info() {
    printf '==> %s\n' "$*"
}

warn() {
    printf 'Предупреждение: %s\n' "$*" >&2
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --release)
            MODE="release"
            shift
            ;;
        --git)
            MODE="git"
            shift
            ;;
        --version)
            [[ $# -ge 2 ]] || die "Для --version требуется значение"
            VERSION="$2"
            MODE="release"
            shift 2
            ;;
        --ref)
            [[ $# -ge 2 ]] || die "Для --ref требуется значение"
            GIT_REF="$2"
            MODE="git"
            shift 2
            ;;
        --prefix)
            [[ $# -ge 2 ]] || die "Для --prefix требуется путь"
            PREFIX="$2"
            shift 2
            ;;
        --no-default-features)
            NO_DEFAULT_FEATURES=1
            shift
            ;;
        --no-desktop-entry)
            NO_DESKTOP_ENTRY=1
            shift
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "Неизвестный аргумент: $1 (см. --help)"
            ;;
    esac
done

BIN_DIR="${PREFIX}/bin"
BIN_DEST="${BIN_DIR}/aniwatch-desktop"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
DESKTOP_FILE="${DATA_HOME}/applications/aniwatch.desktop"
ICON_DIR="${DATA_HOME}/icons/hicolor/512x512/apps"
ICON_DEST="${ICON_DIR}/aniwatch.png"

if [[ "$UNINSTALL" -eq 1 ]]; then
    info "Удаление Aniwatch-rs..."
    rm -f "$BIN_DEST" "$DESKTOP_FILE" "$ICON_DEST"
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "${DATA_HOME}/applications" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "${DATA_HOME}/icons/hicolor" >/dev/null 2>&1 || true
    fi
    info "Удалено: ${BIN_DEST}"
    exit 0
fi

OS="$(uname -s)"
ARCH="$(uname -m)"

download_to() {
    local url="$1"
    local out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$url" -o "$out"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$out" "$url"
    else
        die "Требуется curl или wget"
    fi
}

fetch_text() {
    local url="$1"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -H "Accept: application/vnd.github+json" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- --header="Accept: application/vnd.github+json" "$url"
    else
        die "Требуется curl или wget"
    fi
}

normalize_tag() {
    local raw="$1"
    if [[ "$raw" == v* ]]; then
        printf '%s' "$raw"
    else
        printf 'v%s' "$raw"
    fi
}

TMPDIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMPDIR"
}
trap cleanup EXIT

if [[ "$MODE" == "release" ]]; then
    if [[ "$OS" != "Linux" || ( "$ARCH" != "x86_64" && "$ARCH" != "amd64" ) ]]; then
        die "Готовые релизные архивы доступны только для Linux x86_64 (обнаружено: ${OS} ${ARCH}). Используйте --git или scripts/install.ps1 на Windows."
    fi
    command -v tar >/dev/null 2>&1 || die "Требуется утилита tar"

    if [[ -n "$VERSION" ]]; then
        TAG="$(normalize_tag "$VERSION")"
    else
        info "Получение последнего релиза ${REPO}..."
        API_JSON="$(fetch_text "https://api.github.com/repos/${REPO}/releases/latest")" \
            || die "Не удалось получить список релизов с GitHub API"
        TAG="$(printf '%s\n' "$API_JSON" | grep -m1 '"tag_name"' | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')"
        [[ -n "$TAG" ]] || die "Не удалось определить тег последнего релиза"
    fi

    ASSET="aniwatch-${TAG}-linux-x86_64.tar.gz"
    URL="https://github.com/${REPO}/releases/download/${TAG}/${ASSET}"
    ARCHIVE="${TMPDIR}/${ASSET}"

    info "Скачивание ${ASSET}..."
    download_to "$URL" "$ARCHIVE" || die "Не удалось скачать ${URL}"

    info "Распаковка архива..."
    tar -tzf "$ARCHIVE" >/dev/null || die "Архив повреждён: ${ASSET}"
    tar -xzf "$ARCHIVE" -C "$TMPDIR"

    BIN_SRC="$(find "$TMPDIR" -type f -name 'aniwatch-desktop' | head -n1 || true)"
    [[ -n "$BIN_SRC" ]] || die "В архиве не найден бинарник aniwatch-desktop"
else
    command -v git >/dev/null 2>&1 || die "Для --git требуется git"
    command -v cargo >/dev/null 2>&1 || die "Для --git требуется cargo (https://rustup.rs)"

    SRC_DIR="${TMPDIR}/Aniwatch-rs"
    REPO_URL="https://github.com/${REPO}.git"

    if [[ -n "$GIT_REF" ]]; then
        info "Клонирование ${REPO_URL} (${GIT_REF})..."
        if ! git clone --depth 1 --branch "$GIT_REF" "$REPO_URL" "$SRC_DIR" 2>/dev/null; then
            mkdir -p "$SRC_DIR"
            git -C "$SRC_DIR" init -q
            git -C "$SRC_DIR" remote add origin "$REPO_URL"
            git -C "$SRC_DIR" fetch --depth 1 origin "$GIT_REF"
            git -C "$SRC_DIR" checkout -q FETCH_HEAD
        fi
    else
        info "Клонирование ${REPO_URL}..."
        git clone --depth 1 "$REPO_URL" "$SRC_DIR"
    fi

    CARGO_ARGS=(build --release -p aniwatch-desktop)
    if [[ "$NO_DEFAULT_FEATURES" -eq 1 ]]; then
        CARGO_ARGS+=(--no-default-features)
        info "Сборка без встроенного libmpv (--no-default-features)..."
    else
        info "Сборка со встроенным libmpv..."
    fi
    (cd "$SRC_DIR" && cargo "${CARGO_ARGS[@]}")

    BIN_SRC="${SRC_DIR}/target/release/aniwatch-desktop"
    [[ -f "$BIN_SRC" ]] || die "Бинарник не найден после сборки: ${BIN_SRC}"
fi

info "Установка в ${BIN_DEST}..."
install -Dm755 "$BIN_SRC" "$BIN_DEST"

if [[ "$OS" == "Linux" && "$NO_DESKTOP_ENTRY" -eq 0 ]]; then
    ICON_SRC=""
    if [[ "$MODE" == "git" && -f "${SRC_DIR}/assets/icon-512.png" ]]; then
        ICON_SRC="${SRC_DIR}/assets/icon-512.png"
    elif [[ "$MODE" == "release" ]]; then
        ICON_SRC="$(find "$TMPDIR" -type f \( -name 'icon-512.png' -o -name 'aniwatch.png' \) | head -n1 || true)"
        if [[ -z "$ICON_SRC" ]]; then
            ICON_TMP="${TMPDIR}/aniwatch.png"
            ICON_REF="${TAG:-master}"
            if download_to "https://raw.githubusercontent.com/${REPO}/${ICON_REF}/assets/icon-512.png" "$ICON_TMP" 2>/dev/null \
                || download_to "https://raw.githubusercontent.com/${REPO}/master/assets/icon-512.png" "$ICON_TMP" 2>/dev/null; then
                ICON_SRC="$ICON_TMP"
            fi
        fi
    fi
    if [[ -n "$ICON_SRC" && -f "$ICON_SRC" ]]; then
        install -Dm644 "$ICON_SRC" "$ICON_DEST"
        if command -v gtk-update-icon-cache >/dev/null 2>&1; then
            gtk-update-icon-cache -f -t "${DATA_HOME}/icons/hicolor" >/dev/null 2>&1 || true
        fi
    else
        warn "Не удалось установить иконку aniwatch.png (будет использоваться встроенная иконка окна)."
    fi

    mkdir -p "${DATA_HOME}/applications"
    cat >"$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=Aniwatch
Comment=Просмотр и учёт аниме
Exec="${BIN_DEST}" %u
Icon=aniwatch
Terminal=false
Categories=AudioVideo;Video;Player;
MimeType=x-scheme-handler/aniwatch;
StartupWMClass=aniwatch-desktop
EOF
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "${DATA_HOME}/applications" >/dev/null 2>&1 || true
    fi
    if command -v xdg-mime >/dev/null 2>&1; then
        xdg-mime default aniwatch.desktop x-scheme-handler/aniwatch >/dev/null 2>&1 || true
    fi
    info "Создан ярлык ${DESKTOP_FILE}"
fi

if [[ "$OS" == "Linux" ]] && command -v ldd >/dev/null 2>&1; then
    MISSING="$(ldd "$BIN_DEST" 2>/dev/null | grep 'not found' || true)"
    if [[ -n "$MISSING" ]]; then
        warn "Не найдены системные библиотеки:"
        printf '%s\n' "$MISSING" >&2
        warn "Для встроенного плеера установите libmpv, EGL и GL (или пересоберите с --git --no-default-features)."
    fi
fi

case ":$PATH:" in
    *":${BIN_DIR}:"*) ;;
    *)
        warn "${BIN_DIR} не найден в PATH. Добавьте в shell-профиль:"
        printf '  export PATH="%s:$PATH"\n' "$BIN_DIR" >&2
        ;;
esac

info "Готово! Запуск: aniwatch-desktop"
if [[ "$MODE" == "git" && "$NO_DEFAULT_FEATURES" -eq 0 ]]; then
    info "Для шейдеров Anime4K можно запустить ./scripts/install-anime4k-shaders.sh из клонированного репозитория."
fi
