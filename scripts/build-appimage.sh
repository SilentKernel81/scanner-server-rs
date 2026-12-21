#!/bin/bash
# ============================================================================
# Builds dist/Card_Scanner-<arch>.AppImage: the desktop program for one computer
# with a webcam (no separate server). It runs `card-server --app`, which keeps
# its data in ~/.mtg-scanner, starts the bundled card-station beside it, shows a
# tray icon and opens the browser.
#
# Inside (usr/bin): card-server, card-station, ONNX Runtime (+ the WebGPU
# plugin when present), the OCR models, corner_net.onnx, foil_net.onnx;
# usr/app: config.yaml (the station's settings), LICENSE.
# Not inside: the card data and the picture index (too big; the first start
# downloads the card data, the picture index is built or imported).
#
# Needs models/runtime/ (scripts/fetch-ocr-runtime.sh). The camera station alone
# for extra cameras: scripts/build-station-appimage.sh.
# ============================================================================

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD="$ROOT/build/appimage"
CACHE="$ROOT/build/cache"
APPDIR="$BUILD/AppDir"
BIN="$APPDIR/usr/bin"
APP="$APPDIR/usr/app"
RUNTIME="$ROOT/models/runtime"
ARCH="$(uname -m)"

case "$ARCH" in
    x86_64|aarch64) ;;
    *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

step() { echo; echo "== $1"; }
command -v cargo > /dev/null || { echo "Missing: cargo (install Rust via rustup)" >&2; exit 1; }
for need in "$RUNTIME/libonnxruntime.so.1" "$RUNTIME/ocr_models/normalized-config.json" \
            "$ROOT/models/corner_net.onnx" "$ROOT/models/foil_net.onnx"; do
    [ -f "$need" ] || { echo "Missing: $need (run scripts/fetch-ocr-runtime.sh)" >&2; exit 1; }
done

rm -rf "$APPDIR"
mkdir -p "$BIN" "$APP" "$CACHE" "$ROOT/dist"

step "Build card-server and card-station (Rust release)"
# The build stamp (logs, crash log, support file): this checkout's commit
export CARD_BUILD="${CARD_BUILD:-}"
if ! cargo build --release --offline --manifest-path "$ROOT/Cargo.toml" -p card-server -p card-station 2>/dev/null; then
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p card-server -p card-station
fi
for b in card-server card-station; do
    cp "$ROOT/target/release/$b" "$BIN/$b"
    command -v strip > /dev/null && strip "$BIN/$b" || true
    chmod +x "$BIN/$b"
    echo "$b: $(du -h "$BIN/$b" | cut -f1)"
done

step "Bundle the models and ONNX Runtime"
cp "$ROOT/models/corner_net.onnx" "$ROOT/models/foil_net.onnx" "$BIN/"
if [ -f "$ROOT/models/ft_net.onnx" ]; then
    cp "$ROOT/models/ft_net.onnx" "$BIN/"
fi
cp -L "$RUNTIME/libonnxruntime.so.1" "$BIN/"
if [ -f "$RUNTIME/libonnxruntime_providers_webgpu.so" ]; then
    cp -L "$RUNTIME/libonnxruntime_providers_webgpu.so" "$BIN/"
else
    echo "No WebGPU plugin: OCR runs on the CPU"
fi
cp -rL "$RUNTIME/ocr_models" "$BIN/ocr_models"
cp "$ROOT/config.yaml" "$ROOT/LICENSE" "$APP/"

step "AppImage"
cp "$ROOT/packaging/AppRun" "$APPDIR/AppRun"
cp "$ROOT/packaging/mtg-scanner.desktop" "$ROOT/packaging/mtg-scanner.svg" "$APPDIR/"
chmod +x "$APPDIR/AppRun"
ln -sf mtg-scanner.svg "$APPDIR/.DirIcon"

if command -v appimagetool > /dev/null; then
    TOOL=(appimagetool)
else
    tool_file="$CACHE/appimagetool-$ARCH.AppImage"
    [ -f "$tool_file" ] || curl -fL --progress-bar -o "$tool_file" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
    chmod +x "$tool_file"
    TOOL=("$tool_file" --appimage-extract-and-run)
fi
runtime_file="$CACHE/runtime-$ARCH"
if [ ! -f "$runtime_file" ]; then
    curl -fL --progress-bar -o "$runtime_file" \
        "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$ARCH"
fi

OUTPUT="$ROOT/dist/Card_Scanner-$ARCH.AppImage"
TMP_OUTPUT="$OUTPUT.tmp"
rm -f "$TMP_OUTPUT"
ARCH="$ARCH" "${TOOL[@]}" --runtime-file "$runtime_file" "$APPDIR" "$TMP_OUTPUT"
mv -f "$TMP_OUTPUT" "$OUTPUT"

echo
echo "✓ $OUTPUT ($(du -h "$OUTPUT" | cut -f1))"
