#!/usr/bin/env sh
# Build the publish-ready @kestrel-code/wasm npm package via wasm-pack.
# Usage:
#   ./scripts/build-wasm-npm.sh [output-dir]

set -eu

OUT_DIR="${1:-dist/wasm-npm}"
ROOT_DIR="$(pwd)"

if ! command -v wasm-pack >/dev/null 2>&1; then
    printf 'error: wasm-pack is required to build the npm package (install via: cargo install wasm-pack)\n' >&2
    exit 1
fi

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

# wasm-pack resolves --out-dir relative to the crate directory; pass an absolute path.
ABS_OUT_DIR="$(cd "$OUT_DIR" && pwd)"

wasm-pack build crates/kestrel-wasm \
    --target web \
    --release \
    --out-dir "$ABS_OUT_DIR" \
    --out-name kestrel_wasm

# Overlay our curated @kestrel-code/wasm package.json, TypeScript SDK, adapters, web demo, and docs.
cp "${ROOT_DIR}/crates/kestrel-wasm/package.json" "${ABS_OUT_DIR}/package.json"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/index.js" "${ABS_OUT_DIR}/index.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/index.d.ts" "${ABS_OUT_DIR}/index.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/mcp.js" "${ABS_OUT_DIR}/mcp.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/mcp.d.ts" "${ABS_OUT_DIR}/mcp.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/sandbox.js" "${ABS_OUT_DIR}/sandbox.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/sandbox.d.ts" "${ABS_OUT_DIR}/sandbox.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/edge.js" "${ABS_OUT_DIR}/edge.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/edge.d.ts" "${ABS_OUT_DIR}/edge.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/local.js" "${ABS_OUT_DIR}/local.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/local.d.ts" "${ABS_OUT_DIR}/local.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/bridge.js" "${ABS_OUT_DIR}/bridge.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/bridge.d.ts" "${ABS_OUT_DIR}/bridge.d.ts"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/ide.js" "${ABS_OUT_DIR}/ide.js"
cp "${ROOT_DIR}/crates/kestrel-wasm/js/ide.d.ts" "${ABS_OUT_DIR}/ide.d.ts"
mkdir -p "${ABS_OUT_DIR}/web"
cp "${ROOT_DIR}/crates/kestrel-wasm/web/index.html" "${ABS_OUT_DIR}/web/index.html"
cp "${ROOT_DIR}/crates/kestrel-wasm/README.md" "${ABS_OUT_DIR}/README.md"
cp "${ROOT_DIR}/LICENSE" "${ABS_OUT_DIR}/LICENSE"
rm -f "${ABS_OUT_DIR}/.gitignore"

printf 'Built @kestrel-code/wasm package in %s\n' "$ABS_OUT_DIR"
