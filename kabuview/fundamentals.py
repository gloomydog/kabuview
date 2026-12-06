"""決算日・業績（EPS / 売上の前年同期比）、PE 用の公表日つき EPS（SEC）と、オプションの Put/Call 比（SPY・QQQ、毎日保存）

決算・業績は yfinance。銘柄ごとに ~/.cache/kabuview/fund/<銘柄>.json に1日キャッシュ。
Put/Call 比は直近4つの満期の出来高・建玉の合計から計算し、1日1行 ~/.cache/kabuview/pcr.csv に追記（履歴は自前で貯まる）。
"""
from __future__ import annotations

import json
import time
import zlib
from pathlib import Path

import numpy as np
import pandas as pd

CACHE = Path.home() / ".cache" / "kabuview" / "fund"
PCR_FILE = Path.home() / ".cache" / "kabuview" / "pcr.csv"


def _f(x):
    try:
        x = float(x)
        return x if np.isfinite(x) else None
    except Exception:
        return None


# ------------------------------------------------------------ SEC EDGAR（XBRL）
SEC_TICKERS = Path.home() / ".cache" / "kabuview" / "sec_tickers.json"
REV_TAGS = ["RevenueFromContractWithCustomerExcludingAssessedTax", "Revenues", "SalesRevenueNet",
            "RevenueFromContractWithCustomerIncludingAssessedTax", "SalesRevenueGoodsNet", "RevenuesNetOfInterestExpense",
            "InterestAndDividendIncomeOperating"]
EPS_TAGS = ["EarningsPerShareDiluted", "EarningsPerShareBasicAndDiluted", "EarningsPerShareBasic"]


def sec_headers() -> dict:
    """SEC は連絡先つきの User-Agent を求める（settings.json の sec_email、または環境変数 KABUVIEW_SEC_EMAIL）"""
    import os
    email = os.environ.get("KABUVIEW_SEC_EMAIL", "")
    if not email:
        try:
            email = json.loads((Path.home() / ".config" / "kabuview" / "settings.json").read_text()).get("sec_email", "")
        except Exception:
            email = ""
    return {"User-Agent": f"KabuView personal research {email or 'kabuview-user@example.com'}",
            "Accept-Encoding": "gzip, deflate"}


def _sec_get(url: str) -> dict:
    import requests
    r = requests.get(url, headers=sec_headers(), timeout=30)
    r.raise_for_status()
    return r.json()


def cik_for(symbol: str) -> int | None:
    m = None
    try:
        if time.time() - SEC_TICKERS.stat().st_mtime < 7 * 86400:
            m = json.loads(SEC_TICKERS.read_text())
    except Exception:
        m = None
    if m is None:
        raw = _sec_get("https://www.sec.gov/files/company_tickers.json")
        m = {str(v["ticker"]).upper(): int(v["cik_str"]) for v in raw.values()}
        SEC_TICKERS.parent.mkdir(parents=True, exist_ok=True)
        SEC_TICKERS.write_text(json.dumps(m))
    s = symbol.upper()
    return m.get(s) or m.get(s.replace("-", ".")) or m.get(s.replace(".", "-"))


def _days(a: str, b: str) -> int:
    return (pd.Timestamp(b) - pd.Timestamp(a)).days


def sec_quarterly(facts: dict, tags: list[str], unit: str, flow: bool = True) -> tuple[list, str | None]:
    """四半期の値 [(期末日, 値), ...]。10-K しか無い第4四半期は 通期 − 第1〜3四半期 で求める。
    同じ期末日の値が複数ある（訂正など）ときは最後に提出されたものを使う"""
    gaap = facts.get("facts", {}).get("us-gaap", {})
    best, best_tag = [], None
    for tag in tags:
        units = gaap.get(tag, {}).get("units", {})
        rows = units.get(unit)
        if not rows:
            continue
        q, fy = {}, {}
        for r in rows:
            if "start" not in r or "end" not in r or r.get("form", "").split("/")[0] not in ("10-Q", "10-K", "20-F", "40-F", "6-K"):
                continue
            d = _days(r["start"], r["end"])
            tgt = q if 80 <= d <= 100 else fy if 350 <= d <= 380 else None
            if tgt is None:
                continue
            k = r["end"]
            if k not in tgt or r.get("filed", "") >= tgt[k][2]:
                tgt[k] = (r["start"], float(r["val"]), r.get("filed", ""))
        if flow:
            for end, (start, val, filed) in fy.items():
                if end in q:
                    continue
                inside = [v for e, (st, v, _) in q.items() if st >= start and e < end]
                if len(inside) == 3:
                    q[end] = (start, val - sum(inside), filed)
        series = sorted((e, v[1]) for e, v in q.items())
        if len(series) > len(best):
            best, best_tag = series, tag
        if len(best) >= 8:
            break
    return best, best_tag


def _split_factor(filed: str, splits: list) -> float:
    """提出日より後の株式分割の倍率（SEC の EPS は提出時点の株数ベースなので、今の株数ベースに直すのに使う）"""
    f = 1.0
    for d, r in splits:
        if d > filed and r and r > 0:
            f *= r
    return f


def sec_eps_pit(facts: dict, splits: list, er_dates: list | None = None) -> list:
    """四半期 EPS（GAAP 希薄化後）を公表日つきで [(期末日, EPS, 公表日), ...]。
    - EPS は今の株数ベース（各値をその提出日より後の分割で割る）。値は最後に提出されたもの（訂正・再掲を反映）
    - 公表日 = その期が最初に提出された日（10-Q / 10-K）。8-K（Item 2.02）の決算発表日が
      期末日〜最初の提出日の間にあれば、そちらを使う（決算発表は 10-Q より数週間早い）
    - 10-K しか無い第4四半期は 通期 − 第1〜3四半期。タグが途中で変わる会社もあるので EPS_TAGS を順に合わせる"""
    gaap = facts.get("facts", {}).get("us-gaap", {})
    merged: dict = {}
    for tag in EPS_TAGS:
        rows = gaap.get(tag, {}).get("units", {}).get("USD/shares")
        if not rows:
            continue
        q, fy = {}, {}                            # 期末日 → [開始日, 値, 最後の提出日, 最初の提出日]
        for r in rows:
            if "start" not in r or "end" not in r or r.get("form", "").split("/")[0] not in ("10-Q", "10-K"):
                continue
            d = _days(r["start"], r["end"])
            tgt = q if 80 <= d <= 100 else fy if 350 <= d <= 380 else None
            if tgt is None:
                continue
            filed = r.get("filed", "")
            v = float(r["val"]) / _split_factor(filed, splits)
            cur = tgt.get(r["end"])
            if cur is None:
                tgt[r["end"]] = [r["start"], v, filed, filed]
                continue
            if filed >= cur[2]:
                cur[0], cur[1], cur[2] = r["start"], v, filed
            cur[3] = min(cur[3], filed)
        for end, (start, val, last, first) in fy.items():
            if end in q:
                continue
            inside = [v for e, (st, v, _, _) in q.items() if st >= start and e < end]
            if len(inside) == 3:
                q[end] = [start, val - sum(inside), last, first]
        for end, v in q.items():
            merged.setdefault(end, v)
    er = sorted(er_dates or [])
    out = []
    for end in sorted(merged):
        first = merged[end][3]
        ann = [d for d in er if end < d <= first]
        out.append((end, merged[end][1], ann[-1] if ann else first))
    return out


def pe_steps(pit: list) -> list:
    """各公表日の時点で分かっている四半期から [(日付, TTM EPS, 後から見た Forward EPS), ...]。
    TTM = 直近の発表済み4四半期の合計。後から見た Forward = その時点で未発表だった次の4四半期の（実際の）合計。
    4四半期が連続していない・まだ発表されていない場合は None"""
    if not pit:
        return []
    ends = [pd.Timestamp(e) for e, _, _ in pit]
    vals = [v for _, v, _ in pit]

    def run(i0: int) -> float | None:          # i0..i0+3 が連続した4四半期なら合計
        if i0 < 0 or i0 + 3 >= len(pit):
            return None
        if any(not 75 <= (ends[k + 1] - ends[k]).days <= 105 for k in range(i0, i0 + 3)):
            return None
        return float(sum(vals[i0:i0 + 4]))

    out = []
    for day in sorted({a for _, _, a in pit}):
        known = [i for i, (_, _, a) in enumerate(pit) if a <= day]
        last = max(known)                         # 発表済みで一番新しい四半期
        ttm = run(last - 3) if all(i in known for i in range(last - 3, last + 1)) else None
        out.append((day, ttm, run(last + 1)))
    return out


def sec_earnings_dates(cik: int) -> list[str]:
    """決算発表日 = 8-K の Item 2.02（Results of Operations）の提出日"""
    sub = _sec_get(f"https://data.sec.gov/submissions/CIK{cik:010d}.json")
    rec = sub.get("filings", {}).get("recent", {})
    out = []
    for form, date, items in zip(rec.get("form", []), rec.get("filingDate", []), rec.get("items", [])):
        if form.startswith("8-K") and "2.02" in str(items):
            out.append(date)
    return sorted(set(out))


def fetch_sec(symbol: str, splits: list | None = None) -> dict:
    cik = cik_for(symbol)
    if cik is None:
        return {"sec_error": "not in SEC ticker list (non-US or ETF?)"}
    facts = _sec_get(f"https://data.sec.gov/api/xbrl/companyfacts/CIK{cik:010d}.json")
    sales, stag = sec_quarterly(facts, REV_TAGS, "USD")
    eps, etag = sec_quarterly(facts, EPS_TAGS, "USD/shares")
    out = {"cik": cik, "sec_sales": [[d, v] for d, v in sales[-16:]], "sec_eps": [[d, v] for d, v in eps[-16:]],
           "sec_tags": [stag, etag]}
    er = []
    try:
        er = sec_earnings_dates(cik)
        out["sec_er_dates"] = er[-16:]
    except Exception as e:
        out["sec_er_error"] = str(e)
    out["sec_eps_pit"] = [list(r) for r in sec_eps_pit(facts, splits or [], er)]
    return out


def fetch(symbol: str) -> dict:
    import yfinance as yf
    t = yf.Ticker(symbol)
    out = {"symbol": symbol, "earnings": [], "eps": [], "sales": [], "fetched": time.time(), "v": 3}
    splits = []
    try:                                          # SEC の EPS を今の株数ベースに直すのに使う
        sp = t.splits
        if sp is not None and len(sp):
            splits = [[pd.Timestamp(d).strftime("%Y-%m-%d"), float(r)] for d, r in sp.items() if r and r > 0]
    except Exception as e:
        out["split_error"] = str(e)
    out["splits"] = splits
    try:                                          # PE 用に株価の配当調整を戻すのに使う（金額は分割調整済み）
        dv = t.dividends
        out["dividends"] = [[pd.Timestamp(d).strftime("%Y-%m-%d"), float(v)] for d, v in dv.items() if v and v > 0] \
            if dv is not None else []
    except Exception as e:
        out["div_error"] = str(e)
    try:
        out.update(fetch_sec(symbol, splits))
    except Exception as e:
        out["sec_error"] = str(e)
    try:
        ed = t.get_earnings_dates(limit=16)
        if ed is not None and len(ed):
            ed = ed.sort_index()
            for ts, r in ed.iterrows():
                d = pd.Timestamp(ts)
                d = d.tz_convert("America/New_York") if d.tzinfo else d
                out["earnings"].append({"date": d.strftime("%Y-%m-%d"), "est": _f(r.get("EPS Estimate")),
                                        "eps": _f(r.get("Reported EPS")), "surprise": _f(r.get("Surprise(%)"))})
    except Exception as e:
        out["earn_error"] = str(e)
    try:
        q = t.quarterly_income_stmt
        if q is not None and not q.empty:
            for key, dst in (("Total Revenue", "sales"), ("Diluted EPS", "eps_gaap")):
                if key in q.index:
                    s = q.loc[key].dropna().sort_index()
                    out[dst] = [[pd.Timestamp(d).strftime("%Y-%m-%d"), _f(v)] for d, v in s.items()]
    except Exception as e:
        out["stmt_error"] = str(e)
    # EPS（実績）は決算日の一覧から（8四半期以上あるので前年同期比が出せる）
    out["eps"] = [[e["date"], e["eps"]] for e in out["earnings"] if e["eps"] is not None]
    return out


def demo(symbol: str) -> dict:
    rng = np.random.default_rng(zlib.crc32(symbol.encode()))
    end = pd.Timestamp("2026-11-17")
    dates = [end - pd.DateOffset(months=3 * k) - pd.Timedelta(days=int(rng.integers(0, 20))) for k in range(11, -1, -1)]
    eps = np.cumsum(rng.normal(0.05, 0.08, 12)) + 1.0
    sales = np.cumsum(rng.normal(0.03, 0.04, 12)) * 1e9 + 5e9
    out = {"symbol": symbol, "fetched": time.time(), "demo": True,
           "earnings": [{"date": d.strftime("%Y-%m-%d"), "est": float(e - rng.normal(0, 0.05)), "eps": float(e),
                         "surprise": float(rng.normal(3, 8))} for d, e in zip(dates, eps)],
           "sales": [[d.strftime("%Y-%m-%d"), float(v)] for d, v in zip(dates[-5:], sales[-5:])]}
    out["earnings"].append({"date": (end + pd.Timedelta(days=60)).strftime("%Y-%m-%d"), "est": float(eps[-1] * 1.1),
                            "eps": None, "surprise": None})
    out["eps"] = [[e["date"], e["eps"]] for e in out["earnings"] if e["eps"] is not None]
    return out


def cached(symbol: str, max_age: float = 86400) -> dict | None:
    f = CACHE / f"{symbol.replace('/', '_')}.json"
    try:
        d = json.loads(f.read_text())
        if d.get("v") == 3 and time.time() - float(d.get("fetched", 0)) < max_age:
            return d
    except Exception:
        pass
    return None


def load(symbol: str, demo_mode: bool = False) -> dict:
    if demo_mode:
        return demo(symbol)
    d = cached(symbol)
    if d is not None:
        return d
    d = fetch(symbol)
    CACHE.mkdir(parents=True, exist_ok=True)
    (CACHE / f"{symbol.replace('/', '_')}.json").write_text(json.dumps(d))
    return d


def growth(series: list, lag: int = 4) -> list[tuple[str, float | None]]:
    """[(期末日, 値), ...] → 前年同期比 %。1年前（±25日）の同じ四半期と比べる。前年が0以下なら None"""
    pts = [(pd.Timestamp(d), v) for d, v in series if v is not None]
    out = []
    for d, v in pts:
        prev = [pv for pd_, pv in pts if abs((d - pd_).days - 365) <= 25]
        if not prev:
            continue
        p = prev[0]
        out.append((d.strftime("%Y-%m-%d"), (v / p - 1) * 100 if p > 0 else None))
    return out


def summary(d: dict, today: pd.Timestamp | None = None) -> dict:
    """チャートの情報欄用: 次の決算日、EPS・売上の前年同期比（直近4四半期）、サプライズ"""
    today = today or pd.Timestamp.now().normalize()
    past = [e for e in d.get("earnings", []) if e.get("eps") is not None]
    fut = [e for e in d.get("earnings", []) if e.get("eps") is None and pd.Timestamp(e["date"]) >= today - pd.Timedelta(days=1)]
    nxt = min(fut, key=lambda e: e["date"]) if fut else None
    # 業績は SEC（10-Q / 10-K の XBRL、GAAP）を優先。無ければ Yahoo（EPS は調整後）
    if d.get("sec_eps"):
        eg, esrc = growth(d["sec_eps"])[-4:], "SEC GAAP"
    else:
        eg, esrc = growth(d.get("eps", []))[-4:], "Yahoo adj."
    if d.get("sec_sales"):
        sg, ssrc = growth(d["sec_sales"])[-4:], "SEC"
    else:
        sg, ssrc = growth(d.get("sales", []))[-4:], "Yahoo"
    dates = [e["date"] for e in past]
    if d.get("sec_er_dates"):            # 過去の決算発表日は 8-K（Item 2.02）の提出日
        dates = sorted(set(dates) | set(d["sec_er_dates"]))
    return {"next": nxt["date"] if nxt else None, "next_days": (pd.Timestamp(nxt["date"]) - today).days if nxt else None,
            "eps_g": [g for _, g in eg], "sales_g": [g for _, g in sg], "eps_q": [q for q, _ in eg], "sales_q": [q for q, _ in sg],
            "eps_src": esrc, "sales_src": ssrc,
            "last_surprise": past[-1]["surprise"] if past else None,
            "dates": dates, "surprises": [e.get("surprise") for e in past]}


# ------------------------------------------------------------ Put/Call 比
def pcr_snapshot(symbols=("SPY", "QQQ"), n_exp: int = 4) -> dict:
    import yfinance as yf
    row = {}
    for s in symbols:
        try:
            t = yf.Ticker(s)
            pv = cv = po = co = 0.0
            for exp in list(t.options)[:n_exp]:
                ch = t.option_chain(exp)
                pv += float(ch.puts["volume"].fillna(0).sum())
                cv += float(ch.calls["volume"].fillna(0).sum())
                po += float(ch.puts["openInterest"].fillna(0).sum())
                co += float(ch.calls["openInterest"].fillna(0).sum())
            row[f"{s}_vol"] = pv / cv if cv > 0 else np.nan
            row[f"{s}_oi"] = po / co if co > 0 else np.nan
        except Exception:
            row[f"{s}_vol"] = row[f"{s}_oi"] = np.nan
    return row


def pcr_update(now: pd.Timestamp | None = None) -> pd.DataFrame:
    """その取引日の値を保存する。取引時間中に取った値は途中経過（final=0）として持ち、
    引け後（または翌日の寄り付き前・休場日）に取り直して確定値（final=1）で上書きする"""
    from . import mcal
    day, final = mcal.current_session(now)
    df = pcr_load()
    d = pd.Timestamp(day)
    if d in df.index and df.loc[d, ["SPY_vol", "QQQ_vol"]].notna().any() and df.loc[d].get("final", 1) == 1:
        return df
    row = pcr_snapshot()
    row["final"] = 1.0 if final else 0.0
    for k, v in row.items():
        df.loc[d, k] = v
    df = df.sort_index()
    from .safeio import atomic_write
    atomic_write(PCR_FILE, df.to_csv(index_label="date"), mode=0o644)
    return df


def pcr_load() -> pd.DataFrame:
    try:
        df = pd.read_csv(PCR_FILE, index_col=0, parse_dates=True)
        if "final" not in df.columns:      # 以前の形式（列なし）は確定扱い
            df["final"] = 1.0
        return df
    except Exception:
        return pd.DataFrame(columns=["SPY_vol", "SPY_oi", "QQQ_vol", "QQQ_oi", "final"], dtype=float)


def pcr_demo() -> pd.DataFrame:
    idx = pd.bdate_range(end="2026-11-17", periods=40)
    rng = np.random.default_rng(5)
    return pd.DataFrame({"SPY_vol": rng.normal(1.2, 0.2, 40), "SPY_oi": rng.normal(1.6, 0.1, 40),
                         "QQQ_vol": rng.normal(1.0, 0.2, 40), "QQQ_oi": rng.normal(1.3, 0.1, 40)}, index=idx)
