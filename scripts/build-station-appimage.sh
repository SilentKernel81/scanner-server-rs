#!/bin/bash
# ============================================================================
# Builds dist/Card_Scanner_Station-<arch>.AppImage: the native Rust USB camera
# station (card-station) with CornerNet, libonnxruntime.so.1, config.yaml, and
# built-in Linux system tray icon.
# ============================================================================

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD="$ROOT/build/station-appimage"
CACHE="$ROOT/build/cache"
APPDIR="$BUILD/AppDir"
BIN="$APPDIR/usr/bin"
APP="$APPDIR/usr/app"
ARCH="$(uname -m)"

case "$ARCH" in
    x86_64|aarch64) ;;
    *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

step() { echo; echo "== $1"; }
command -v cargo > /dev/null || { echo "Missing: cargo (install Rust via rustup)" >&2; exit 1; }

rm -rf "$APPDIR"
mkdir -p "$BIN" "$APP" "$CACHE" "$ROOT/dist"

step "Build card-station (Rust release)"
if ! cargo build --release --offline --manifest-path "$ROOT/Cargo.toml" -p card-station 2>/dev/null; then
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p card-station
fi

cp "$ROOT/target/release/card-station" "$BIN/card-station"
if command -v strip > /dev/null; then
    strip "$BIN/card-station" || true
fi
chmod +x "$BIN/card-station"
echo "Binary size: $(du -h "$BIN/card-station" | cut -f1)"

step "Bundle CornerNet model, ONNX Runtime, and config"
if [ -f "$ROOT/models/corner_net.onnx" ]; then
    cp "$ROOT/models/corner_net.onnx" "$BIN/corner_net.onnx"
fi

ORT_LIB=""
for candidate in \
    "${ORT_DYLIB_PATH:-}" \
    "$ROOT/models/runtime/libonnxruntime.so.1" \
    "/usr/lib/libonnxruntime.so.1" \
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1" \
    "/usr/local/lib/libonnxruntime.so.1"; do
    if [ -n "$candidate" ] && [ -f "$candidate" ]; then
        ORT_LIB="$candidate"
        break
    fi
done
if [ -n "$ORT_LIB" ]; then
    cp -L "$ORT_LIB" "$BIN/libonnxruntime.so.1"
    echo "Bundled ONNX Runtime: $ORT_LIB ($(du -h "$BIN/libonnxruntime.so.1" | cut -f1))"
else
    echo "Warning: libonnxruntime.so.1 not found; CornerNet will fall back to outline detector" >&2
fi

cp "$ROOT/config.yaml" "$ROOT/LICENSE" "$APP/"

step "AppImage"
cp "$ROOT/packaging/AppRun.station" "$APPDIR/AppRun"
cp "$ROOT/packaging/mtg-scanner-station.desktop" "$ROOT/packaging/mtg-scanner-station.svg" "$APPDIR/"
chmod +x "$APPDIR/AppRun"
ln -sf mtg-scanner-station.svg "$APPDIR/.DirIcon"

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

OUTPUT="$ROOT/dist/Card_Scanner_Station-$ARCH.AppImage"
TMP_OUTPUT="$OUTPUT.tmp"
rm -f "$TMP_OUTPUT"
ARCH="$ARCH" "${TOOL[@]}" --runtime-file "$runtime_file" "$APPDIR" "$TMP_OUTPUT"
mv -f "$TMP_OUTPUT" "$OUTPUT"

echo
echo "✓ $OUTPUT ($(du -h "$OUTPUT" | cut -f1))"
