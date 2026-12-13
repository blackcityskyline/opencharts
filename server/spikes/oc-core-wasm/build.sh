#!/usr/bin/env bash
# 56.12: the wasm module and the native timings. Run from this directory.
set -euo pipefail
cargo build --release --target wasm32-unknown-unknown
wasm=target/wasm32-unknown-unknown/release/oc_core_wasm_spike.wasm
echo "wasm raw: $(stat -c %s "$wasm") bytes"
echo "wasm gzip: $(gzip -9 -c "$wasm" | wc -c) bytes"
cargo run -q --release --bin bench
