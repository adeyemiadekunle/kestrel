#!/bin/sh
# Checks that every package has the same version, and with an argument (`v0.10.0`) that it is this one.
set -eu
cd "$(dirname "$0")/.."
found=$(mktemp)
trap 'rm -f "$found"' EXIT

cargo metadata --no-deps --format-version 1 | jq -r '
  .packages[] | "\(.name) \(.version)",
  (.name as $in | .dependencies[] | select(.path) | "\($in)->\(.name) \(.req | ltrimstr("^"))")' > "$found"
jq -r '"\(.name) \(.version)"' sdks/node/package.json crates/kestrel-wasm/package.json editors/vscode/package.json >> "$found"
sed -n 's/^version = "\(.*\)"$/pyproject.toml \1/p' sdks/python/pyproject.toml >> "$found"
sed -n 's/^__version__ = "\(.*\)"$/kestrel_sdk.__version__ \1/p' \
  sdks/python/src/kestrel_sdk/__init__.py >> "$found"
sed -n 's/.*This page describes version \([0-9][0-9.]*\)\..*/site\/api.md \1/p' \
  examples/wasm-vite/site/api.md >> "$found"
# Every version in these, also those in the addresses of downloads.
for file in editors/zed/extension.toml editors/acp-registry/agent.json; do
  grep -Eo '(^version = "|"version": "|/v|kestrel-v)[0-9]+\.[0-9]+\.[0-9]+' "$file" |
    sed "s|^[^0-9]*|$file |" | sort -u >> "$found"
done
sed -n 's/^package kestrel:runtime@\(.*\);$/kestrel.wit \1/p' crates/kestrel-wasi/wit/kestrel.wit >> "$found"
for file in edge mcp; do
  sed -n "s/.*version.*\"\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)\".*/$file.js \1/p" \
    "crates/kestrel-wasm/js/$file.js" >> "$found"
done
cat "$found"

expected=${1:-$(sed -n '1s/.* //p' "$found")}
expected=${expected#v}
if ! awk -v v="$expected" '$2 != v { bad = 1 } END { exit bad }' "$found"; then
  echo "Not every package has version $expected" >&2
  exit 1
fi
