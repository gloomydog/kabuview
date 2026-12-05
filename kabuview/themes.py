"""テーマ別パフォーマンス（DeepVue 風の Themes）

テーマ = 代表 ETF。テーマのリターンは ETF の終値から（時価総額加重に近い、実際に買える値動き）。
構成銘柄は ETF の上位保有銘柄（yfinance の top_holdings、7日キャッシュ）か、themes.json の "members"。
RS・>50MA%・RRG は、構成銘柄のうち Breadth の母集団に入っている銘柄の中央値。

テーマの一覧は ~/.config/kabuview/themes.json で編集できる（無ければ初回に既定の一覧を書き出す）:
  [{"name": "Cybersecurity", "etf": "CIBR"}, {"name": "My Theme", "etf": "XYZ", "members": ["AAA", "BBB"]}, ...]
"""
from __future__ import annotations

import json
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pandas as pd

from . import safeio as SIO
from .groups import PERIODS, _f, group_stats, member_row, rrg_points

CONFIG_FILE = Path.home() / ".config" / "kabuview" / "themes.json"
HOLDINGS_CACHE = Path.home() / ".cache" / "kabuview" / "etf_holdings.json"
HOLDINGS_DAYS = 7

DEFAULT_THEMES = [
    # テック・成長
    ("Cybersecurity", "CIBR"), ("Quantum", "QTUM"), ("Semiconductors", "SMH"), ("Software", "IGV"),
    ("Cloud Computing", "SKYY"), ("Internet", "FDN"), ("AI & Big Data", "AIQ"), ("Robotics", "BOTZ"),
    ("Data Centers", "DTCR"), ("Fintech", "FINX"), ("Disruptive Innovation", "ARKK"), ("China Internet", "KWEB"),
    ("Space", "UFO"), ("Aerospace & Defense", "ITA"), ("Defense Tech", "SHLD"),
    # 資源・エネルギー
    ("Gold Miners", "GDX"), ("Junior Gold Miners", "GDXJ"), ("Silver Miners", "SIL"), ("Copper Miners", "COPX"),
    ("Rare Earths", "REMX"), ("Steel", "SLX"), ("Uranium", "URA"), ("Nuclear", "NLR"), ("Lithium & Battery", "LIT"),
    ("Solar", "TAN"), ("Clean Energy", "ICLN"), ("Oil & Gas E&P", "XOP"), ("Oil Services", "OIH"),
    # 暗号資産
    ("Bitcoin Miners", "WGMI"), ("Blockchain", "BLOK"),
    # ヘルスケア
    ("Biotechnology", "XBI"), ("Genomics", "ARKG"), ("Medical Devices", "IHI"), ("Pharmaceuticals", "XPH"),
    # 金融・景気敏感
    ("Regional Banks", "KRE"), ("Banks", "KBE"), ("Insurance", "KIE"), ("Home Construction", "ITB"),
    ("Retail", "XRT"), ("Airlines", "JETS"), ("Transports", "IYT"), ("Telecom", "IYZ"),
    # S&P 500 セクター
    ("Technology", "XLK"), ("Communication Services", "XLC"), ("Consumer Discretionary", "XLY"),
    ("Consumer Staples", "XLP"), ("Financials", "XLF"), ("Health Care", "XLV"), ("Industrials", "XLI"),
    ("Materials", "XLB"), ("Energy", "XLE"), ("Utilities", "XLU"), ("Real Estate", "XLRE"),
]


def load_themes() -> list[dict]:
    try:
        data = json.loads(CONFIG_FILE.read_text())
        out = [{"name": str(t["name"]), "etf": str(t.get("etf", "")).upper(),
                "members": [str(m).upper() for m in t.get("members", [])]}
               for t in data if isinstance(t, dict) and t.get("name")]
        if out:
            return out
    except FileNotFoundError:
        try:
            SIO.atomic_write(CONFIG_FILE, json.dumps([{"name": n, "etf": e} for n, e in DEFAULT_THEMES], indent=1))
        except Exception:
            pass
    except Exception:
        pass
    return [{"name": n, "etf": e, "members": []} for n, e in DEFAULT_THEMES]


def _yahoo_sym(s: str) -> str:
    """BRK.B / BRK/B → BRK-B（母集団と同じ形）。2330.TW のような取引所サフィックスはそのまま"""
    s = s.strip().upper().replace("/", "-")
    head, _, tail = s.rpartition(".")
    return f"{head}-{tail}" if head and len(tail) == 1 else s


def _fetch_holdings(etf: str) -> list[list]:
    import yfinance as yf
    h = yf.Ticker(etf).funds_data.top_holdings
    return [[_yahoo_sym(str(sym)), str(r.get("Name", ""))[:40], float(r.get("Holding Percent", 0) or 0)]
            for sym, r in h.iterrows() if str(sym).strip()]


def holdings(etfs: list[str], force: bool = False) -> dict[str, list]:
    """ETF → [[銘柄, 名前, 比率], ...]。7日キャッシュ。取得に失敗したら古いキャッシュ"""
    cache = SIO.read_json(HOLDINGS_CACHE, {})
    now = time.time()
    todo = [e for e in etfs if force or now - cache.get(e, {}).get("t", 0) > HOLDINGS_DAYS * 86400]
    if todo:
        def job(e):
            try:
                return e, _fetch_holdings(e)
            except Exception:
                return e, None
        with ThreadPoolExecutor(8) as ex:
            got = list(ex.map(job, todo))
        changed = False
        for e, h in got:
            if h:
                cache[e] = {"t": now, "h": h}
                changed = True
        if changed:
            try:
                HOLDINGS_CACHE.parent.mkdir(parents=True, exist_ok=True)
                SIO.atomic_write(HOLDINGS_CACHE, json.dumps(cache))
            except Exception:
                pass
    return {e: cache.get(e, {}).get("h", []) for e in etfs}


def series_returns(close: pd.Series) -> list:
    """日足終値 → PERIODS 順のリターン（%）"""
    c = close.dropna()
    c = c[c > 0]
    if len(c) < 2:
        return [None] * len(PERIODS)
    last = float(c.iloc[-1])
    out = []
    for lab, n in PERIODS:
        if n is None:
            prev = c[c.index.year < c.index[-1].year]
            base = float(prev.iloc[-1]) if len(prev) else None
        else:
            base = float(c.iloc[-1 - n]) if len(c) > n else None
        out.append(None if not base else round((last / base - 1) * 100, 4))
    return out


def price_returns(syms: list[str], prices) -> dict[str, tuple[list, float | None, float | None]]:
    """銘柄 → (リターン, 終値, 前日比)。prices(sym) は日足 DataFrame を返す関数。並列に取得"""
    def job(s):
        try:
            df = prices(s)
            c = df["Close"]
            r = series_returns(c)
            return s, (r, _f(c.dropna().iloc[-1]), r[0])
        except Exception:
            return s, None
    with ThreadPoolExecutor(8) as ex:
        return {s: v for s, v in ex.map(job, syms) if v is not None}


def demo_holdings(themes: list[dict], universe) -> dict[str, list]:
    u = sorted(universe)
    out = {}
    for t in themes:
        k = zlib.crc32(t["etf"].encode())
        out[t["etf"]] = [[u[(k + 37 * i) % len(u)], "", 0.1] for i in range(10)] if u else []
    return out


def theme_tables(st: pd.DataFrame, themes: list[dict], hold: dict[str, list], etf_ret: dict) -> dict:
    """Groups と同じ形（rows / rrg / members）で Themes を作る。perf は ETF のリターン"""
    mem_of = {}
    for t in themes:
        ms = t["members"] or [h[0] for h in hold.get(t["etf"], [])]
        mem_of[t["name"]] = list(dict.fromkeys(ms))
    pairs = [(s, name) for name, ms in mem_of.items() for s in ms]
    mp = pd.DataFrame(pairs, columns=["symbol", "theme"]).set_index("symbol") if pairs else \
        pd.DataFrame(columns=["theme"], index=pd.Index([], name="symbol"))
    df = st.join(mp, how="inner")
    stats = group_stats(df, "theme") if len(df) else pd.DataFrame()
    rows = []
    for t in themes:
        name = t["name"]
        r = stats.loc[name] if name in stats.index else None
        f = (lambda k: _f(r.get(k))) if r is not None else (lambda k: None)
        er = etf_ret.get(t["etf"])
        perf = er[0] if er else [f(f"ret_{lab}") for lab, _ in PERIODS]   # ETF が取れなければ構成銘柄の中央値
        rows.append({"name": name, "sector": t["etf"], "etf": t["etf"], "n": len(mem_of[name]), "n_univ": int(f("n") or 0),
                     "rs": f("rs"), "d1w": f("d1w"), "d4w": f("d4w"), "above50": f("above50"),
                     "chg": perf[0] if er else f("chg"), "rank_4w": None, "top": mem_of[name][:3], "perf": perf})
    rows.sort(key=lambda r: -(r["rs"] if r["rs"] is not None else -1))
    for i, r in enumerate(rows):
        r["rank"] = i + 1
    rs4 = pd.Series({r["name"]: (r["rs"] - r["d4w"]) if r["rs"] is not None and r["d4w"] is not None else np.nan for r in rows})
    for r, v in zip(rows, rs4.rank(ascending=False, method="min").reindex([r["name"] for r in rows])):
        r["rank_4w"] = _f(v)
    members = {}
    hname = {h[0]: h[1] for hs in hold.values() for h in hs}
    for t in themes:
        lst = []
        for s in mem_of[t["name"]]:
            if s in st.index:
                lst.append(member_row(s, st.loc[s]))
            else:            # 母集団に無い銘柄（他の取引所・外国株など）は、開いたときに価格を取りに行く
                lst.append([s, hname.get(s, ""), None, None, None, [None] * len(PERIODS)])
        members[f"theme:{t['name']}"] = lst
    return {"theme": rows, "rrg_theme": rrg_points(df, "theme", [r["name"] for r in rows]) if len(df) else {},
            "members": members}
