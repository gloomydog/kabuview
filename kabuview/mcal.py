"""米国株式市場（NYSE / NASDAQ）の取引日カレンダー。休場日と短縮取引（13:00 引け）をルールで計算する。

休場: New Year's Day、MLK Day、Presidents' Day、Good Friday、Memorial Day、Juneteenth（2022〜）、
      Independence Day、Labor Day、Thanksgiving、Christmas（土曜 → 金曜、日曜 → 月曜に振替。
      ただし元日が土曜のときは前年 12/31 を休みにしない）＋ 臨時休場（国葬・災害など）
短縮: 独立記念日の前日（7/4 が火〜金のとき）、感謝祭の翌日、クリスマスイブ（平日のとき）
"""
from __future__ import annotations

import datetime as dt
from functools import lru_cache

import pandas as pd

NY = "America/New_York"

# 臨時休場
SPECIAL_CLOSED = {
    dt.date(2001, 9, 11), dt.date(2001, 9, 12), dt.date(2001, 9, 13), dt.date(2001, 9, 14),
    dt.date(2004, 6, 11), dt.date(2007, 1, 2), dt.date(2012, 10, 29), dt.date(2012, 10, 30),
    dt.date(2018, 12, 5), dt.date(2025, 1, 9),
}


def _easter(y: int) -> dt.date:
    a, b, c = y % 19, y // 100, y % 100
    d, e = b // 4, b % 4
    f = (b + 8) // 25
    g = (b - f + 1) // 3
    h = (19 * a + b - d - g + 15) % 30
    i, k = c // 4, c % 4
    l_ = (32 + 2 * e + 2 * i - h - k) % 7
    m = (a + 11 * h + 22 * l_) // 451
    month = (h + l_ - 7 * m + 114) // 31
    day = (h + l_ - 7 * m + 114) % 31 + 1
    return dt.date(y, month, day)


def _nth_weekday(y: int, m: int, wd: int, n: int) -> dt.date:
    d = dt.date(y, m, 1)
    d += dt.timedelta(days=(wd - d.weekday()) % 7)
    return d + dt.timedelta(weeks=n - 1)


def _last_weekday(y: int, m: int, wd: int) -> dt.date:
    d = dt.date(y, m + 1, 1) - dt.timedelta(days=1) if m < 12 else dt.date(y, 12, 31)
    return d - dt.timedelta(days=(d.weekday() - wd) % 7)


def _observed(d: dt.date) -> dt.date:
    if d.weekday() == 5:
        return d - dt.timedelta(days=1)
    if d.weekday() == 6:
        return d + dt.timedelta(days=1)
    return d


@lru_cache(maxsize=None)
def holidays(y: int) -> frozenset:
    h = set()
    ny = dt.date(y, 1, 1)
    if ny.weekday() == 6:
        h.add(dt.date(y, 1, 2))
    elif ny.weekday() != 5:
        h.add(ny)
    if y >= 1998:
        h.add(_nth_weekday(y, 1, 0, 3))          # MLK
    h.add(_nth_weekday(y, 2, 0, 3))              # Presidents' Day
    h.add(_easter(y) - dt.timedelta(days=2))     # Good Friday
    h.add(_last_weekday(y, 5, 0))                # Memorial Day
    if y >= 2022:
        h.add(_observed(dt.date(y, 6, 19)))      # Juneteenth
    h.add(_observed(dt.date(y, 7, 4)))           # Independence Day
    h.add(_nth_weekday(y, 9, 0, 1))              # Labor Day
    h.add(_nth_weekday(y, 11, 3, 4))             # Thanksgiving
    h.add(_observed(dt.date(y, 12, 25)))         # Christmas
    h |= {d for d in SPECIAL_CLOSED if d.year == y}
    return frozenset(h)


def is_trading_day(d) -> bool:
    d = pd.Timestamp(d).date()
    return d.weekday() < 5 and d not in holidays(d.year)


@lru_cache(maxsize=None)
def early_closes(y: int) -> frozenset:
    e = set()
    j4 = dt.date(y, 7, 4)
    if 1 <= j4.weekday() <= 4:                   # 7/4 が火〜金 → 前日は 13:00 引け
        e.add(j4 - dt.timedelta(days=1))
    e.add(_nth_weekday(y, 11, 3, 4) + dt.timedelta(days=1))   # 感謝祭の翌日
    xe = dt.date(y, 12, 24)
    if xe.weekday() < 5 and xe not in holidays(y):
        e.add(xe)
    return frozenset(d for d in e if is_trading_day(d))


def close_time(d) -> dt.time:
    d = pd.Timestamp(d).date()
    return dt.time(13, 0) if d in early_closes(d.year) else dt.time(16, 0)


def session_close(d) -> pd.Timestamp:
    """その取引日の引け（米国東部時間、tz 付き）"""
    d = pd.Timestamp(d).date()
    return pd.Timestamp(dt.datetime.combine(d, close_time(d))).tz_localize(NY)


def session_open(d) -> pd.Timestamp:
    d = pd.Timestamp(d).date()
    return pd.Timestamp(dt.datetime.combine(d, dt.time(9, 30))).tz_localize(NY)


def previous_trading_day(d) -> dt.date:
    d = pd.Timestamp(d).date() - dt.timedelta(days=1)
    while not is_trading_day(d):
        d -= dt.timedelta(days=1)
    return d


def last_close(now: pd.Timestamp | None = None, grace_min: int = 20) -> pd.Timestamp:
    """直近に終わった取引日の引け + grace（データが揃うまでの余裕）。UTC"""
    now = (now or pd.Timestamp.now(tz="UTC")).tz_convert(NY)
    d = now.date()
    for _ in range(15):
        if is_trading_day(d):
            c = session_close(d) + pd.Timedelta(minutes=grace_min)
            if c <= now:
                return c.tz_convert("UTC")
        d -= dt.timedelta(days=1)
    raise RuntimeError("no trading day found")


def current_session(now: pd.Timestamp | None = None, grace_min: int = 20) -> tuple[dt.date, bool]:
    """(対象の取引日, 確定済みか)。取引時間中〜引け直後は (今日, False)、引け後は (今日, True)、
    寄り付き前・休場日は (直前の取引日, True)"""
    now = (now or pd.Timestamp.now(tz="UTC")).tz_convert(NY)
    d = now.date()
    if is_trading_day(d) and now >= session_open(d):
        return d, now >= session_close(d) + pd.Timedelta(minutes=grace_min)
    return previous_trading_day(d), True
