#!/usr/bin/env bash
# Builds the browser screen into web/dist, which the next `cargo build` of
# council embeds. Needs: rustup target add wasm32-unknown-unknown
set -euo pipefail
cd "$(dirname "$0")"
version=0.2.130
bindgen=$(command -v wasm-bindgen || echo tools/bin/wasm-bindgen)
if [ "$("$bindgen" --version 2>/dev/null | awk '{print $2}')" != "$version" ]; then
    cargo install wasm-bindgen-cli --version "$version" --locked --root tools
    bindgen=tools/bin/wasm-bindgen
fi
cargo build --release --locked --target wasm32-unknown-unknown
"$bindgen" --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir dist --out-name web target/wasm32-unknown-unknown/release/web.wasm
echo "built web/dist; now: cargo build --release"
