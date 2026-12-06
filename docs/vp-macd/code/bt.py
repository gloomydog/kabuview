"""VP-MACD 系の式・パラメータ探索用バックテスト（ロングのみ、シグナル翌日寄りで約定、片道 4bp）

実行の順番（リポジトリのルートで、作業用フォルダを cwd にして）:
    mkdir -p /tmp/vpm && cd /tmp/vpm
    <repo>/.venv/bin/python <repo>/docs/vp-macd/code/grid.py       # data.pkl, grid.pkl
    <repo>/.venv/bin/python <repo>/docs/vp-macd/code/analysis.py   # results.json, equity.json, pstar_spy.csv
    python -m venv v && v/bin/pip install matplotlib pandas
    v/bin/python <repo>/docs/vp-macd/code/figs.py ja <repo>/docs/vp-macd/fig_ja   # 図（en も同様）
"""
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[3]))   # リポジトリのルート（kabuview を読むため）
import numpy as np, pandas as pd

COST = 4e-4
SYMS = ("SPY", "QQQ", "DIA", "IWM")
PERIODS = {"pre 2005-17": ("2005-01-01", "2018-01-01"), "train 2018-22": ("2018-01-01", "2023-01-01"),
           "test 2023-26/2": ("2023-01-01", "2026-03-01")}

def load():
    from kabuview import server as S
    srv = S.Server(demo=False)
    return {s: srv.prices(s, "1D").loc["2003":"2026-02"] for s in SYMS}

def ewm(x, n):
    return x.ewm(span=n, adjust=False, min_periods=1).mean()

def pstar(df, variant, N, M, lag):
    o, h, l, c, v = (df[k] for k in ("Open", "High", "Low", "Close", "Volume"))
    rng = h - l
    r = ((c - o) / rng).where(rng > 0, 0.0)
    sd = rng.rolling(M).std(ddof=0) / c
    if variant == "close":        x = c                     # 普通の MACD（N=1 のとき）
    elif variant == "vwma":       x = c                     # 出来高加重だけ
    elif variant == "written":    x = c * sd * r            # 論文の式そのまま
    elif variant == "p1sr":       x = c * (1 + sd * r)      # P(1 + σ r)、σ = STD(値幅)/C
    elif variant == "2c-o":       x = 2 * c - o             # P(1 + σ̂ r)、σ̂ = 値幅/C → 2C − O
    elif variant == "p1r":        x = c * (1 + sd * r * 10) # σ r を強めたもの（感度の確認用）
    else: raise ValueError(variant)
    if variant == "close" or N == 1:
        p = x
    else:
        p = (x * v).rolling(N).sum() / v.rolling(N).sum()
    return p.shift(1) if lag else p

def signals(p, lam, fast=12, slow=26, sig=9):
    line = (ewm(p, fast) - ewm(p, slow)).to_numpy()
    s = ewm(pd.Series(line), sig).to_numpy()
    n = len(line)
    a0, s0 = line[:-1], s[:-1]; a1, s1 = line[1:], s[1:]
    ok = np.isfinite(a0) & np.isfinite(a1) & np.isfinite(s0) & np.isfinite(s1)
    buy = ok & (a0 <= lam * s0) & (a1 > lam * s1)
    sell = ok & (a0 >= s0) & (a1 < s1)
    # 状態つき（ノーポジ時の買い、保有時の売り）。pos[t] = t 日の引け時点で保有を決めているか
    st = np.zeros(n, bool)
    ev = np.flatnonzero(buy | sell) + 1
    cur = False; last = 0
    for i in ev:
        st[last:i] = cur
        if not cur and buy[i - 1]: cur = True
        elif cur and sell[i - 1]: cur = False
        last = i
    st[last:] = cur
    return st

def daily_returns(df, st):
    """st[t] = t 日引けで決めた保有 → t+1 日の寄りで約定"""
    o, c = df["Open"].to_numpy(), df["Close"].to_numpy()
    held = np.r_[False, st[:-1]]          # t 日中に保有しているか（t の寄りから）
    prev = np.r_[False, held[:-1]]
    cc = np.r_[0.0, c[1:] / c[:-1] - 1]
    ret = np.zeros(len(c))
    both = held & prev; ent = held & ~prev; ex = ~held & prev
    ret[both] = cc[both]
    ret[ent] = c[ent] / o[ent] - 1 - COST
    oc = np.r_[0.0, o[1:] / c[:-1] - 1]
    ret[ex] = oc[ex] - COST
    return pd.Series(ret, index=df.index), held

def stats(ret, held, a, b):
    r = ret.loc[a:b]; h = pd.Series(held, index=ret.index).loc[a:b]
    if len(r) < 50: return None
    sd = r.std()
    eq = (1 + r).cumprod()
    yrs = len(r) / 252
    return {"sharpe": r.mean() / sd * np.sqrt(252) if sd > 0 else 0.0,
            "cagr": eq.iloc[-1] ** (1 / yrs) - 1, "mdd": (eq / eq.cummax() - 1).min(),
            "trades": int((h.astype(int).diff() == 1).sum()), "expo": h.mean()}

def bh(df, a, b):
    c = df["Close"]; r = c.pct_change().fillna(0)
    return stats(r, np.ones(len(r), bool), a, b)
