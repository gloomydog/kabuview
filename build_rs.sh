#!/usr/bin/env bash
# Rust 版 GUI を自分でビルドする（要 Rust: https://rustup.rs）。初回は数分かかる
set -euo pipefail
cd "$(dirname "$0")/rs"
cargo build --release
mkdir -p ../bin && cp target/release/kabuview-rs ../bin/kabuview-rs
echo "built: bin/kabuview-rs"
