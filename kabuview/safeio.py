"""設定ファイルの安全な読み書き。

- 書き込みは一時ファイル → rename（途中で落ちても元のファイルは壊れない）
- settings.json は Rust 版と Python が両方書くので、`<file>.lock` を flock して「読む → 変更 → 書く」を排他にする
  （Rust 側も同じロックファイルを File::lock = flock で取る）
- 設定ファイルは権限 600（API キー・連絡先 e-mail を含むため）
"""
from __future__ import annotations

import fcntl
import json
import os
import tempfile
from contextlib import contextmanager
from pathlib import Path


def atomic_write(path, data: bytes | str, mode: int = 0o600) -> None:
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        data = data.encode()
    fd, tmp = tempfile.mkstemp(prefix=path.name + ".", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


@contextmanager
def locked(path):
    """path と同じ場所の <name>.lock を排他ロック（プロセス間）"""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    lock = path.with_name(path.name + ".lock")
    fd = os.open(lock, os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)


def read_json(path, default):
    try:
        return json.loads(Path(path).read_text())
    except Exception:
        return default


def update_json(path, fn) -> dict:
    """ロックしたまま読み直して fn(dict) で変更し、原子的に書き戻す。変更後の dict を返す"""
    with locked(path):
        cur = read_json(path, {})
        if not isinstance(cur, dict):
            cur = {}
        fn(cur)
        atomic_write(path, json.dumps(cur, indent=1))
        return cur


def secure_existing(path) -> None:
    """既存ファイルの権限を 600 に（起動時に一度）"""
    try:
        p = Path(path)
        if p.exists() and (p.stat().st_mode & 0o077):
            os.chmod(p, 0o600)
    except OSError:
        pass
