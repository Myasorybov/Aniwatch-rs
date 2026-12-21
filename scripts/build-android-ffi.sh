#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin:$HOME/.local/bin"
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"

if [[ ! -d "$ANDROID_NDK_HOME" ]]; then
  echo "ERROR: ANDROID_NDK_HOME not found at $ANDROID_NDK_HOME" >&2
  exit 1
fi

OUT_DIR="${1:-$ROOT_DIR/android/app/build/generated/aniwatch}"
JNI_DIR="$OUT_DIR/jniLibs"
KOTLIN_OUT="$OUT_DIR/kotlin"
mkdir -p "$JNI_DIR" "$KOTLIN_OUT"

echo "Building aniwatch-ffi for arm64-v8a and x86_64 (profile: android-release)..."
cargo ndk \
  -t arm64-v8a \
  -t x86_64 \
  -o "$JNI_DIR" \
  build -p aniwatch-ffi --lib --profile android-release

ARM64_SO="$JNI_DIR/arm64-v8a/libaniwatch_ffi.so"
if [[ ! -f "$ARM64_SO" ]]; then
  echo "ERROR: missing $ARM64_SO" >&2
  exit 1
fi

SIZE_BYTES=$(stat -c%s "$ARM64_SO")
SIZE_MIB=$(awk "BEGIN { printf \"%.2f\", $SIZE_BYTES / 1048576 }")
LIMIT_BYTES=16777216

echo "arm64-v8a libaniwatch_ffi.so size: ${SIZE_BYTES} bytes (${SIZE_MIB} MiB)"
if [[ "$SIZE_BYTES" -gt "$LIMIT_BYTES" ]]; then
  echo "ERROR: libaniwatch_ffi.so exceeds 16 MiB budget (${SIZE_BYTES} > ${LIMIT_BYTES})" >&2
  exit 1
fi

echo "Generating UniFFI Kotlin bindings..."
cargo build -p aniwatch-ffi
cargo run -p aniwatch-ffi --bin uniffi-bindgen -- generate \
  --library "$ROOT_DIR/target/debug/libaniwatch_ffi.so" \
  --language kotlin \
  --out-dir "$KOTLIN_OUT" \
  --no-format

echo "Android FFI build and Kotlin binding generation complete."
