"""PE（株価収益率）の推移

- Forward PE（本来の、アナリスト予想ベース）: Yahoo の予想 EPS を銘柄ごとに1日1行保存していく（過去分は取れない）。
  ~/.local/share/kabuview/forward/<銘柄>.csv。後から定義を変えられるよう、来期・今期・次の2四半期の予想も生のまま残す
- 過去分の代わり（SEC の実績 EPS から。fundamentals.sec_eps_pit / pe_steps）
  - TTM PE = 株価 ÷ その日までに発表済みの直近4四半期 EPS の合計
  - 後から見た Forward PE = 株価 ÷ その日の時点で未発表だった次の4四半期の実際の EPS の合計
    （予想が完璧に当たっていたら付いていた Forward PE。直近1年分は実績がまだ無いので出ない）

注意: Yahoo の予想は調整後（non-GAAP）、SEC は GAAP なので、SBC や一時損益の大きい会社では水準がずれる。
"""
from __future__ import annotations

from pathlib import Path

import numpy as np
import pandas as pd

FWD_DIR = Path.home() / ".local" / "share" / "kabuview" / "forward"
COLS = ["price", "ntm_eps", "fwd_eps", "fy0_eps", "fy1_eps", "q0_eps", "q1_eps", "fy_frac",
        "trailing_eps", "fwd_pe", "trailing_pe", "final"]


def _f(x):
    try:
        x = float(x)
        return x if np.isfinite(x) else np.nan
    except Exception:
        return np.nan


def _file(sym: str) -> Path:
    return FWD_DIR / f"{sym.upper().replace('/', '_')}.csv"


def snapshot(sym: str, now: pd.Timestamp | None = None) -> dict | None:
    """今の予想 EPS。個別株以外（ETF・指数）は None。
    ntm_eps（今後12か月）= 今期予想と来期予想を、今期の経過割合で按分したもの（予想が無ければ forwardEps）"""
    import yfinance as yf
    t = yf.Ticker(sym)
    i = t.info or {}
    if i.get("quoteType") != "EQUITY":
        return None
    row = {"price": _f(i.get("currentPrice") or i.get("regularMarketPrice")),
           "fwd_eps": _f(i.get("forwardEps")), "trailing_eps": _f(i.get("trailingEps")),
           "fwd_pe": _f(i.get("forwardPE")), "trailing_pe": _f(i.get("trailingPE"))}
    try:
        ee = t.earnings_estimate
        avg = ee["avg"] if ee is not None and "avg" in ee else {}
        for k, col in (("0q", "q0_eps"), ("+1q", "q1_eps"), ("0y", "fy0_eps"), ("+1y", "fy1_eps")):
            row[col] = _f(avg.get(k)) if k in avg else np.nan
    except Exception:
        pass
    now = now or pd.Timestamp.now(tz="UTC")
    a, b = i.get("lastFiscalYearEnd"), i.get("nextFiscalYearEnd")
    frac = np.nan
    if a and b and b > a:
        frac = float(np.clip((now.timestamp() - a) / (b - a), 0, 1))
    row["fy_frac"] = frac
    fy0, fy1 = row.get("fy0_eps", np.nan), row.get("fy1_eps", np.nan)
    row["ntm_eps"] = (1 - frac) * fy0 + frac * fy1 if np.isfinite([fy0, fy1, frac]).all() else row["fwd_eps"]
    if not np.isfinite([row["ntm_eps"], row["fwd_eps"]]).any():
        return None
    return row


def load(sym: str) -> pd.DataFrame:
    try:
        return pd.read_csv(_file(sym), index_col=0, parse_dates=True)
    except Exception:
        return pd.DataFrame(columns=COLS, dtype=float)


def needs_update(sym: str, now: pd.Timestamp | None = None) -> bool:
    """その取引日の行が無い、または途中経過（取引時間中に取った値）しか無くて今は引け後"""
    from . import mcal
    day, final = mcal.current_session(now)
    df = load(sym)
    d = pd.Timestamp(day)
    if d not in df.index:
        return True
    return bool(final) and df.loc[d].get("final", 1) != 1


def update(sym: str, now: pd.Timestamp | None = None) -> bool:
    """その取引日の行を保存する（引け後に取り直して確定値で上書き）。保存したら True"""
    from . import mcal
    from .safeio import atomic_write
    if not needs_update(sym, now):
        return False
    row = snapshot(sym, now)
    if row is None:
        return False
    day, final = mcal.current_session(now)
    row["final"] = 1.0 if final else 0.0
    df = load(sym)
    d = pd.Timestamp(day)
    for k in COLS:
        df.loc[d, k] = row.get(k, np.nan)
    df = df.sort_index()[COLS]
    FWD_DIR.mkdir(parents=True, exist_ok=True)
    atomic_write(_file(sym), df.to_csv(index_label="date"), mode=0o644)
    return True


def update_many(symbols, log=None) -> int:
    n = 0
    for s in dict.fromkeys(x.upper() for x in symbols if x and not x.startswith("^") and "=" not in x):
        try:
            n += update(s)
        except Exception as e:
            if log:
                log(f"Forward EPS {s}: {e}")
    return n


def steps_series(steps: list, col: int) -> pd.Series:
    """pe_steps の1列を日付つきの階段状の系列に。None（データ無し）は -inf にしておく
    （BarAligner は NaN を飛ばして前の値を引き延ばすので、「ここから無い」を残すため）"""
    if not steps:
        return pd.Series(dtype=float)
    idx = pd.to_datetime([r[0] for r in steps])
    vals = [r[col] if r[col] is not None else -np.inf for r in steps]
    return pd.Series(vals, index=idx, dtype=float)


def dividend_factor(adj_close: pd.Series, dividends: list) -> pd.Series:
    """配当調整済みの株価（yfinance auto_adjust）÷ これ = 配当調整なし（分割調整のみ）の株価。
    Yahoo と同じく、権利落ち日ごとに (1 − 配当 ÷ 前日の終値) を過去側に掛けていく"""
    idx = adj_close.index
    adj = adj_close.to_numpy(float)
    out = np.ones(len(adj))
    f = 1.0
    if len(adj):
        ex = pd.to_datetime([d for d, _ in dividends])
        if idx.tz is not None and ex.tz is None:
            ex = ex.tz_localize(idx.tz)
        for e, (_, amt) in sorted(zip(ex, dividends), key=lambda r: r[0], reverse=True):
            i = int(idx.searchsorted(e))
            if i <= 0 or i > len(adj):
                continue
            raw_prev = adj[i - 1] / f
            if raw_prev > amt > 0:
                f *= 1 - amt / raw_prev
            out[:i] = f
    return pd.Series(out, index=idx)


def pe(close: np.ndarray, eps: np.ndarray | None) -> np.ndarray:
    """株価 ÷ EPS。EPS が 0 以下（赤字）や無いところは NaN"""
    if eps is None:
        return np.full(len(close), np.nan)
    eps = np.asarray(eps, float)
    with np.errstate(invalid="ignore", divide="ignore"):
        return np.where(np.isfinite(eps) & (eps > 0), close / eps, np.nan)
