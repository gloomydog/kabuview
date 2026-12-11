"""業種・セクター別の RS ランキング

業種・セクターの対応は NASDAQ の銘柄スクリーナー（全米上場株、1回の取得）から。7日キャッシュ。
各銘柄の RS Rating（Breadth の母集団内の 1〜99）を業種ごとに集計し、中央値の高い順に並べる。
"""
from __future__ import annotations

import time
import zlib
from pathlib import Path

import numpy as np
import pandas as pd
import requests

CACHE = Path.home() / ".cache" / "kabuview" / "sectors.csv"
URL = "https://api.nasdaq.com/api/screener/stocks?tableonly=true&limit=25&offset=0&download=true"
HEADERS = {"User-Agent": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36",
           "Accept": "application/json, text/plain, */*", "Accept-Language": "en-US,en;q=0.9",
           "Origin": "https://www.nasdaq.com", "Referer": "https://www.nasdaq.com/"}
MIN_MEMBERS = 3
# 期間別リターン（DeepVue 風の Perf ビュー）。値は営業日数、YTD は前年最終営業日の終値から
PERIODS = [("1D", 1), ("1W", 5), ("1M", 21), ("3M", 63), ("6M", 126), ("YTD", None), ("1Y", 252)]


def load_sectors(force: bool = False, max_age: float = 7 * 86400) -> tuple[pd.DataFrame, str]:
    """index=銘柄（Yahoo 形式）, columns=sector, industry, mcap（時価総額。以前の版が保存したキャッシュには無い）"""
    if CACHE.exists() and not force and time.time() - CACHE.stat().st_mtime < max_age:
        return pd.read_csv(CACHE, index_col=0, keep_default_na=False), "cached"
    try:
        r = requests.get(URL, headers=HEADERS, timeout=40)
        r.raise_for_status()
        rows = r.json()["data"]["rows"]
        df = pd.DataFrame(rows)[["symbol", "sector", "industry", "marketCap"]].rename(columns={"marketCap": "mcap"})
        df["symbol"] = df["symbol"].str.strip().str.replace("/", "-", regex=False).str.replace("^", "-P", regex=False)
        df = df[(df["sector"].str.len() > 0) & (df["industry"].str.len() > 0)].drop_duplicates("symbol").set_index("symbol")
        CACHE.parent.mkdir(parents=True, exist_ok=True)
        df.to_csv(CACHE)
        return df, "updated"
    except Exception as e:
        if CACHE.exists():
            return pd.read_csv(CACHE, index_col=0, keep_default_na=False), f"stale cache ({e})"
        raise RuntimeError(f"sector list download failed: {e}")


def demo_sectors(symbols) -> pd.DataFrame:
    inds = [("Technology", "Semiconductors"), ("Technology", "Software"), ("Health Care", "Biotechnology"),
            ("Health Care", "Medical Devices"), ("Finance", "Banks"), ("Finance", "Insurance"),
            ("Energy", "Oil & Gas"), ("Industrials", "Aerospace"), ("Consumer Discretionary", "Retail"),
            ("Utilities", "Electric Utilities")]
    rows = [inds[zlib.crc32(s.encode()) % len(inds)] for s in symbols]
    return pd.DataFrame(rows, index=list(symbols), columns=["sector", "industry"])


def _ratings(scores: np.ndarray) -> np.ndarray:
    """各行（日付）で 1〜99 の順位に"""
    out = np.full(scores.shape, np.nan)
    for i, row in enumerate(scores):
        ok = np.isfinite(row)
        if ok.sum() < 50:
            continue
        r = pd.Series(row[ok]).rank(pct=True).to_numpy()
        out[i, ok] = np.clip(np.ceil(r * 99), 1, 99)
    return out


def stock_table(preps: list[dict], filters: dict) -> pd.DataFrame:
    """銘柄ごとの RS（今・1週前・4週前）、50日線より上か、前日比"""
    frames = []
    for p in preps:
        cols = p["screen"].index
        k = min(27, len(p["index"]))
        sc = np.asarray(p["rs"][-k:], dtype=float).copy()
        if filters.get("excl_spac", True):
            sc[:, p["spac"]] = np.nan
        mp = float(filters.get("min_price", 0) or 0)
        if mp > 0:
            with np.errstate(invalid="ignore"):
                sc[~(np.asarray(p["prev_close"][-k:], float) > mp)] = np.nan
        above = p["above"][50][-1] if 50 in p.get("above", {}) else np.zeros(len(cols), bool)
        mav = p["ma_valid"][50][-1] if 50 in p.get("ma_valid", {}) else np.zeros(len(cols), bool)
        scr = p["screen"]
        frames.append((cols, sc, above, mav, scr, _returns(p)))
    k = min(f[1].shape[0] for f in frames)
    allsc = np.concatenate([f[1][-k:] for f in frames], axis=1)
    rt = _ratings(allsc)
    syms = np.concatenate([np.asarray(f[0]) for f in frames])
    hist = {f"rs_w{w}": (rt[-1 - 5 * w] if k > 5 * w else np.full(rt.shape[1], np.nan)) for w in range(5)}
    hist["rs_w5"] = rt[-26] if k >= 26 else np.full(rt.shape[1], np.nan)
    df = pd.DataFrame({"rs": rt[-1], "rs_1w": rt[-6] if k >= 6 else np.nan, "rs_4w": rt[-22] if k >= 22 else np.nan,
                       **hist,
                       "above50": np.concatenate([f[2] for f in frames]).astype(float),
                       "ma_ok": np.concatenate([f[3] for f in frames]),
                       "chg": np.concatenate([f[4]["chg"].to_numpy(float) for f in frames]),
                       "close": np.concatenate([f[4]["close"].to_numpy(float) for f in frames]),
                       "name": np.concatenate([f[4]["name"].to_numpy(object) for f in frames]),
                       **{f"ret_{lab}": np.concatenate([f[5][lab] for f in frames]) for lab, _ in PERIODS}}, index=syms)
    df.loc[~df["ma_ok"], "above50"] = np.nan
    df = df[~df.index.duplicated()]
    return df[df["rs"].notna()]


def _returns(p: dict) -> dict:
    """銘柄ごとの期間リターン（%）。終値の履歴は prev_close（1行ずらした終値）+ 最新の終値から作る:
    n 本前の終値 = prev_close[-n]"""
    last = p["screen"]["close"].to_numpy(float)
    pc = p["prev_close"]
    nrow = pc.shape[0]
    out = {}
    with np.errstate(invalid="ignore", divide="ignore"):
        for lab, n in PERIODS:
            if n is None:
                idx = pd.DatetimeIndex(p["index"])
                prev_year = np.flatnonzero(idx.year < idx[-1].year)
                n = nrow - 1 - prev_year[-1] if len(prev_year) else 0   # 前年最終営業日が何本前か
            if lab == "1D":
                out[lab] = p["screen"]["chg"].to_numpy(float)
            elif 0 < n < nrow:
                base = np.asarray(pc[-n], dtype=float)
                r = (last / base - 1) * 100
                r[~(base > 0)] = np.nan
                out[lab] = r
            else:
                out[lab] = np.full(len(last), np.nan)
    return out


def _f(v):
    return None if v is None or pd.isna(v) else float(v)


def group_stats(df: pd.DataFrame, level: str) -> pd.DataFrame:
    """level 列でまとめた RS・Δ・>50MA%・期間リターン（いずれも構成銘柄の中央値）"""
    g = df.groupby(level)
    t = pd.DataFrame({"n": g.size(), "rs": g["rs"].median(), "rs_1w": g["rs_1w"].median(),
                      "rs_4w": g["rs_4w"].median(), "above50": g["above50"].mean() * 100, "chg": g["chg"].median(),
                      **{f"ret_{lab}": g[f"ret_{lab}"].median() for lab, _ in PERIODS}})
    t["d1w"] = t["rs"] - t["rs_1w"]
    t["d4w"] = t["rs"] - t["rs_4w"]
    return t


def rrg_points(df: pd.DataFrame, level: str, names) -> dict:
    """RRG: x = グループの RS 中央値（強さ）、y = 1週前からの変化（勢い）。5週分の軌跡（古い → 新しい）"""
    g = df.groupby(level)
    med = {w: g[f"rs_w{w}"].median() for w in range(6)}
    rrg = {}
    for name in names:
        pts = []
        for w in range(4, -1, -1):
            xv, prev = med[w].get(name), med[w + 1].get(name)
            if xv is not None and prev is not None and np.isfinite(xv) and np.isfinite(prev):
                pts.append([float(xv), float(xv - prev)])
        if pts:
            rrg[name] = pts
    return rrg


def member_row(sym: str, r) -> list:
    """[銘柄, 名前, RS, 前日比, 終値, [期間リターン…]]"""
    return [sym, str(r["name"])[:40], _f(r["rs"]), _f(r["chg"]), _f(r["close"]),
            [None if pd.isna(r[f"ret_{lab}"]) else round(float(r[f"ret_{lab}"]), 2) for lab, _ in PERIODS]]


def group_tables(st: pd.DataFrame, sectors: pd.DataFrame) -> dict:
    df = st.join(sectors, how="inner")
    out = {"matched": int(len(df)), "universe": int(len(st)), "members": {}}
    for level in ("industry", "sector"):
        t = group_stats(df, level)
        if level == "industry":
            t["sector"] = df.groupby(level)["sector"].agg(lambda s: s.mode().iloc[0] if len(s.mode()) else "")
        t = t[t["n"] >= MIN_MEMBERS].sort_values("rs", ascending=False)
        t["rank"] = np.arange(1, len(t) + 1)
        t["rank_4w"] = t["rs_4w"].rank(ascending=False, method="min")   # 4週前の順位（どれだけ順位を上げたか）
        top = {name: list(sub.sort_values("rs", ascending=False).index[:3]) for name, sub in df.groupby(level)}
        rows = []
        for name, r in t.iterrows():
            f = lambda k: _f(r.get(k))
            rows.append({"name": str(name), "sector": str(r.get("sector", "")) if level == "industry" else "",
                         "n": int(r["n"]), "rs": f("rs"), "d1w": f("d1w"), "d4w": f("d4w"), "above50": f("above50"),
                         "chg": f("chg"), "rank": int(r["rank"]), "rank_4w": f("rank_4w"), "top": top.get(name, []),
                         "perf": [f(f"ret_{lab}") for lab, _ in PERIODS]})
        out[level] = rows
        out[f"rrg_{level}"] = rrg_points(df, level, [r["name"] for r in rows])
        for name, sub in df.groupby(level):
            out["members"][f"{level}:{name}"] = [member_row(s, r) for s, r in sub.sort_values("rs", ascending=False).iterrows()]
    out["periods"] = [lab for lab, _ in PERIODS]
    return out
