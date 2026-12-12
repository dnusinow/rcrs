#!/bin/sh
set -eu

cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release --target wasm32-unknown-unknown
mkdir -p ../public/lab
cp target/wasm32-unknown-unknown/release/rcrs_browser_lab.wasm ../public/lab/rcrs.wasm
chmod 644 ../public/lab/rcrs.wasm
