"""ウォッチリストの一覧表（Table 表示）の列を計算する。

RV      相対出来高 = 当日の出来高 ÷ その前の n 日平均。米国株の取引時間中は、その時刻までに普段こなす
        出来高の割合（SPY の5分足から作る）で割って1日分に換算する
RS Days 直近 n 日のうち、騰落率が指数（米国 = SPY、東証 = 日経平均）を上回った日数
DCR/WCR 日足・週足（月曜から）の値幅の中での終値の位置（0% = 安値、100% = 高値）
"""
from __future__ import annotations

import json
import re
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pandas as pd

from . import data as D
from . import mcal
from .safeio import atomic_write, read_json

INFO_CACHE = Path.home() / ".cache" / "kabuview" / "watch_info.json"
INFO_AGE = 7 * 86400
OHLCV = ["Open", "High", "Low", "Close", "Volume"]


def is_us(sym: str) -> bool:
    """米国株・ETF・指数（BRK-B は可、7203.T / BTC-USD / JPY=X は不可）"""
    return re.fullmatch(r"\^?[A-Z]+(-[A-Z]{1,2})?", sym) is not None


def bench_for(sym: str) -> str:
    return "^N225" if sym.endswith(".T") else "SPY"


# ------------------------------------------------------------ 価格
def download(symbols: list[str]) -> dict[str, pd.DataFrame]:
    """直近3か月の日足（調整済み）。最新日の価格が NaN の米国銘柄は1時間足から補う"""
    import yfinance as yf
    want = list(dict.fromkeys([*symbols, *(bench_for(s) for s in symbols)]))
    out = {}
    # 市場ごとに分ける（休場日の違う銘柄を混ぜると、最新日が NaN の行ができて補完の対象になってしまう）
    for us in (True, False):
        syms = [s for s in want if is_us(s) == us]
        if not syms:
            continue
        d = yf.download(syms, period="3mo", interval="1d", auto_adjust=True, actions=False,
                        progress=False, threads=True, group_by="column")
        if d is None or d.empty:
            continue
        if us:
            d = D.repair_download_tail(d, syms)
        for s in syms:
            try:
                df = D._clean(pd.DataFrame({c: d[(c, s)] for c in OHLCV}))
            except KeyError:
                continue
            if len(df):
                out[s] = df
    return out


# ------------------------------------------------------------ 取引時間中の出来高の換算
def volume_curve(bars5m: pd.DataFrame, days: int = 20) -> np.ndarray | None:
    """5分足 → 寄り付きからの累積出来高の割合（長さ 79: 0分, 5分, … 390分）。通常取引の日だけの平均"""
    rows = []
    for _, g in bars5m.groupby(bars5m.index.normalize()):
        v = g["Volume"].to_numpy(float)
        if len(v) == 78 and v.sum() > 0:         # 途中の日・短縮取引の日は除く
            rows.append(np.r_[0.0, np.cumsum(v) / v.sum()])
    return np.mean(rows[-days:], axis=0) if rows else None


def session_fraction(curve: np.ndarray | None, now: pd.Timestamp | None = None):
    """(対象の取引日, 1日の出来高のうち今までに出ているはずの割合)。取引時間外は 1.0"""
    now = (now or pd.Timestamp.now(tz="UTC")).tz_convert(mcal.NY)
    day, done = mcal.current_session(now)
    if done:
        return day, 1.0
    op, cl = mcal.session_open(day), mcal.session_close(day)
    x = min(max((now - op) / (cl - op), 0.0), 1.0)
    f = float(np.interp(x * 78, np.arange(79), curve)) if curve is not None else x
    return day, max(f, 0.01)


# ------------------------------------------------------------ 1銘柄の行
def _num(x):
    return float(x) if x is not None and np.isfinite(x) else None


def rs_days(close: pd.Series, bench: pd.Series | None, n: int) -> int | None:
    if bench is None:
        return None
    j = pd.concat([close, bench], axis=1, join="inner").dropna()
    if len(j) < n + 1:                           # 上場から日が浅い銘柄
        return None
    r = j.pct_change().tail(n)
    return int((r.iloc[:, 0] > r.iloc[:, 1]).sum())


def closing_range(hi: float, lo: float, close: float) -> float | None:
    return _num((close - lo) / (hi - lo) * 100) if hi > lo else None


def row(df: pd.DataFrame, bench: pd.DataFrame | None, session=None) -> dict:
    """session = (取引日, 出来高の割合)。最新の足がその日のものなら RV を1日分に換算する"""
    c, last = df["Close"], df.iloc[-1]
    v = df["Volume"].astype(float)
    frac = session[1] if session is not None and df.index[-1].date() == session[0] else 1.0

    def rv(n):
        prev = v.iloc[:-1].tail(n)
        avg = prev.mean() if len(prev) == n else 0.0
        return _num(v.iloc[-1] / frac / avg) if avg > 0 else None

    week = df[df.index.normalize() >= df.index[-1].normalize() - pd.Timedelta(days=df.index[-1].weekday())]
    b = bench["Close"] if bench is not None else None
    return {"last": _num(last["Close"]),
            "chg": _num((c.iloc[-1] / c.iloc[-2] - 1) * 100) if len(c) > 1 else None,
            "rv20": rv(20), "rv10": rv(10), "rsd20": rs_days(c, b, 20), "rsd5": rs_days(c, b, 5),
            "dcr": closing_range(last["High"], last["Low"], last["Close"]),
            "wcr": closing_range(week["High"].max(), week["Low"].min(), last["Close"]),
            "vol": _num(v.iloc[-1]) if v.iloc[-1] > 0 else None}


# ------------------------------------------------------------ 時価総額・業種
def _fetch_info(sym: str) -> dict:
    import yfinance as yf
    i = yf.Ticker(sym).info or {}
    if not i.get("quoteType"):                   # 中身の無い応答を「時価総額なし」として保存しない
        raise ValueError(f"{sym}: no info")
    return {"mcap": i.get("marketCap") or i.get("totalAssets"),      # ETF は純資産
            "cur": i.get("currency") or "USD",
            "industry": i.get("industry") or ("ETF" if i.get("quoteType") == "ETF" else ""), "at": time.time()}


def infos(symbols: list[str], sectors: pd.DataFrame) -> tuple[dict, list[str]]:
    """銘柄 → {mcap, cur, industry}（mcap が None = 時価総額が無いと分かっている。未取得の銘柄は入れない）と、Yahoo から取る必要のある銘柄（NASDAQ の一覧に無い ETF・外国株）"""
    cache = read_json(INFO_CACHE, {})
    out, missing = {}, []
    for s in symbols:
        if s in sectors.index:
            r = sectors.loc[s]
            m = pd.to_numeric(r.get("mcap"), errors="coerce")
            out[s] = {"mcap": float(m) if m > 0 else None, "cur": "USD", "industry": str(r["industry"])}
            continue
        if s.startswith("^") or "=" in s:        # 指数・為替・先物
            out[s] = {"mcap": None, "cur": None, "industry": ""}
            continue
        hit = cache.get(s)
        if hit:
            out[s] = hit
        if not hit or time.time() - hit.get("at", 0) > INFO_AGE:
            missing.append(s)
    return out, missing


def fetch_infos(symbols: list[str]) -> int:
    """Yahoo から取って保存する。取れた銘柄数を返す"""
    def one(s):
        try:
            return s, _fetch_info(s)
        except Exception:
            return s, None
    with ThreadPoolExecutor(4) as ex:
        got = {s: d for s, d in ex.map(one, symbols) if d}
    if got:
        atomic_write(INFO_CACHE, json.dumps({**read_json(INFO_CACHE, {}), **got}))
    return len(got)


def demo_infos(symbols: list[str]) -> dict:
    from .groups import demo_sectors
    sec = demo_sectors(symbols)
    return {s: {"mcap": 10 ** (9 + zlib.crc32(s.encode()) % 3500 / 1000), "cur": "USD",
                "industry": sec.loc[s, "industry"]} for s in symbols}
