"""Market ダッシュボードの計算（GUI 非依存。Rust 版のサーバーと Python 版で共用）"""
from __future__ import annotations

import numpy as np
import pandas as pd

from . import indicators as ind

INDICES = ["SPY", "QQQ", "^IXIC", "IWM", "DIA"]
LABELS = {"^IXIC": "NASDAQ"}          # 表示名（Yahoo のシンボルが分かりにくいもの）


def index_row(df: pd.DataFrame, stalling: bool = True) -> dict:
    c = df["Close"]
    e21, s50, s200 = ind.ema(c, 21).iloc[-1], ind.sma(c, 50).iloc[-1], ind.sma(c, 200).iloc[-1]
    last = c.iloc[-1]
    return {"close": last, "chg": (last / c.iloc[-2] - 1) * 100 if len(c) > 1 else np.nan,
            "e21": last > e21, "s50": last > s50, "s200": last > s200,
            "d50": (last / s50 - 1) * 100 if s50 == s50 else np.nan,
            "s50_up": s50 > ind.sma(c, 50).iloc[-6] if len(c) > 60 else None,
            "dd": int(ind.distribution_days(df, stalling=stalling)[0].iloc[-1]) if "Volume" in df else None}
