"""NAAIM Exposure Index（週次）。公開分の履歴を同梱し、以降は手入力で追加する。

保存先: ~/.config/kabuview/naaim.csv（date,value）。初回起動時に同梱の naaim_seed.csv から作成。
"""
from __future__ import annotations

import io
import re
import shutil
from pathlib import Path

import pandas as pd

SEED = Path(__file__).with_name("data") / "naaim_seed.csv"


def path(config_dir: Path) -> Path:
    return config_dir / "naaim.csv"


_cache: dict = {}      # ファイル → ((更新時刻, サイズ), 系列)。チャートを開くたびに CSV を読み直さない


def load(config_dir: Path) -> pd.Series:
    p = path(config_dir)
    if not p.exists():
        p.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(SEED, p)
    st = p.stat()
    sig = (st.st_mtime_ns, st.st_size)
    hit = _cache.get(str(p))
    if hit is not None and hit[0] == sig:
        return hit[1].copy()
    df = pd.read_csv(p)
    s = pd.Series(pd.to_numeric(df["value"], errors="coerce").values,
                  index=pd.to_datetime(df["date"], errors="coerce"), name="NAAIM")
    s = s[s.index.notna()].dropna().sort_index()
    s = s[~s.index.duplicated(keep="last")]
    _cache[str(p)] = (sig, s)
    return s.copy()


def save(s: pd.Series, config_dir: Path):
    p = path(config_dir)
    from .safeio import atomic_write
    s = s.sort_index()
    atomic_write(p, pd.DataFrame({"date": s.index.strftime("%Y-%m-%d"), "value": s.values}).to_csv(index=False))


def upsert(s: pd.Series, date, value: float) -> pd.Series:
    s = s.copy()
    s.loc[pd.Timestamp(date).normalize()] = float(value)
    return s.sort_index()


def parse_text(text: str) -> pd.Series:
    """「July 29, 2026  79.70」（公式サイトの表）や「2026-07-29,79.70」形式を読み取る"""
    rows = {}
    for line in text.splitlines():
        line = line.strip()
        m = re.match(r"^([A-Z][a-z]+ \d{1,2}, \d{4})\s+(-?\d+(?:\.\d+)?)$", line)
        if m:
            rows[pd.to_datetime(m.group(1), format="%B %d, %Y")] = float(m.group(2))
            continue
        m = re.match(r"^(\d{4}-\d{1,2}-\d{1,2}|\d{1,2}/\d{1,2}/\d{4})[,\t ;]+(-?\d+(?:\.\d+)?)$", line)
        if m:
            rows[pd.to_datetime(m.group(1))] = float(m.group(2))
    return pd.Series(rows, dtype=float).sort_index()


def next_wednesday(after: pd.Timestamp) -> pd.Timestamp:
    d = pd.Timestamp(after).normalize() + pd.Timedelta(days=1)
    while d.weekday() != 2:
        d += pd.Timedelta(days=1)
    return d


EXPORT_TICKERS = [("SP500", "^GSPC"), ("NASDAQ", "^IXIC"), ("DOW", "^DJI"), ("QQQ", "QQQ")]


def download_closes(start: pd.Timestamp, demo: bool = False) -> pd.DataFrame:
    """日足終値（配当・分割の調整なし = 公式の指数値・実際の株価）"""
    if demo:
        from . import data as D
        out = {}
        for name, t in EXPORT_TICKERS:
            df = D.synthetic_prices(t, "1D")
            out[name] = df["Close"].set_axis(df.index.tz_localize(None).normalize() if df.index.tz else df.index.normalize())
        return pd.DataFrame(out)
    import yfinance as yf
    tick = [t for _, t in EXPORT_TICKERS]
    d = yf.download(tick, start=(start - pd.Timedelta(days=10)).strftime("%Y-%m-%d"), interval="1d",
                    auto_adjust=False, progress=False, threads=True)
    c = d["Close"] if isinstance(d.columns, pd.MultiIndex) else d[["Close"]]
    c = c.rename(columns={t: n for n, t in EXPORT_TICKERS})[[n for n, _ in EXPORT_TICKERS]]
    c.index = pd.DatetimeIndex(c.index).tz_localize(None).normalize()
    return c


def export_csv(s: pd.Series, out_path, demo: bool = False, sep: str = ",") -> int:
    """NAAIM 全期間 + 各週（水曜、休場ならその前の営業日）の終値を書き出す。行数を返す"""
    s = s.sort_index()
    closes = download_closes(s.index[0], demo).sort_index()
    df = pd.DataFrame({"date": pd.DatetimeIndex(s.index).as_unit("ns"), "NAAIM": s.values})
    for name, _ in EXPORT_TICKERS:
        col = closes[name].dropna()
        right = pd.DataFrame({"date": pd.DatetimeIndex(col.index).as_unit("ns"), name: col.values})
        df = pd.merge_asof(df.sort_values("date"), right, on="date", direction="backward")
    df["date"] = df["date"].dt.strftime("%Y-%m-%d")
    df.to_csv(out_path, index=False, sep=sep, float_format="%.2f")
    return len(df)
