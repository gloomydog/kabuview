from __future__ import annotations

import math

import numpy as np
import pandas as pd


def sma(s: pd.Series, n: int) -> pd.Series:
    return s.rolling(n, min_periods=n).mean()


def ema(s: pd.Series, n: int) -> pd.Series:
    """EMA（TradingView の ta.ema と同じく最初のバーから計算。上場直後の銘柄でも表示される）"""
    return s.ewm(span=n, adjust=False, min_periods=1).mean()


def vp_macd(df: pd.DataFrame, n: int = 20, m: int = 20, fast: int = 12, slow: int = 26, sig: int = 9, lam: float = 0.82,
            formula: str = "Optimized"):
    """VP-MACD。formula = "Optimized"（既定）なら P* = 2·Close − Open = Close + (Close − Open)。
    論文の P·(1 + σ·r) で σ をその日の値幅 ÷ 終値にすると、ちょうどこの形になる（出来高・n・m は使わない）。
    SPY・QQQ・DIA・IWM で 2018〜2022 年に式とパラメータを選び、2005〜2017 年と 2023〜2026 年で確かめたもの（λ 0.82）。差は統計的に有意ではない（docs/vp-macd を参照）。

    formula = "Paper" は論文（Lin et al. 2026, arXiv:2604.26063）の式そのまま。価格の代わりに次の P* で MACD を作る:
      σᵢ = STD(Highᵢ − Lowᵢ) ÷ Closeᵢ          … 値幅のばらつき（STD は直近 m 本、母標準偏差）
      rᵢ = (Closeᵢ − Openᵢ) ÷ (Highᵢ − Lowᵢ)   … ローソク足の実体の向きと強さ（−1〜1。値幅 0 なら 0）
      P*ₜ = Σᵢ₌ₜ₋ₙ^ₜ₋₁ Closeᵢ·Volᵢ·σᵢ·rᵢ ÷ Σ Volᵢ … 前日までの n 本（当日を含まない。論文の式 (8) のとおり）
    VP-MACD = EMA_fast(P*) − EMA_slow(P*)、Signal = EMA_sig(VP-MACD)。
    売買（論文の式 (13)、ロングのみ）: 買い = VP-MACD が λ·Signal を上抜け（ノーポジのとき）、
    売り = VP-MACD が Signal を下抜け（保有中のとき）。
    論文に書かれていない n・m は既定 20。戻り値: (VP-MACD, Signal, 買い, 売り)"""
    o, h, l, c, v = (df[k].to_numpy(float) for k in ("Open", "High", "Low", "Close", "Volume"))
    if formula != "Paper":
        return _macd_lambda(2 * c - o, fast, slow, sig, lam)
    rng = h - l
    sigma = pd.Series(rng).rolling(m, min_periods=m).std(ddof=0).to_numpy() / c
    with np.errstate(invalid="ignore", divide="ignore"):
        r = np.where(rng > 0, (c - o) / rng, np.where(np.isfinite(rng), 0.0, np.nan))
    num = pd.Series(c * v * sigma * r).rolling(n, min_periods=n).sum().shift(1).to_numpy()
    den = pd.Series(v).rolling(n, min_periods=n).sum().shift(1).to_numpy()
    with np.errstate(invalid="ignore", divide="ignore"):
        pstar = np.where(den > 0, num / den, np.nan)
    return _macd_lambda(pstar, fast, slow, sig, lam)


def _macd_lambda(pstar, fast, slow, sig, lam):
    """P* の MACD と、λ つきの売買（ロングのみ）"""
    ps = pd.Series(pstar)
    line = (ps.ewm(span=fast, adjust=False, min_periods=1).mean() - ps.ewm(span=slow, adjust=False, min_periods=1).mean()).to_numpy()
    signal = pd.Series(line).ewm(span=sig, adjust=False, min_periods=1).mean().to_numpy()
    k = len(line)
    buy, sell = np.zeros(k, bool), np.zeros(k, bool)
    held = False
    for i in range(1, k):
        a0, a1, s0, s1 = line[i - 1], line[i], signal[i - 1], signal[i]
        if not np.isfinite([a0, a1, s0, s1]).all():
            continue
        if not held and a0 <= lam * s0 and a1 > lam * s1:
            buy[i], held = True, True
        elif held and a0 >= s0 and a1 < s1:
            sell[i], held = True, False
    return line, signal, buy, sell


def rs_line(close: pd.Series, bench: pd.Series) -> pd.Series:
    """Relative Strength line = 銘柄 / ベンチマーク"""
    return close / bench


def mansfield_rs(rs: pd.Series, n: int) -> pd.Series:
    """Mansfield RS = (RS / SMA(RS, n) - 1) * 100"""
    return (rs / sma(rs, n) - 1.0) * 100.0


def rs_new_high(rs: pd.Series, n: int) -> pd.Series:
    return rs >= rs.rolling(n, min_periods=n).max()


# Mansfield / RS新高値の期間（概ね52週相当）
RS_LOOKBACK = {"5m": 200, "15m": 200, "30m": 200, "1h": 200, "4h": 200,
               "1D": 252, "1W": 52, "1M": 12, "1Q": 4, "1Y": 2}


def bollinger(s: pd.Series, n: int = 20, k: float = 2.0):
    """(中心線, 上バンド, 下バンド)。標準偏差は母標準偏差（TradingView と同じ）"""
    mid = sma(s, n)
    sd = s.rolling(n, min_periods=n).std(ddof=0)
    return mid, mid + k * sd, mid - k * sd


def hlc3(df: pd.DataFrame) -> pd.Series:
    return (df["High"] + df["Low"] + df["Close"]) / 3.0


VWAP_ANCHORS = {"Session": None, "Week": "W", "Month": "M", "Quarter": "Q", "Year": "Y"}


def vwap(df: pd.DataFrame, anchor: str = "Session") -> pd.Series:
    """期間ごとにリセットする VWAP（価格は hlc3。TradingView の VWAP と同じ）"""
    tp, v = hlc3(df), df["Volume"].astype(float)
    freq = VWAP_ANCHORS.get(anchor)
    key = df.index.normalize() if freq is None else df.index.to_period(freq)
    cpv = (tp * v).groupby(key).cumsum()
    cv = v.groupby(key).cumsum()
    return (cpv / cv.where(cv > 0)).rename("VWAP")


def anchored_vwap(df: pd.DataFrame, i0: int) -> np.ndarray:
    """バー i0 から累積する Anchored VWAP（i0 より前は NaN）"""
    tp = hlc3(df).to_numpy(float)
    v = df["Volume"].to_numpy(float)
    out = np.full(len(df), np.nan)
    if 0 <= i0 < len(df):
        cv = np.cumsum(v[i0:])
        with np.errstate(invalid="ignore", divide="ignore"):
            out[i0:] = np.where(cv > 0, np.cumsum(tp[i0:] * v[i0:]) / cv, np.nan)
    return out


def atr(df: pd.DataFrame, n: int = 14) -> pd.Series:
    """Average True Range（Wilder の RMA。初期値は最初の n 本の TR 平均 = TradingView と同じ）"""
    h, l, c = (df[k].to_numpy(float) for k in ("High", "Low", "Close"))
    pc = np.r_[np.nan, c[:-1]]
    tr = np.nanmax(np.vstack([h - l, np.abs(h - pc), np.abs(l - pc)]), axis=0)
    out = np.full(len(tr), np.nan)
    if len(tr) >= n:
        # 漸化式なのでループだが、numpy の要素アクセスより Python の float の方が1桁速い（計算結果は同じ）
        a = float(tr[:n].mean())
        res = [a]
        for x in tr[n:].tolist():
            a = (a * (n - 1) + x) / n
            res.append(a)
        out[n - 1:] = res
    return pd.Series(out, index=df.index, name="ATR")


def rma(x: np.ndarray, n: int) -> np.ndarray:
    """Wilder の RMA（TradingView の ta.rma と同じ: 最初の有効な n 本の SMA を初期値にする）"""
    x = np.asarray(x, float)
    out = np.full(len(x), np.nan)
    ok = np.flatnonzero(np.isfinite(x))
    if n < 1 or len(ok) < n:
        return out
    s = int(ok[0])
    if not np.isfinite(x[s:s + n]).all():
        return out
    a = float(x[s:s + n].mean())
    res = [a]
    for v in x[s + n:].tolist():
        if v == v:
            a = (a * (n - 1) + v) / n
        res.append(a)
    out[s + n - 1:] = res
    return out


def rsi(s: pd.Series, n: int = 14) -> pd.Series:
    """RSI（Wilder。TradingView の ta.rsi と同じ）: 100 − 100 / (1 + RMA(上昇幅) / RMA(下落幅))"""
    ch = s.astype(float).diff().to_numpy()
    up = rma(np.where(np.isnan(ch), np.nan, np.maximum(ch, 0.0)), n)
    dn = rma(np.where(np.isnan(ch), np.nan, np.maximum(-ch, 0.0)), n)
    with np.errstate(invalid="ignore", divide="ignore"):
        out = np.where(dn == 0, 100.0, np.where(up == 0, 0.0, 100.0 - 100.0 / (1.0 + up / dn)))
    out[~(np.isfinite(up) & np.isfinite(dn))] = np.nan
    return pd.Series(out, index=s.index, name="RSI")


def keltner(df: pd.DataFrame, n: int = 20, k: float = 2.0, atr_len: int = 10):
    """Keltner Channels（TradingView の既定: 中心 = EMA(n)、上下 = 中心 ± k × ATR(atr_len)）。
    (中心線, 上バンド, 下バンド)"""
    mid = ema(df["Close"], n)
    a = atr(df, atr_len)
    return mid, mid + k * a, mid - k * a


def vwap_period_starts(df: pd.DataFrame, anchor: str = "Session") -> np.ndarray:
    """各バーが VWAP 期間の最初のバーかどうか（線を途切れさせる位置）"""
    freq = VWAP_ANCHORS.get(anchor)
    key = df.index.normalize() if freq is None else df.index.to_period(freq)
    k = pd.Series(np.asarray(key)).to_numpy()
    starts = np.r_[True, k[1:] != k[:-1]]
    return starts


def atr_pct_multiple(df: pd.DataFrame, atr_len: int = 14, ma_len: int = 50) -> pd.DataFrame:
    """ATR% multiple from MA（jfsrev / Fred6724）:
    A = ATR% = ATR / 終値、B = 終値の SMA(ma_len) からの乖離率、Multiple = B / A"""
    c = df["Close"]
    ma = sma(c, ma_len)
    atr_pct = atr(df, atr_len) / c * 100
    gain = (c / ma - 1) * 100
    return pd.DataFrame({"MULT": gain / atr_pct, "ATRP": atr_pct, "GAIN": gain})


def distribution_days(df: pd.DataFrame, window: int = 25, drop_pct: float = 0.2,
                      expire_gain_pct: float = 5.0, stalling: bool = True,
                      stall_gain_pct: float = 0.4, stall_near_high_pct: float = 3.0) -> tuple[pd.Series, pd.Series]:
    """O'Neil / IBD の Distribution Day。
    DD = 指数が前日比 −0.2% 以上下落し、出来高が前日より多い日。
    失速日（stalling day, stalling=True のとき DD に数える）= 上昇日だが上げ幅が +0.4% 未満、出来高が前日より多く、
      終値がその日の値幅の下半分、かつ直近25日の高値から 3% 以内（上昇の途中・高値圏での買いの失速）。
    直近 25 営業日以内の DD を数える。DD の日の終値から指数が +5%（終値ベース）上昇したらその DD は消える
      （一度消えたものは戻らない）。
    戻り値: (各日の DD 数, その日の種類 0 = なし / 1 = DD / 2 = 失速日)"""
    c = df["Close"].to_numpy(float)
    v = df["Volume"].to_numpy(float)
    n = len(c)
    kind = np.zeros(n, np.int8)
    if n > 1:
        with np.errstate(invalid="ignore", divide="ignore"):
            chg = np.full(n, np.nan)
            chg[1:] = (c[1:] / c[:-1] - 1) * 100
            vup = np.zeros(n, bool)
            vup[1:] = (v[1:] > v[:-1]) & (v[1:] > 0)
            kind[(chg <= -drop_pct) & vup] = 1
            if stalling and "High" in df and "Low" in df:
                h, l_ = df["High"].to_numpy(float), df["Low"].to_numpy(float)
                lower_half = c < (h + l_) / 2
                hi25 = pd.Series(h).rolling(window, min_periods=1).max().to_numpy()
                near_high = c >= hi25 * (1 - stall_near_high_pct / 100)
                st = (chg >= 0) & (chg < stall_gain_pct) & vup & lower_half & near_high
                kind[st & (kind == 0)] = 2
    # 各 DD は「window 本たつ」か「終値が DD の日の終値 ×(1+expire) 以上になる」最初の日に消える（戻らない）。
    # DD ごとに消える日を求め、+1 / −1 の累積和で各日の個数にする（DD 数 × window の計算）
    delta = np.zeros(n + 1)
    js = np.flatnonzero(kind)
    if len(js):
        cp = np.r_[c, np.full(window, np.nan)]              # データの末尾より後ろ（下の tail で「残っている」扱い）
        win = np.lib.stride_tricks.sliding_window_view(cp, window)[js]   # win[k, d] = c[j + d]
        with np.errstate(invalid="ignore"):
            alive = win < (c[js] * (1 + expire_gain_pct / 100))[:, None]
        tail = js[:, None] + np.arange(window) >= n          # データの末尾より後ろは数えない
        alive |= tail
        gone = ~alive
        # 最初に消える位置（window 本すべて生きていれば window）
        end = np.where(gone.any(axis=1), gone.argmax(axis=1), window)
        np.add.at(delta, js, 1.0)
        np.add.at(delta, np.minimum(js + end, n), -1.0)
    counts = np.cumsum(delta[:n])
    return pd.Series(counts, index=df.index), pd.Series(kind, index=df.index)


# ------------------------------------------------------------ 出来高・値幅・パターン（Rust 版で追加）
def ud_volume_ratio(df: pd.DataFrame, n: int = 50) -> pd.Series:
    """Up/Down Volume 比: n 日間の上昇日の出来高合計 ÷ 下落日の出来高合計（>1 = 買い集め）"""
    c, v = df["Close"], df["Volume"].astype(float)
    chg = c.diff()
    up = v.where(chg > 0, 0.0).rolling(n, min_periods=n).sum()
    dn = v.where(chg < 0, 0.0).rolling(n, min_periods=n).sum()
    return up / dn.where(dn > 0)


def rvol(df: pd.DataFrame, n: int = 50) -> pd.Series:
    """相対出来高: 出来高 ÷ 直前 n 本の平均"""
    v = df["Volume"].astype(float)
    return v / v.rolling(n, min_periods=max(10, n // 2)).mean().shift(1)


def pocket_pivot(df: pd.DataFrame, lookback: int = 10) -> np.ndarray:
    """Pocket Pivot: 上昇日で、出来高が直前 lookback 日の下落日の最大出来高を上回る"""
    c, v = df["Close"], df["Volume"].astype(float)
    down_vol = v.where(c.diff() < 0, 0.0)
    mx = down_vol.rolling(lookback, min_periods=lookback).max().shift(1)
    return ((c.diff() > 0) & (v > mx) & (mx > 0)).to_numpy()


def dry_up(df: pd.DataFrame, n: int = 50, lookback: int = 10, frac: float = 0.6) -> np.ndarray:
    """出来高の枯れ: 直近 lookback 本で最少、かつ n 本平均の frac 倍未満"""
    v = df["Volume"].astype(float)
    avg = v.rolling(n, min_periods=max(10, n // 2)).mean().shift(1)
    low = v.rolling(lookback, min_periods=lookback).min()
    return ((v <= low) & (v < avg * frac) & (v > 0)).to_numpy()


def inside_bar(df: pd.DataFrame) -> np.ndarray:
    h, l = df["High"], df["Low"]
    return ((h <= h.shift(1)) & (l >= l.shift(1))).to_numpy().copy()


def adr_pct(df: pd.DataFrame, n: int = 20) -> pd.Series:
    """ADR%: (高値 ÷ 安値 − 1) の n 本平均 × 100"""
    return ((df["High"] / df["Low"] - 1).rolling(n, min_periods=max(5, n // 2)).mean() * 100)


def three_weeks_tight(daily: pd.DataFrame, tol: float = 1.5) -> pd.DatetimeIndex:
    """3 Weeks Tight: 週足終値が3週連続で前週比 ±tol% 以内。3週目の週の最終営業日を返す"""
    if daily is None or len(daily) < 20:
        return pd.DatetimeIndex([])
    per = daily.index.to_period("W-FRI")
    wc = daily["Close"].groupby(per).last()
    last_day = pd.Series(daily.index, index=per).groupby(level=0).last()   # 各週の最終営業日（apply より速い）
    ch = (wc / wc.shift(1) - 1).abs() * 100
    tight = (ch <= tol) & (ch.shift(1) <= tol)
    return pd.DatetimeIndex(last_day[tight.values].values)


def zigzag(h: np.ndarray, l: np.ndarray, th: float) -> list[tuple[int, str]]:
    """高値・安値の転換点（th = 転換とみなす変化率）。[(位置, 'H' or 'L'), ...]"""
    n = len(h)
    if n < 3:
        return []
    h, l = np.asarray(h, float).tolist(), np.asarray(l, float).tolist()   # Python の float で回す方が速い
    piv = []
    trend = 0
    hi_i, lo_i = 0, 0
    for i in range(1, n):
        if not (math.isfinite(h[i]) and math.isfinite(l[i])):
            continue
        if h[i] >= h[hi_i]:
            hi_i = i
        if l[i] <= l[lo_i]:
            lo_i = i
        if trend >= 0 and l[i] <= h[hi_i] * (1 - th) and i > hi_i:
            if trend == 1 or not piv:
                piv.append((hi_i, "H"))
            trend = -1
            lo_i = i
        elif trend <= 0 and h[i] >= l[lo_i] * (1 + th) and i > lo_i:
            if trend == -1:
                piv.append((lo_i, "L"))
            trend = 1
            hi_i = i
    return piv


def contractions(df: pd.DataFrame, window: int = 150, th: float | None = None) -> list[tuple[int, float, int, float]]:
    """VCP の押し（高値 → 安値）を新しいベースの高値から順に返す: [(i高値, 高値, i安値, 安値), ...]"""
    n = len(df)
    if n < 30:
        return []
    a = max(0, n - window)
    h = df["High"].to_numpy(float)[a:]
    l = df["Low"].to_numpy(float)[a:]
    if th is None:
        adr = float(adr_pct(df).iloc[-1]) if n > 25 else 3.0
        th = max(0.04, min(0.15, 2.0 * adr / 100)) if np.isfinite(adr) else 0.06
    piv = zigzag(h, l, th)
    if not piv:
        return []
    # 最後の確定した押しの後に続く「まだ確定していない押し」も足す
    last_i, last_t = piv[-1]
    if last_t == "H":
        lo = last_i + int(np.nanargmin(l[last_i:])) if last_i < len(l) - 1 else last_i
        if lo > last_i:
            piv.append((lo, "L"))
    highs = [p for p in piv if p[1] == "H"]
    if not highs:
        return []
    # ベースの起点 = 窓内の転換点の中で最も高い高値
    base = max(highs, key=lambda p: h[p[0]])
    legs = []
    k = piv.index(base)
    while k + 1 < len(piv):
        hi, lo = piv[k], piv[k + 1]
        if hi[1] == "H" and lo[1] == "L":
            legs.append((a + hi[0], float(h[hi[0]]), a + lo[0], float(l[lo[0]])))
        k += 1 if hi[1] != "H" else 2
    return legs[-6:]
