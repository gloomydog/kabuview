"""Rust 製の計算コア（kabuview/_native/libmvcore.so）を ctypes で呼ぶ。無ければ pandas / numpy で同じ計算。

無効化: 環境変数 KABUVIEW_NO_RUST=1。再ビルド: ./build_rust.sh
"""
from __future__ import annotations

import ctypes
import os
from pathlib import Path

import numpy as np
import pandas as pd

_LIB = None
STATUS = "python"


def _load():
    global _LIB, STATUS
    if os.environ.get("KABUVIEW_NO_RUST"):
        STATUS = "python (KABUVIEW_NO_RUST)"
        return
    f = Path(__file__).with_name("_native") / "libmvcore.so"
    if not f.exists():
        STATUS = "python (libmvcore.so not found)"
        return
    try:
        lib = ctypes.CDLL(str(f))
        P = ctypes.c_void_p
        S = ctypes.c_size_t
        I = ctypes.c_ssize_t
        lib.mv_rolling_mean.argtypes = [P, S, S, I, I, S, S, P, I, I]
        lib.mv_rolling_extreme.argtypes = [P, S, S, I, I, S, S, ctypes.c_int, P, I, I]
        lib.mv_and_count.argtypes = [P, P, S, S, P]
        if hasattr(lib, "mv_and_count_bits"):
            lib.mv_and_count_bits.argtypes = [P, P, S, S, P]
        if hasattr(lib, "mv_prepare"):
            lib.mv_prepare.argtypes = [P, I, I] * 4 + [P, S, S] + [P] * 10
        if hasattr(lib, "mv_prev_extreme_bits"):
            lib.mv_prev_extreme_bits.argtypes = [P, S, S, I, I, S, ctypes.c_int, P, P, P]
        lib.mv_version.restype = ctypes.c_int
        lib.mv_version()
        _LIB, STATUS = lib, f"rust v{lib.mv_version()}"
    except OSError as e:
        STATUS = f"python ({e})"


_load()


def enabled() -> bool:
    return _LIB is not None


def _f64(a) -> np.ndarray:
    """コピーなしで float64 の 2次元配列に（DataFrame は通常 F 順のまま渡せる）"""
    if isinstance(a, (pd.DataFrame, pd.Series)):
        a = a.to_numpy(dtype=np.float64, copy=False)
    a = np.asarray(a, dtype=np.float64)
    if a.ndim == 1:
        a = a[:, None]
    if a.size and (a.strides[0] % a.itemsize or a.strides[1] % a.itemsize):
        a = np.ascontiguousarray(a)          # ストライドが要素単位でない場合だけコピー
    return a


def rolling(a, window: int, min_periods: int | None = None, kind: str = "mean") -> np.ndarray:
    """列ごとのローリング mean / max / min（pandas と同じ欠損処理）。2次元 → 2次元 ndarray（F 順）"""
    mp = window if min_periods is None else min_periods
    if _LIB is None:
        df = a if isinstance(a, pd.DataFrame) else pd.DataFrame(np.asarray(a, float))
        r = df.rolling(window, min_periods=mp)
        return getattr(r, kind)().to_numpy(np.float64)
    x = _f64(a)
    rows, cols = x.shape
    out = np.empty((rows, cols), np.float64, order="F")
    if rows and cols:
        it = x.itemsize
        rs, cs = x.strides[0] // it, x.strides[1] // it
        ors, ocs = out.strides[0] // it, out.strides[1] // it
        if kind == "mean":
            _LIB.mv_rolling_mean(x.ctypes.data, rows, cols, rs, cs, window, mp, out.ctypes.data, ors, ocs)
        else:
            _LIB.mv_rolling_extreme(x.ctypes.data, rows, cols, rs, cs, window, mp, 1 if kind == "max" else 0,
                                    out.ctypes.data, ors, ocs)
    return out


PREP_MA = (20, 40, 50, 200)
PREP_PERIODS = (21, 63, 126, 252)
PREP_SNAP = ("sma50", "sma150", "sma200", "sma200_prev", "hi52", "lo52", "adr", "dvol50", "close", "chg", "rs_score")


def has_prepare() -> bool:
    return _LIB is not None and hasattr(_LIB, "mv_prepare")


def prepare_core(close, high, low, volume, rows: np.ndarray) -> dict:
    """Breadth の前計算を Rust コアで1回の読み込みで（breadth.prepare の重い部分）。
    close / high / low / volume: (日付 × 銘柄) の DataFrame か 2次元配列（volume は None 可。コピーしないで渡す）、
    rows: 使う行の番号（祝日などを除く）。ビットの配列は Bits、数値は float32 / float64 の ndarray で返す"""
    arrs = [_f64(x) for x in (close, high, low)] + [None if volume is None else _f64(volume)]
    nrow, cols = len(rows), arrs[0].shape[1]
    for a in arrs[1:]:
        if a is not None and a.shape != arrs[0].shape:
            raise ValueError("prepare_core: shape mismatch")
    rows = np.ascontiguousarray(rows, dtype=np.int64)
    nbytes = (cols + 7) // 8
    z = lambda k: np.zeros((k, nrow, nbytes), np.uint8)
    bits, above, ma_valid, flags = z(5), z(len(PREP_MA)), z(len(PREP_MA)), z(4 * len(PREP_PERIODS))
    valid = np.zeros((len(PREP_PERIODS), nrow), np.uint8)
    prev_close = np.empty((nrow, cols), np.float32)
    has_v = arrs[3] is not None
    dvol = np.empty((nrow, cols), np.float32) if has_v else None
    vol32 = np.empty((nrow, cols), np.float32) if has_v else None
    rs = np.empty((nrow, cols), np.float32, order="F")
    snap = np.empty((len(PREP_SNAP), cols), np.float64)
    args = []
    for a in arrs:
        if a is None:
            args += [None, 0, 0]
        else:
            it = a.itemsize
            args += [a.ctypes.data, a.strides[0] // it, a.strides[1] // it]
    ptr = lambda a: None if a is None else a.ctypes.data
    if nrow and cols:
        _LIB.mv_prepare(*args, rows.ctypes.data, nrow, cols, bits.ctypes.data, above.ctypes.data, ma_valid.ctypes.data,
                        flags.ctypes.data, valid.ctypes.data, prev_close.ctypes.data, ptr(dvol), ptr(vol32),
                        rs.ctypes.data, snap.ctypes.data)
    B = lambda a: Bits.from_packed(a, cols)
    return {
        "up": B(bits[0]), "down": B(bits[1]), "notna": B(bits[2]), "up4": B(bits[3]), "dn4": B(bits[4]),
        "above": {n: B(above[k]) for k, n in enumerate(PREP_MA)},
        "ma_valid": {n: B(ma_valid[k]) for k, n in enumerate(PREP_MA)},
        "flags": {L: tuple(B(flags[k * 4 + j]) for j in range(4)) for k, L in enumerate(PREP_PERIODS)},
        "valid": {L: valid[k].astype(bool) for k, L in enumerate(PREP_PERIODS)},
        "prev_close": prev_close, "dvol": dvol, "vol": vol32, "rs": rs,
        "snap": {k: snap[i] for i, k in enumerate(PREP_SNAP)},
    }


def prev_extreme_bits(a, window: int, kind: str):
    """各行の値と「前の行までの window 本の最高値（kind="max"）/ 最安値（"min"）」（全部そろっている時だけ）の比較。
    戻り値: (≥ / ≤ の Bits, > / < の Bits, 行ごとに比較できた列があるか)。Rust コアが無ければ None"""
    if _LIB is None or not hasattr(_LIB, "mv_prev_extreme_bits"):
        return None
    x = _f64(a)
    rows, cols = x.shape
    nbytes = (cols + 7) // 8
    ge = np.zeros((rows, nbytes), np.uint8)
    gt = np.zeros((rows, nbytes), np.uint8)
    valid = np.zeros(rows, np.bool_)
    if rows and cols:
        it = x.itemsize
        _LIB.mv_prev_extreme_bits(x.ctypes.data, rows, cols, x.strides[0] // it, x.strides[1] // it, window,
                                  1 if kind == "max" else 0, ge.ctypes.data, gt.ctypes.data, valid.ctypes.data)
    return Bits.from_packed(ge, cols), Bits.from_packed(gt, cols), valid


class Bits:
    """真偽値の 2次元配列（行 = 日付、列 = 銘柄）を 1 ビットずつ詰めて持つ（bool の 1/8 のメモリ）。
    b[i] / b[-1] は i 行目を、b[a:b] はその範囲を bool の配列に戻して返す"""
    __slots__ = ("data", "n")

    def __init__(self, a):
        a = np.asarray(a, dtype=np.bool_)
        if a.ndim == 1:
            a = a[None, :]
        self.n = a.shape[1]
        # packbits(axis=1) は C 順の入力が速い（F 順のままだと約3倍遅い）ので、先に C 順にしてから詰める
        self.data = np.ascontiguousarray(np.packbits(np.ascontiguousarray(a), axis=1))

    @classmethod
    def from_packed(cls, data: np.ndarray, n: int) -> "Bits":
        """np.packbits(axis=1) と同じ形に詰めたもの（行ごとに ceil(n/8) バイト）から"""
        b = cls.__new__(cls)
        b.n = n
        b.data = np.ascontiguousarray(data, dtype=np.uint8)
        return b

    @property
    def shape(self):
        return (self.data.shape[0], self.n)

    def __len__(self):
        return self.data.shape[0]

    @property
    def nbytes(self):
        return self.data.nbytes

    def unpack(self) -> np.ndarray:
        return np.unpackbits(self.data, axis=1, count=self.n).view(np.bool_)

    def __getitem__(self, k):
        if isinstance(k, (int, np.integer)):
            return np.unpackbits(self.data[k], count=self.n).view(np.bool_)
        return np.unpackbits(self.data[k], axis=1, count=self.n).view(np.bool_)

    def __array__(self, dtype=None, copy=None):
        a = self.unpack()
        return a.astype(dtype) if dtype is not None else a


def as_bool(a) -> np.ndarray:
    return a.unpack() if isinstance(a, Bits) else np.asarray(a, dtype=np.bool_)


_POP = np.array([bin(i).count("1") for i in range(256)], np.uint8)


def _bits_like(b, rows: int, nbytes: int, n: int) -> np.ndarray:
    if isinstance(b, Bits):
        return b.data
    b = np.asarray(b, dtype=np.bool_)
    if b.ndim == 1:                      # 列ごとの条件（全行共通）
        return np.ascontiguousarray(np.broadcast_to(np.packbits(b), (rows, nbytes)))
    return np.ascontiguousarray(np.packbits(np.ascontiguousarray(np.broadcast_to(b, (rows, n))), axis=1))


def and_count(a, b=None) -> np.ndarray:
    """行ごとの (a & b) の個数。a・b は bool の配列か Bits"""
    if isinstance(a, Bits):
        rows, nbytes = a.data.shape
        bd = None if b is None else _bits_like(b, rows, nbytes, a.n)
        if _LIB is not None and hasattr(_LIB, "mv_and_count_bits"):
            out = np.empty(rows, np.int64)
            if rows:
                _LIB.mv_and_count_bits(a.data.ctypes.data, None if bd is None else bd.ctypes.data,
                                       rows, nbytes, out.ctypes.data)
            return out
        x = a.data if bd is None else (a.data & bd)
        return _POP[x].sum(axis=1, dtype=np.int64)
    if isinstance(b, Bits):
        b = b.unpack()
    if _LIB is None:
        return (a & b).sum(axis=1) if b is not None else a.sum(axis=1)
    a = np.ascontiguousarray(a, dtype=np.bool_)
    rows, cols = a.shape
    out = np.empty(rows, np.int64)
    if b is not None:
        b = np.ascontiguousarray(np.broadcast_to(b, a.shape), dtype=np.bool_)
        _LIB.mv_and_count(a.ctypes.data, b.ctypes.data, rows, cols, out.ctypes.data)
    else:
        _LIB.mv_and_count(a.ctypes.data, None, rows, cols, out.ctypes.data)
    return out
