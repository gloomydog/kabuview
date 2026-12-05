#!/usr/bin/env bash
# KabuView。画面は Rust（bin/kabuview-rs）、データ取得・計算は .venv の Python（kabuview.server）を裏で起動
cd "$(dirname "$0")"
BIN=bin/kabuview-rs
# 自分でビルドした新しいバイナリがあればそちらを使う
[ -x rs/target/release/kabuview-rs ] && [ rs/target/release/kabuview-rs -nt "$BIN" ] && BIN=rs/target/release/kabuview-rs
exec "$BIN" "$@"
