"""VIX と Breadth を組み合わせた地合いの指標（日足で計算し、サーバーが各バーに揃える）。

Fear × Damage: 「恐怖」（VIX の1年パーセンタイル）と「値崩れ」（% above 50MA）のずれで地合いを4つに分ける。
Capitulation → Thrust: 投げ売り（VIX の期間構造の逆転・20日線より上の銘柄の少なさ・下落出来高の偏り）の後、
  10日以内に出来高と 4% Breadth を伴う反発が来た日。
どちらも各日の値はその日までのデータだけで決まる（先読みなし）。
"""
from __future__ import annotations

import numpy as np
import pandas as pd

# ---- Fear × Damage
FEAR_WIN = 252             # VIX のパーセンタイルを取る期間（約1年）
FD_FEAR = 50.0             # これ以上 = 恐怖が強い（VIX が過去1年の中央値より上）
FD_HEALTH = 50.0           # % above 50MA がこれ以上 = 値崩れが小さい
FD_NAMES = ["Healthy", "Fear without damage", "Capitulation zone", "Complacent damage"]
FD_COLORS = ["#4caf50", "#2962ff", "#ff9800", "#f44336"]

# ---- Capitulation → Thrust
CAP_TERM = 1.0             # VIX / VIX3M がこれより大きい（期間構造の逆転）
CAP_PCT20 = 15.0           # 20日線より上の銘柄が これ % 未満
CAP_DNUP = 4.0             # 下落出来高 ÷ 上昇出来高 がこれ以上
CAP_WIN = 3                # 3つの条件が この日数以内にそろえば投げ売り
THR_WITHIN = 10            # 投げ売りから この日数以内の反発を見る
THR_UDR = 3.0              # 反発の日: 上昇出来高 ÷ 下落出来高 がこれ以上
THR_B4X = 2.0              # 反発の日: 4% 上昇銘柄数が直前20日平均のこの倍以上


def pct_rank(s: pd.Series, n: int = FEAR_WIN, min_periods: int | None = None) -> pd.Series:
    """直近 n 日の中での順位（0〜100。その日を含む。同じ値は平均順位）"""
    mp = n // 2 if min_periods is None else min_periods
    return s.rolling(n, min_periods=mp).rank(pct=True) * 100


def fear_damage(vix: pd.Series, pct50: pd.Series) -> pd.DataFrame:
    """FEAR = VIX の1年パーセンタイル、HEALTH = % above 50MA、Q = 象限（FD_NAMES の番号、計算できない日は NaN）"""
    idx = pct50.index
    fear = pct_rank(vix.dropna()).reindex(idx, method="ffill", limit=5)
    h = pct50.astype(float)
    hi_f, hi_h = fear >= FD_FEAR, h >= FD_HEALTH
    q = np.select([~hi_f & hi_h, hi_f & hi_h, hi_f & ~hi_h], [0.0, 1.0, 2.0], 3.0)
    q = pd.Series(q, index=idx).where(fear.notna() & h.notna())
    return pd.DataFrame({"FEAR": fear, "HEALTH": h, "Q": q})


def capitulation_thrust(vix: pd.Series, vix3m: pd.Series, pct20: pd.Series, upvol: pd.Series, dnvol: pd.Series,
                        b4up: pd.Series) -> pd.DataFrame:
    """C1〜C3 = 投げ売りの3条件（0/1）、NCOND = その日に満たした数、WASH = 投げ売りの日（3条件が CAP_WIN 日以内にそろった）、
    THRUST = 投げ売りから THR_WITHIN 日以内の反発の日（投げ売り1回につき最初の1回だけ）"""
    idx = pct20.index
    term = (vix / vix3m).reindex(idx, method="ffill", limit=5)
    with np.errstate(invalid="ignore", divide="ignore"):
        dnup = dnvol / upvol.where(upvol > 0)
        udr = upvol / dnvol.where(dnvol > 0)
    c1 = (term > CAP_TERM).astype(float)
    c2 = (pct20 < CAP_PCT20).astype(float)
    c3 = (dnup >= CAP_DNUP).astype(float)
    ok = term.notna() & pct20.notna() & upvol.notna()
    recent = lambda c: c.rolling(CAP_WIN, min_periods=1).max() > 0
    wash = recent(c1) & recent(c2) & recent(c3) & ok
    # 投げ売りの日からの経過日数（直近の投げ売り）
    pos = np.arange(len(idx), dtype=float)
    last_w = pd.Series(np.where(wash, pos, np.nan), index=idx).ffill()
    since = pos - last_w.to_numpy()
    b4avg = b4up.rolling(20, min_periods=10).mean().shift(1)
    cand = ((since >= 1) & (since <= THR_WITHIN) & (udr >= THR_UDR) & (b4up >= THR_B4X * b4avg)).to_numpy()
    # 同じ投げ売りに対する2回目以降の反発は出さない
    thrust = np.zeros(len(idx), bool)
    used = -1.0
    lw = last_w.to_numpy()
    for i in np.flatnonzero(cand):
        if lw[i] != used:
            thrust[i] = True
            used = lw[i]
    nc = (c1 + c2 + c3).where(ok)
    return pd.DataFrame({"C1": c1.where(ok), "C2": c2.where(ok), "C3": c3.where(ok), "NCOND": nc,
                         "WASH": wash.astype(float).where(ok), "THRUST": pd.Series(thrust, index=idx).astype(float).where(ok),
                         "TERM": term, "DNUP": dnup})
