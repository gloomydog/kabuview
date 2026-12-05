#!/usr/bin/env bash
# Rust 計算コア（kabuview/_native/libmvcore.so）を再ビルドする。要 Rust（https://rustup.rs）
set -euo pipefail
cd "$(dirname "$0")/rust/mvcore"
cargo build --release
cp target/release/libmvcore.so ../../kabuview/_native/libmvcore.so
cd ../..
"${PYTHON:-.venv/bin/python}" -c "from kabuview import fast; print('core:', fast.STATUS)"
