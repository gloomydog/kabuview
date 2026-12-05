"""銘柄入力欄の候補: 米国の上場銘柄（ETF を含む）の [ティッカー, 銘柄名] を人気順に並べたもの。

一覧は nasdaqtrader.com（NASDAQ・NYSE・NYSE American 等）から取得し ~/.cache/kabuview/symbols.json に
7日間保存する。並び順は SEC の company_tickers.json（時価総額の大きい順）を保存済みなら使い、
主な ETF をその上位に混ぜる。取れないときは Breadth のキャッシュの銘柄名で代用する。
"""
from __future__ import annotations

import io
import json
import pickle
import time
from pathlib import Path

import pandas as pd

CACHE_DIR = Path.home() / ".cache" / "kabuview"
CACHE = CACHE_DIR / "symbols.json"
MAX_AGE = 7 * 86400

# 時価総額の一覧（SEC）に載らない ETF・指数。この順で上位に置く
POPULAR = ["SPY", "QQQ", "IWM", "DIA", "^IXIC", "^GSPC", "^DJI", "^VIX", "VOO", "VTI", "TQQQ", "SQQQ", "SOXL", "SMH",
           "XLK", "XLF", "XLE", "XLV", "XLI", "XLY", "XLP", "XLU", "XLB", "XLRE", "XLC", "ARKK", "GLD", "SLV", "TLT",
           "HYG", "EEM", "EFA", "IBIT", "KWEB", "XBI", "IBB", "KRE", "XHB", "ITB", "IGV", "MDY", "IJR", "RSP", "QQQE"]
INDEX_NAMES = {"^IXIC": "NASDAQ Composite", "^GSPC": "S&P 500", "^DJI": "Dow Jones Industrial Average",
               "^VIX": "CBOE Volatility Index"}


def _clean_name(name: str) -> str:
    name = str(name)
    for sep in (" - ", " Common Stock", " Class A Common", " Ordinary Shares"):
        i = name.find(sep)
        if i > 0:
            name = name[:i]
    return name.strip()


def _download() -> dict[str, str]:
    import requests
    from .data import UA
    out: dict[str, str] = {}
    for fname, col in (("nasdaqlisted.txt", "Symbol"), ("otherlisted.txt", "ACT Symbol")):
        r = requests.get(f"https://www.nasdaqtrader.com/dynamic/SymDir/{fname}", headers=UA, timeout=30)
        r.raise_for_status()
        df = pd.read_csv(io.StringIO(r.text), sep="|", dtype=str)
        df = df[~df.iloc[:, 0].str.startswith("File Creation", na=False)]
        df = df[(df["Test Issue"] == "N") & df[col].notna()]
        df = df[~df[col].astype(str).str.contains(r"[\$\^=]")]
        for sym, name in zip(df[col], df["Security Name"]):
            out.setdefault(str(sym).replace(".", "-"), _clean_name(name))
    return out


def _from_breadth_cache() -> dict[str, str]:
    out: dict[str, str] = {}
    for f in CACHE_DIR.glob("raw_*.pkl"):
        try:
            with open(f, "rb") as fh:
                names = pickle.load(fh).get("names") or {}
            out.update({k: _clean_name(v) for k, v in names.items()})
        except Exception:
            pass
    return out


def _rank() -> dict[str, int]:
    try:
        m = json.loads((CACHE_DIR / "sec_tickers.json").read_text())
        return {k: i for i, k in enumerate(m)}       # 時価総額の大きい順（SEC の並び）
    except Exception:
        return {}


def load(demo: bool = False) -> list[list[str]]:
    names: dict[str, str] | None = None
    try:
        if time.time() - CACHE.stat().st_mtime < MAX_AGE or demo:
            names = json.loads(CACHE.read_text())
    except Exception:
        names = None
    if names is None and not demo:
        try:
            names = _download()
            CACHE_DIR.mkdir(parents=True, exist_ok=True)
            CACHE.write_text(json.dumps(names))
        except Exception:
            try:
                names = json.loads(CACHE.read_text())      # 古くても保存済みのもの
            except Exception:
                names = None
    if not names:
        names = _from_breadth_cache()
    names = dict(names or {})
    for k, v in INDEX_NAMES.items():
        names.setdefault(k, v)
    for k in POPULAR:
        names.setdefault(k, "")
    rank = _rank()
    pop = {k: i for i, k in enumerate(POPULAR)}
    big = len(rank) + len(pop) + 1

    def key(s: str):
        if s in pop:                       # 主な ETF は時価総額上位 30 社の後ろあたりに混ぜる
            return (min(pop[s], 30) + 0.5, s)
        r = rank.get(s, rank.get(s.replace("-", ".")))
        return (r if r is not None else big, len(s), s)

    return [[s, names[s]] for s in sorted(names, key=key)]
