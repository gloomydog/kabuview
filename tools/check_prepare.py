"""Breadth の前計算: Rust コア版（_prepare_rust）と numpy 版（_prepare_py）が完全に同じ結果になるかを確かめる。
    PYTHONPATH=. .venv/bin/python tools/check_prepare.py NASDAQ NYSE AMEX    （~/.cache/kabuview/raw_<取引所>.pkl を使う）
"""
import pickle, os, sys, numpy as np, pandas as pd
from kabuview import breadth as BR, fast as FAST
def eq(a, b, path):
    if isinstance(a, dict):
        assert set(a) == set(b), (path, set(a) ^ set(b))
        for k in a: eq(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, (tuple, list)) and not isinstance(a, str):
        assert len(a) == len(b), path
        for i, (x, y) in enumerate(zip(a, b)): eq(x, y, f"{path}[{i}]")
    elif isinstance(a, FAST.Bits):
        assert a.n == b.n and a.data.shape == b.data.shape, path
        d = np.flatnonzero((a.data != b.data).any(axis=1))
        assert not len(d), f"{path}: {len(d)} rows differ, first {d[:3]}"
    elif isinstance(a, np.ndarray):
        assert a.shape == b.shape and a.dtype == b.dtype, (path, a.shape, b.shape, a.dtype, b.dtype)
        ok = (a == b) | (np.isnan(a) & np.isnan(b)) if a.dtype.kind == "f" else (a == b)
        assert ok.all(), f"{path}: {(~ok).sum()} differ, e.g. {a[~ok][:3]} vs {b[~ok][:3]}"
        if a.ndim == 2: assert a.flags.f_contiguous == b.flags.f_contiguous, (path, "order")
    elif isinstance(a, pd.DataFrame):
        pd.testing.assert_frame_equal(a, b, check_exact=True)
    elif isinstance(a, pd.Index):
        assert a.equals(b), path
    else:
        assert a == b or (a != a and b != b), (path, a, b)
for ex in sys.argv[1:]:
    with open(os.path.expanduser(f"~/.cache/kabuview/raw_{ex}.pkl"), "rb") as fh:
        raw = pickle.load(fh)
    old, new = BR._prepare_py(raw), BR._prepare_rust(raw)
    eq(old, new, ex)
    for f in (None, {"min_price": 5, "min_dollar_vol": 1e6, "excl_spac": False, "ties": False, "ad_filter": False}):
        pd.testing.assert_frame_equal(BR.counts_from(old, f), BR.counts_from(new, f), check_exact=True)
    a, b = BR.rank_universe(BR.rs_universe([old])), BR.rank_universe(BR.rs_universe([new]))
    assert np.array_equal(a.sorted, b.sorted, equal_nan=True)
    pd.testing.assert_frame_equal(BR.screen([old]), BR.screen([new]), check_exact=True)
    print(ex, "identical:", raw["Close"].shape)
