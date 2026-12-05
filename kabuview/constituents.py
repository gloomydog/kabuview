"""指数の構成銘柄（S&P 500 / Nasdaq-100 / Dow 30 / NASDAQ・NYSE 上場全銘柄）

取得元: Wikipedia の構成銘柄表（S&P 500 は GitHub datasets の CSV にフォールバック）、
上場全銘柄は nasdaqtrader.com。~/.cache/kabuview/members_<指数>.csv に 7 日キャッシュ。
"""
from __future__ import annotations

import io
import re
import time
from pathlib import Path

import pandas as pd
import requests

CACHE_DIR = Path.home() / ".cache" / "kabuview"
UA = {"User-Agent": "Mozilla/5.0 (X11; Linux x86_64) KabuView/1.0"}
MAX_AGE = 7 * 86400

WIKI = {"S&P 500": "https://en.wikipedia.org/wiki/List_of_S%26P_500_companies",
        "Nasdaq-100": "https://en.wikipedia.org/wiki/Nasdaq-100",
        "Dow 30": "https://en.wikipedia.org/wiki/Dow_Jones_Industrial_Average"}
INDEXES = ["S&P 500", "Nasdaq-100", "Dow 30", "NASDAQ (all listed)", "NYSE (all listed)"]
ALIASES = {
    "^GSPC": "S&P 500", "^SPX": "S&P 500", "SPX": "S&P 500", "SPY": "S&P 500", "VOO": "S&P 500",
    "IVV": "S&P 500", "SPLG": "S&P 500", "RSP": "S&P 500",
    "^NDX": "Nasdaq-100", "NDX": "Nasdaq-100", "QQQ": "Nasdaq-100", "QQQM": "Nasdaq-100", "QQEW": "Nasdaq-100",
    "^DJI": "Dow 30", "DJI": "Dow 30", "DIA": "Dow 30",
    "^IXIC": "NASDAQ (all listed)", "IXIC": "NASDAQ (all listed)", "ONEQ": "NASDAQ (all listed)",
    "^NYA": "NYSE (all listed)",
}


def index_for(symbol: str) -> str | None:
    return ALIASES.get((symbol or "").upper())


def _yahoo(sym: str) -> str:
    return str(sym).strip().upper().replace(".", "-")


def _pick(cols, *keys):
    for k in keys:
        for c in cols:
            if k.lower() in str(c).lower():
                return c
    return None


def parse_wiki(html: str) -> pd.DataFrame:
    """Wikipedia の構成銘柄表 → Symbol, Name, Sector"""
    try:
        tables = pd.read_html(io.StringIO(html), attrs={"id": "constituents"})
    except ValueError:
        tables = pd.read_html(io.StringIO(html), match="Symbol|Ticker")
    for t in tables:
        if isinstance(t.columns, pd.MultiIndex):
            t.columns = [" ".join(map(str, c)) for c in t.columns]
        sc = _pick(t.columns, "Symbol", "Ticker")
        if sc is None:
            continue
        nc = _pick([c for c in t.columns if c != sc], "Security", "Company", "Name")
        sec = _pick(t.columns, "GICS Sector", "Sector", "ICB Industry", "Industry")
        df = pd.DataFrame({"Symbol": t[sc].map(_yahoo),
                           "Name": t[nc].astype(str) if nc is not None else "",
                           "Sector": t[sec].astype(str) if sec is not None else ""})
        df = df[df["Symbol"].str.fullmatch(r"[A-Z][A-Z0-9\-]{0,6}")]
        if len(df) >= 20:
            return df.drop_duplicates("Symbol").reset_index(drop=True)
    raise ValueError("constituents table not found")


def _fetch(name: str) -> pd.DataFrame:
    if name.endswith("(all listed)"):
        from . import breadth as BR
        u = BR.load_universe(name.split()[0])
        return pd.DataFrame({"Symbol": list(u), "Name": list(u.values()), "Sector": ""})
    errs = []
    try:
        r = requests.get(WIKI[name], headers=UA, timeout=30)
        r.raise_for_status()
        return parse_wiki(r.text)
    except Exception as e:
        errs.append(f"Wikipedia: {e}")
    if name == "S&P 500":
        try:
            r = requests.get("https://raw.githubusercontent.com/datasets/s-and-p-500-companies/main/data/"
                             "constituents.csv", headers=UA, timeout=30)
            r.raise_for_status()
            t = pd.read_csv(io.StringIO(r.text))
            return pd.DataFrame({"Symbol": t["Symbol"].map(_yahoo), "Name": t.get("Security", ""),
                                 "Sector": t.get("GICS Sector", "")})
        except Exception as e:
            errs.append(f"GitHub: {e}")
    raise RuntimeError(f"{name}: " + "; ".join(errs))


def _cache_file(name: str) -> Path:
    return CACHE_DIR / f"members_{re.sub(r'[^A-Za-z0-9]+', '_', name).strip('_')}.csv"


def load(name: str, force: bool = False) -> tuple[pd.DataFrame, str]:
    """(構成銘柄, 説明) を返す。取得失敗時は古いキャッシュを使う"""
    f = _cache_file(name)
    if f.exists() and not force and time.time() - f.stat().st_mtime < MAX_AGE:
        return pd.read_csv(f, dtype=str, keep_default_na=False), "cached"
    try:
        df = _fetch(name)
        CACHE_DIR.mkdir(parents=True, exist_ok=True)
        df.to_csv(f, index=False)
        return df, "updated"
    except Exception as e:
        if f.exists():
            return pd.read_csv(f, dtype=str, keep_default_na=False), f"stale cache ({e})"
        raise


def demo(name: str) -> tuple[pd.DataFrame, str]:
    syms = ["AAPL", "MSFT", "NVDA", "AMZN", "META", "GOOGL", "GOOG", "AVGO", "TSLA", "COST", "NFLX", "AMD"]
    return pd.DataFrame({"Symbol": syms, "Name": [f"{s} Inc." for s in syms], "Sector": "Technology"}), "demo"
