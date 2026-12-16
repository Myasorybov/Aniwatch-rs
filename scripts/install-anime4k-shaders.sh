#!/usr/bin/env bash
set -euo pipefail

# Installs official MIT-licensed Anime4K v4.0.1 GLSL shaders for MPV.
# Uses local ~/.config/mpv/shaders/Anime4K if present, otherwise downloads from GitHub.
OUT_DIR="${1:-${XDG_DATA_HOME:-$HOME/.local/share}/aniwatch/shaders}"
LOCAL_MPV_DIR="${HOME}/.config/mpv/shaders/Anime4K"
BASE_URL="https://raw.githubusercontent.com/bloc97/Anime4K/v4.0.1/glsl"

SHADERS=(
  "Restore/Anime4K_Clamp_Highlights.glsl"
  "Restore/Anime4K_Restore_CNN_M.glsl"
  "Restore/Anime4K_Restore_CNN_VL.glsl"
  "Restore/Anime4K_Restore_CNN_Soft_VL.glsl"
  "Upscale/Anime4K_Upscale_CNN_x2_M.glsl"
  "Upscale/Anime4K_Upscale_CNN_x2_VL.glsl"
  "Upscale/Anime4K_AutoDownscalePre_x2.glsl"
  "Upscale/Anime4K_AutoDownscalePre_x4.glsl"
  "Upscale+Denoise/Anime4K_Upscale_Denoise_CNN_x2_VL.glsl"
)

mkdir -p "$OUT_DIR"

for rel in "${SHADERS[@]}"; do
  name="$(basename "$rel")"
  dest="$OUT_DIR/$name"
  tmp="$dest.tmp"

  if [[ -f "$LOCAL_MPV_DIR/$name" ]]; then
    cp "$LOCAL_MPV_DIR/$name" "$tmp"
  else
    curl -fsSL --retry 2 --connect-timeout 10 "$BASE_URL/$rel" -o "$tmp"
  fi

  if ! grep -q '^//!HOOK' "$tmp"; then
    rm -f "$tmp"
    echo "ERROR: $name does not contain //!HOOK" >&2
    exit 1
  fi
  mv "$tmp" "$dest"
  echo "Installed $dest"
done

echo "All ${#SHADERS[@]} Anime4K v4.0.1 shaders installed in $OUT_DIR"
