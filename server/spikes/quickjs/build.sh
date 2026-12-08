#!/usr/bin/env bash
# Bundles the terminal's SDK runtime for the QuickJS spike and prints the numbers.
set -euo pipefail
cd "$(dirname "$0")"

npx esbuild entry.ts \
  --bundle \
  --format=iife \
  --target=es2020 \
  --minify \
  --outfile=bundle.js \
  --log-level=warning

cargo run --release --quiet
