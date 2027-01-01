#!/usr/bin/env sh
# Build the single-artifact WASI runtime (`kestrel-wasi.wasm`), with the draft of its WIT interface.
# Usage:
#   ./scripts/build-wasi.sh [output-dir] [target]

set -eu

OUT_DIR="${1:-dist/wasi}"
TARGET="${2:-wasm32-wasip2}"
ROOT_DIR="$(pwd)"

cargo build --target "$TARGET" --release -p kestrel-wasi

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

cp "${ROOT_DIR}/target/${TARGET}/release/kestrel-wasi.wasm" "${OUT_DIR}/kestrel-wasi.wasm"
cp "${ROOT_DIR}/crates/kestrel-wasi/wit/kestrel.wit" "${OUT_DIR}/kestrel.wit"
cp "${ROOT_DIR}/crates/kestrel-wasi/README.md" "${OUT_DIR}/README.md"
cp "${ROOT_DIR}/LICENSE" "${OUT_DIR}/LICENSE"

printf 'Built Kestrel WASI component in %s (%s)\n' "$OUT_DIR" "$TARGET"
