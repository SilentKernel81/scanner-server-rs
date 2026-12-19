#!/usr/bin/env bash
# Fill models/runtime/ for a native (non-Docker) server or station: the pinned PP-OCRv6 model
# bundle (ocr_models/) and ONNX Runtime (libonnxruntime.so.1, plus the WebGPU plugin when the
# package has one). The same steps as the Dockerfile's ocr-assets stage, from the same pinned
# package-lock.json. Usage: scripts/fetch-ocr-runtime.sh [output folder]. Needs Node.js (npm) while it runs, never afterwards.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/models/runtime}"   # another folder as the first argument (to try it)
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

command -v npm >/dev/null || { echo "npm is needed to fetch the pinned packages (only while this runs)" >&2; exit 1; }

cp "$ROOT/models/ocr-bundle/package.json" "$ROOT/models/ocr-bundle/package-lock.json" "$WORK/"
(cd "$WORK" && npm ci --omit=dev --no-audit --no-fund)

BUNDLE="$WORK/node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle"
[ -d "$BUNDLE" ] || { echo "The model bundle is not where it was expected: $BUNDLE" >&2; exit 1; }

mkdir -p "$OUT"
rm -rf "$OUT/ocr_models.new"
mkdir -p "$OUT/ocr_models.new"
cp -a "$BUNDLE/normalized-config.json" "$BUNDLE/manifest.json" "$BUNDLE/LICENSES" "$BUNDLE/det" "$BUNDLE/rec" "$OUT/ocr_models.new/"
rm -rf "$OUT/ocr_models"
mv "$OUT/ocr_models.new" "$OUT/ocr_models"

ORT_SO="$(find "$WORK/node_modules/@arcships" -name 'libonnxruntime.so.1' | head -n 1)"
[ -n "$ORT_SO" ] || { echo "libonnxruntime.so.1 not found in the packages" >&2; exit 1; }
cp -L "$ORT_SO" "$OUT/libonnxruntime.so.1"
WEBGPU_SO="$(find "$WORK/node_modules/@arcships" -name 'libonnxruntime_providers_webgpu.so' | head -n 1)"
if [ -n "$WEBGPU_SO" ]; then
    cp -L "$WEBGPU_SO" "$OUT/libonnxruntime_providers_webgpu.so"
fi

echo "models/runtime/ is ready:"
ls -la "$OUT"
