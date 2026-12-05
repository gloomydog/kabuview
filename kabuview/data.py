"""価格データ取得（yfinance）・足の再集計・FRED NFCI・デモ用合成データ"""
from __future__ import annotations

import io
import re
import threading
import time
import zlib
from pathlib import Path

import numpy as np
import pandas as pd
import requests

TIMEFRAMES = {
    "5m":  dict(interval="5m",  period="60d"),
    "15m": dict(interval="15m", period="60d"),
    "30m": dict(interval="30m", period="60d"),
    "1h":  dict(interval="60m", period="730d"),
    "4h":  dict(interval="60m", period="730d", group=4),
    "1D":  dict(interval="1d",  period="10y"),
    "1W":  dict(interval="1wk", period="max"),
    "1M":  dict(interval="1mo", period="max"),
    "1Q":  dict(interval="1mo", period="max", rule="QS"),
    "1Y":  dict(interval="1mo", period="max", rule="YS"),
}
INTRADAY = {"5m", "15m", "30m", "1h", "4h"}
AGG = {"Open": "first", "High": "max", "Low": "min", "Close": "last", "Volume": "sum"}
UA = {"User-Agent": "Mozilla/5.0 (X11; Linux x86_64)"}


def naive(idx: pd.DatetimeIndex) -> pd.DatetimeIndex:
    idx = pd.DatetimeIndex(idx)
    return idx.tz_localize(None) if idx.tz is not None else idx


def _clean(df: pd.DataFrame) -> pd.DataFrame:
    if isinstance(df.columns, pd.MultiIndex):
        df.columns = df.columns.get_level_values(0)
    df = df[["Open", "High", "Low", "Close", "Volume"]].copy()
    df = df.dropna(subset=["Open", "High", "Low", "Close"])
    df.index = naive(df.index)
    df = df[~df.index.duplicated(keep="last")].sort_index()
    df["Volume"] = df["Volume"].fillna(0)
    return df


def _group_intraday(df: pd.DataFrame, n: int) -> pd.DataFrame:
    """1時間足を日ごとに n 本ずつまとめる（米国株なら 9:30-13:30 / 13:30-16:00）"""
    day = df.index.normalize()
    k = df.groupby(day).cumcount() // n
    tmp = df.assign(_ts=df.index)
    out = tmp.groupby([day, k.values]).agg({**AGG, "_ts": "first"})
    out = out.set_index("_ts")
    out.index.name = None
    return out


def _bar_from_intraday(seg: pd.DataFrame) -> dict | None:
    seg = seg.dropna(subset=["Close"])
    if seg.empty:
        return None
    return {"Open": float(seg["Open"].dropna().iloc[0]) if seg["Open"].notna().any() else float(seg["Close"].iloc[0]),
            "High": float(seg["High"].max()), "Low": float(seg["Low"].min()),
            "Close": float(seg["Close"].iloc[-1]), "Volume": float(seg["Volume"].fillna(0).sum())}


def _repair_daily_tail(raw: pd.DataFrame, symbol: str) -> pd.DataFrame:
    """Yahoo が最新日の日足を NaN で返すことがある → 同日の5分足から日足を組み立てて埋める。
    raw は Ticker.history の結果（取引所タイムゾーン付き）。"""
    import yfinance as yf

    if raw.empty or not raw["Close"].tail(3).isna().any():
        return raw
    raw = raw.copy()
    bad = raw.index[raw["Close"].isna()][-3:]
    try:
        intr = yf.Ticker(symbol).history(period="5d", interval="5m", auto_adjust=True, prepost=False)
    except Exception:
        intr = pd.DataFrame()
    for ts in bad:
        bar = None
        if not intr.empty:
            seg = intr[intr.index.date == ts.date()]
            bar = _bar_from_intraday(seg)
        if bar is None and ts == raw.index[-1]:
            try:   # 最後の手段: 当日の気配情報
                fi = yf.Ticker(symbol).fast_info
                bar = {"Open": fi["open"], "High": fi["dayHigh"], "Low": fi["dayLow"],
                       "Close": fi["lastPrice"], "Volume": fi.get("lastVolume") or 0}
            except Exception:
                bar = None
        if bar:
            for k, v in bar.items():
                raw.loc[ts, k] = v
    return raw


def _refresh_last_periods(df: pd.DataFrame, daily: pd.DataFrame, n: int = 2) -> pd.DataFrame:
    """週足・月足の直近 n 本を（補修済みの）日足から組み立て直す"""
    if df.empty or daily.empty:
        return df
    df = df.copy()
    starts = list(df.index[-n:])
    for k, st in enumerate(starts):
        en = starts[k + 1] if k + 1 < len(starts) else pd.Timestamp.max
        seg = daily[(daily.index >= st) & (daily.index < en)]
        if not seg.empty:
            df.loc[st, ["Open", "High", "Low", "Close", "Volume"]] = [
                seg["Open"].iloc[0], seg["High"].max(), seg["Low"].min(), seg["Close"].iloc[-1], seg["Volume"].sum()]
    return df


PRICE_DIR = Path.home() / ".cache" / "kabuview" / "prices"
BASE_INTERVAL = {"5m": "5m", "15m": "15m", "30m": "30m", "1h": "60m", "4h": "60m"}       # それ以外は日足から組み立て
FULL_PERIOD = {"5m": "60d", "15m": "60d", "30m": "60d", "60m": "730d", "1d": "max"}
RESAMPLE = {"1W": dict(rule="W-MON", label="left", closed="left"), "1M": dict(rule="MS"),
            "1Q": dict(rule="QS"), "1Y": dict(rule="YS")}
KEEP_DAYS = {"5m": 365, "15m": 730, "30m": 1095, "60m": 1825}   # 日中足キャッシュの保持期間
UNUSED_DAYS = 120                                                  # これより長く開いていない銘柄のキャッシュは削除
_locks: dict[str, threading.Lock] = {}
_locks_guard = threading.Lock()


def _cache_file(symbol: str, interval: str, prepost: bool = False) -> Path:
    x = "_ext" if prepost else ""
    return PRICE_DIR / f"{re.sub(r'[^A-Za-z0-9.=^-]+', '_', symbol.upper())}_{interval}{x}.pkl"


def _history(symbol: str, interval: str, prepost: bool = False, **kw) -> pd.DataFrame:
    import yfinance as yf
    raw = yf.Ticker(symbol).history(interval=interval, auto_adjust=True, prepost=prepost, **kw)
    if raw is None or raw.empty:
        return pd.DataFrame(columns=["Open", "High", "Low", "Close", "Volume"])
    if interval == "1d":
        raw = _repair_daily_tail(raw, symbol)
    return _clean(raw)


STALE: dict[tuple[str, str], str] = {}      # (銘柄, 足) → 最新化できなかった理由


def _history_retry(symbol: str, interval: str, **kw) -> pd.DataFrame:  # kw に prepost も渡せる
    """レート制限（429）なら少し待って1回だけ再試行"""
    try:
        return _history(symbol, interval, **kw)
    except Exception as e:
        if "rate" in str(e).lower() or "429" in str(e) or "too many" in str(e).lower():
            time.sleep(3)
            return _history(symbol, interval, **kw)
        raise


def _behind(df: pd.DataFrame, symbol: str, interval: str) -> str | None:
    """米国銘柄の日足が直近の引けより古ければ理由を返す（祝日は考慮しない）"""
    if interval != "1d" or df.empty or "." in symbol:
        return None
    try:
        from .breadth import last_session_close
        want = last_session_close().tz_convert("America/New_York").normalize().tz_localize(None)
    except Exception:
        return None
    last = pd.Timestamp(df.index[-1]).normalize()
    return f"latest bar {last:%Y-%m-%d}, expected {want:%Y-%m-%d}" if last < want else None


def load_base(symbol: str, interval: str, force: bool = False, min_age: float = 60,
              prepost: bool = False) -> pd.DataFrame:
    prepost = prepost and interval != "1d"
    df = _load_base(symbol, interval, force, min_age, prepost)
    note = STALE.get((symbol, interval, prepost)) or _behind(df, symbol, interval)
    df.attrs["stale"] = note
    return df


def _load_base(symbol: str, interval: str, force: bool = False, min_age: float = 60,
               prepost: bool = False) -> pd.DataFrame:
    """(銘柄, 足) の価格をディスクキャッシュから読み、差分だけ Yahoo から取って追記する。
    保存先 ~/.cache/kabuview/prices/<銘柄>_<足>.pkl（配当・分割調整済み）。
    重なり部分の終値が 0.1% 超ずれたら（分割・配当で過去値が再調整された）全期間を取り直す。
    日中足は Yahoo の取得上限（5m/15m/30m = 60日、1h = 2年）を超えて履歴が貯まっていく。"""
    f = _cache_file(symbol, interval, prepost)
    key = (symbol, interval, prepost)
    with _locks_guard:
        lock = _locks.setdefault(str(f), threading.Lock())
    with lock:
        old, fetched = None, 0.0
        if f.exists() and not force:
            try:
                d = pd.read_pickle(f)
                old, fetched = d["df"], float(d["fetched"])
            except Exception:
                old = None
        if old is not None and len(old) and time.time() - fetched < min_age:
            return old
        df = None
        if old is not None and len(old):
            back = pd.Timedelta(days=7 if interval == "1d" else 3)
            try:
                new = _history_retry(symbol, interval, prepost=prepost,
                                     start=(old.index[-1] - back).strftime("%Y-%m-%d"))
            except Exception as e:
                STALE[key] = f"update failed: {e}"
                return old             # オフライン・DNS 失敗・レート制限など → 保存済みデータで表示
            if new.empty:
                df = old
            else:
                ov = old.index.intersection(new.index)
                ok = len(ov) > 0
                if ok:
                    ratio = float(np.nanmedian((new.loc[ov, "Close"] / old.loc[ov, "Close"]).to_numpy()))
                    if abs(ratio - 1) < 1e-3:
                        df = pd.concat([old[old.index < new.index[0]], new])
                    elif interval in KEEP_DAYS and np.isfinite(ratio) and ratio > 0:
                        # 日中足で株式分割・併合など → 取り直すと Yahoo の上限（60日など）まで履歴が縮むので、
                        # 保存済みの古い足を同じ比率で補正してつなぐ（価格 × ratio、出来高 ÷ ratio）
                        adj = old[old.index < new.index[0]].copy()
                        for c in ("Open", "High", "Low", "Close"):
                            if c in adj:
                                adj[c] = adj[c] * ratio
                        if "Volume" in adj:
                            adj["Volume"] = adj["Volume"] / ratio
                        df = pd.concat([adj, new])
        if df is None:
            try:
                df = _history_retry(symbol, interval, prepost=prepost, period=FULL_PERIOD[interval])
            except Exception as e:
                if old is not None and len(old):
                    STALE[key] = f"update failed: {e}"
                    return old
                raise
            if df.empty:
                if old is not None and len(old):
                    return old
                raise ValueError(f"{symbol}: no data (check the network / symbol)")
        STALE.pop(key, None)
        keep = KEEP_DAYS.get(interval)
        if keep and len(df):                 # 日中足は古すぎる分を捨てる（ファイルが増え続けないように）
            df = df[df.index >= df.index[-1] - pd.Timedelta(days=keep)]
        PRICE_DIR.mkdir(parents=True, exist_ok=True)
        tmp = f.with_suffix(".tmp")
        pd.to_pickle({"df": df, "fetched": time.time()}, tmp)
        tmp.replace(f)
        return df


def _group_4h_ext(df: pd.DataFrame) -> pd.DataFrame:
    """時間外を含む1時間足 → 4時間足（4:00 / 8:00 / 12:00 / 16:00 始まり、米国東部時間）"""
    mins = df.index.hour * 60 + df.index.minute
    key = df.index.normalize() + pd.to_timedelta(((mins - 240) // 240) * 240 + 240, unit="m")
    tmp = df.assign(_ts=df.index)
    out = tmp.groupby(key).agg({**AGG, "_ts": "first"}).set_index("_ts")
    out.index.name = None
    return out


def prune_price_cache() -> int:
    """長く使っていない銘柄の価格キャッシュを消す。消したファイル数を返す"""
    n = 0
    if not PRICE_DIR.exists():
        return 0
    cut = time.time() - UNUSED_DAYS * 86400
    for f in PRICE_DIR.glob("*.pkl"):
        try:
            if f.stat().st_mtime < cut:
                f.unlink()
                n += 1
        except OSError:
            pass
    return n


def from_base(base: pd.DataFrame, tf: str, prepost: bool = False) -> pd.DataFrame:
    if tf == "4h":
        return _group_4h_ext(base) if prepost else _group_intraday(base, 4)
    if tf in RESAMPLE:
        r = RESAMPLE[tf]
        return base.resample(r["rule"], **{k: v for k, v in r.items() if k != "rule"}).agg(AGG).dropna(subset=["Close"])
    return base


def fetch_prices(symbol: str, tf: str, force: bool = False, prepost: bool = False) -> pd.DataFrame:
    """prepost=True で日中足にプレ・アフターマーケットを含める（日足以上は常に通常取引のみ）"""
    interval = BASE_INTERVAL.get(tf, "1d")
    prepost = prepost and tf in INTRADAY
    base = load_base(symbol, interval, force=force, prepost=prepost)
    out = from_base(base, tf, prepost)
    out.attrs["stale"] = base.attrs.get("stale")
    return out


def cached_prices(symbol: str, tf: str, prepost: bool = False) -> pd.DataFrame | None:
    """ディスクに保存済みの価格だけを返す（ネットワークに出ない）。無い・新しい（そのまま使える）なら None。
    起動直後などに先に描くためのもの。最新化は fetch_prices を裏で呼ぶ"""
    interval = BASE_INTERVAL.get(tf, "1d")
    prepost = prepost and tf in INTRADAY
    f = _cache_file(symbol, interval, prepost)
    try:
        d = pd.read_pickle(f)
        base, fetched = d["df"], float(d["fetched"])
    except Exception:
        return None
    if base is None or not len(base) or time.time() - fetched < 60:
        return None                 # 新しければ fetch_prices がネットワークに出ずに返す
    out = from_base(base, tf, prepost)
    out.attrs["stale"] = None
    return out


def repair_download_tail(d: pd.DataFrame, tickers: list[str], tz: str = "America/New_York") -> pd.DataFrame:
    """yf.download（複数銘柄・日足）の最新日が NaN の銘柄を、1時間足から組み立てて埋める（Breadth 用）"""
    import yfinance as yf

    if d is None or d.empty or "Close" not in d:
        return d
    close = d["Close"] if isinstance(d["Close"], pd.DataFrame) else d["Close"].to_frame(tickers[0])
    last = d.index[-1]
    miss = [c for c in close.columns if pd.isna(close[c].iloc[-1])]
    if not miss:
        return d
    try:
        intr = yf.download(miss, period="5d", interval="60m", auto_adjust=False, actions=False,
                           progress=False, threads=True, group_by="column", prepost=False)
    except Exception:
        return d
    if intr is None or intr.empty:
        return d
    idx = intr.index
    idx = idx.tz_convert(tz) if idx.tz is not None else idx
    day_mask = np.asarray(idx.date == pd.Timestamp(last).date())
    if not day_mask.any():
        return d
    seg = intr[day_mask]
    d = d.copy()
    for field, how in (("Open", "first"), ("High", "max"), ("Low", "min"), ("Close", "last"), ("Volume", "sum")):
        if field not in seg or field not in d:
            continue
        x = seg[field]
        if isinstance(x, pd.Series):
            x = x.to_frame(miss[0])
        agg = {"first": lambda f: f.apply(lambda c: c.dropna().iloc[0] if c.notna().any() else np.nan),
               "max": lambda f: f.max(), "min": lambda f: f.min(),
               "last": lambda f: f.apply(lambda c: c.dropna().iloc[-1] if c.notna().any() else np.nan),
               "sum": lambda f: f.sum(min_count=1)}[how](x)
        for tkr, val in agg.items():
            if (field, tkr) in d.columns and pd.isna(d.loc[last, (field, tkr)]) and pd.notna(val):
                d.loc[last, (field, tkr)] = val
    return d


def fetch_quotes(symbols: list[str]) -> dict[str, tuple[float, float]]:
    """ウォッチリスト用: {銘柄: (最新値, 前日比%)}。最新日の日足が NaN の銘柄は5分足から補う"""
    import yfinance as yf
    if not symbols:
        return {}
    df = yf.download(symbols, period="5d", interval="1d", auto_adjust=False, actions=False,
                     progress=False, threads=True, group_by="column")
    if df is None or df.empty:
        return {}
    close = df["Close"]
    if isinstance(close, pd.Series):
        close = close.to_frame(symbols[0])
    out = {}
    for sym in close.columns:
        c = close[sym]
        if len(c) and pd.isna(c.iloc[-1]):
            try:
                intr = yf.Ticker(str(sym)).history(period="1d", interval="5m", prepost=False)
                if not intr.empty and intr.index[-1].date() == pd.Timestamp(c.index[-1]).date():
                    c = c.copy()
                    c.iloc[-1] = float(intr["Close"].dropna().iloc[-1])
            except Exception:
                pass
        c = c.dropna()
        if len(c) >= 2:
            out[str(sym)] = (float(c.iloc[-1]), float((c.iloc[-1] / c.iloc[-2] - 1) * 100))
        elif len(c) == 1:
            out[str(sym)] = (float(c.iloc[-1]), float("nan"))
    return out


def synthetic_quotes(symbols: list[str]) -> dict[str, tuple[float, float]]:
    out = {}
    for s in symbols:
        df = synthetic_prices(s, "1D")
        c = df["Close"]
        out[s] = (float(c.iloc[-1]), float((c.iloc[-1] / c.iloc[-2] - 1) * 100))
    return out


NFCI_SOURCES = [
    ("FRED", "https://fred.stlouisfed.org/graph/fredgraph.csv?id=NFCI"),
    ("FRED(txt)", "https://fred.stlouisfed.org/data/NFCI.txt"),
    ("Chicago Fed", "https://www.chicagofed.org/-/media/publications/nfci/nfci-data-series-csv.csv"),
]
NFCI_STALE_DAYS = 16     # 週次・公表ラグ約5日。これより古い最新値は「更新が止まったデータ」とみなす


def _http_get(url: str, timeout: int = 20):
    """ブラウザ相当の TLS で取得（FRED は素の requests を弾くことがある）。失敗時は requests。"""
    try:
        from curl_cffi import requests as creq
        r = creq.get(url, impersonate="chrome", timeout=timeout)
        r.raise_for_status()
        return r
    except Exception:
        r = requests.get(url, headers=UA, timeout=timeout)
        r.raise_for_status()
        return r


def _stale(s: pd.Series) -> bool:
    return (pd.Timestamp.now() - s.index[-1]).days > NFCI_STALE_DAYS


def _parse_nfci_csv(text: str) -> pd.Series:
    if text.lstrip().startswith("<"):
        raise ValueError("got HTML instead of CSV (likely blocked)")
    if "observation_date" not in text[:200].lower() and "DATE" in text and "VALUE" in text:
        # FRED の .txt 形式: 説明ヘッダの後に "DATE  VALUE" 表
        body = text[text.index("DATE"):]
        df = pd.read_csv(io.StringIO(body), sep=r"\s+")
        text = df.to_csv(index=False)
    df = pd.read_csv(io.StringIO(text))
    cols = {c.strip().lower(): c for c in df.columns}
    dcol = next((cols[k] for k in cols if "date" in k or "week" in k), df.columns[0])
    vcol = cols.get("nfci") or cols.get("value") or df.columns[1]
    s = pd.Series(pd.to_numeric(df[vcol], errors="coerce").values,
                  index=pd.to_datetime(df[dcol], errors="coerce"), name="NFCI")
    s = s[s.index.notna()].dropna().sort_index()
    s = s[~s.index.duplicated(keep="last")]
    if len(s) < 50:
        raise ValueError("too few rows")
    return s


def fetch_nfci(api_key: str = "", cache_dir=None) -> tuple[pd.Series, str]:
    """Chicago Fed NFCI（週次）。FRED API(キー指定時) → FRED → Chicago Fed の順に試す。
    最新値が古すぎる取得元は飛ばし、新しいデータが取れたらディスクにキャッシュ。
    戻り値: (系列, 取得元の説明)"""
    from pathlib import Path
    cache = Path(cache_dir or Path.home() / ".cache" / "kabuview") / "nfci.csv"
    cached = None
    if cache.exists():
        try:
            cached = _parse_nfci_csv(cache.read_text())
            fresh_file = (pd.Timestamp.now().timestamp() - cache.stat().st_mtime) < 12 * 3600
            if fresh_file and not _stale(cached):
                return cached, "cache"
        except Exception:
            cached = None
    errors, best = [], None
    sources = list(NFCI_SOURCES)
    if api_key:
        sources.insert(0, ("FRED API", "https://api.stlouisfed.org/fred/series/observations"
                                       f"?series_id=NFCI&file_type=json&api_key={api_key}"))
    for name, url in sources:
        try:
            r = _http_get(url)
            if name == "FRED API":
                obs = r.json()["observations"]
                text = "date,NFCI\n" + "\n".join(f"{o['date']},{o['value']}" for o in obs)
            else:
                text = r.text
            s = _parse_nfci_csv(text)
        except Exception as e:
            errors.append(f"{name}: {str(e)[:120]}")
            continue
        if best is None or s.index[-1] > best[0].index[-1]:
            best = (s, name)
        if not _stale(s):
            break
        errors.append(f"{name}: stale (latest {s.index[-1]:%Y-%m-%d})")
    if cached is not None and (best is None or cached.index[-1] > best[0].index[-1]):
        best = (cached, "cache")
    if best is None:
        raise RuntimeError(" / ".join(errors))
    s, name = best
    if name != "cache":
        cache.parent.mkdir(parents=True, exist_ok=True)
        pd.DataFrame({"date": s.index.strftime("%Y-%m-%d"), "NFCI": s.values}).to_csv(cache, index=False)
    note = name
    if _stale(s):
        note += f" (⚠ stale, latest {s.index[-1]:%Y-%m-%d}: " + " / ".join(errors) + ")"
    return s, note


class BarAligner:
    """日次/週次系列を各バーの「バー終了時点での最新値」に揃える（align_to_bars と同じ）。
    バー側の計算（各バーの終了・開始時刻）を一度だけ済ませ、同じチャートに揃える多数の系列で使い回す"""
    __slots__ = ("n", "ends", "start")

    def __init__(self, bars: pd.DatetimeIndex, intraday: bool):
        self.n = len(bars)
        if not self.n:
            self.ends = self.start = None
        elif intraday:
            norm = bars.normalize()
            self.ends = (norm + pd.Timedelta(days=1) - pd.Timedelta(1, "ns")).values
            self.start = norm.values
        else:
            nxt = bars[1:].append(pd.DatetimeIndex([pd.Timestamp.now() + pd.Timedelta(days=1)]))
            self.ends = (nxt - pd.Timedelta(1, "ns")).values
            self.start = bars.values

    def __call__(self, s: pd.Series | None, max_age_days: float | None = None) -> np.ndarray | None:
        """max_age_days を指定すると、それより古い値は引き延ばさず NaN にする（データ切れを横線で隠さない）"""
        if s is None or len(s) == 0 or self.n == 0:
            return None
        if s.index.is_monotonic_increasing:      # 普通はこちら: pandas の dropna / sort_index を通さず numpy で
            vals = s.to_numpy()
            keep = pd.notna(vals)
            idx = s.index.values[keep]
            vals = vals[keep]
        else:
            s = s.dropna().sort_index()
            idx, vals = s.index.values, s.values
        if len(vals) == 0:
            return np.full(self.n, np.nan)
        pos = np.searchsorted(idx, self.ends, side="right") - 1
        pc = np.clip(pos, 0, None)
        out = np.where(pos >= 0, vals[pc], np.nan).astype(float)
        if max_age_days is not None:
            # バー開始時点で既に max_age より古い値しかない場合だけ消す（月足等の長いバーは開始時点で判定）
            age = (self.start - idx[pc]) / np.timedelta64(1, "D")
            out[age > max_age_days] = np.nan
        return out


def align_to_bars(s: pd.Series | None, bars: pd.DatetimeIndex, intraday: bool,
                  max_age_days: float | None = None) -> np.ndarray | None:
    """日次/週次系列を各バーの「バー終了時点での最新値」に揃える。
    max_age_days を指定すると、それより古い値は引き延ばさず NaN にする（データ切れを横線で隠さない）。
    同じバーに何本も揃えるときは BarAligner を作って使い回す方が速い"""
    if s is None or len(s) == 0 or len(bars) == 0:
        return None
    return BarAligner(bars, intraday)(s, max_age_days)


# ---------------------------------------------------------------- demo data
_DEMO_FREQ = {"5m": "5min", "15m": "15min", "30m": "30min", "1h": "h", "4h": "4h", "1D": "B",
              "1W": "W-MON", "1M": "MS", "1Q": "QS", "1Y": "YS"}


def synthetic_prices(symbol: str, tf: str) -> pd.DataFrame:
    n = {"1Y": 30, "1Q": 100, "1M": 300}.get(tf, 800)
    rng = np.random.default_rng(zlib.crc32(f"{symbol}{tf}".encode()))
    idx = pd.date_range(end="2026-11-17", periods=n, freq=_DEMO_FREQ[tf])
    vol = 0.02 if tf not in INTRADAY else 0.006
    r = rng.normal(0.0008, vol, n)
    c = 100 * np.exp(np.cumsum(r))
    o = np.r_[c[0], c[:-1]] * (1 + rng.normal(0, vol / 4, n))
    h = np.maximum(o, c) * (1 + np.abs(rng.normal(0, vol / 2, n)))
    l = np.minimum(o, c) * (1 - np.abs(rng.normal(0, vol / 2, n)))
    v = rng.lognormal(15, 0.4, n)
    return pd.DataFrame({"Open": o, "High": h, "Low": l, "Close": c, "Volume": v}, index=idx)


def synthetic_counts(exchange: str) -> pd.DataFrame:
    """breadth.compute_counts と同じ列を持つ合成データ"""
    idx = pd.bdate_range(end="2026-11-17", periods=1000)
    rng = np.random.default_rng(zlib.crc32(exchange.encode()))
    scale = {"NASDAQ": 1.0, "NYSE": 0.7, "AMEX": 0.1}.get(exchange, 0.3)
    regime = np.zeros(len(idx))
    for i in range(1, len(idx)):
        regime[i] = 0.97 * regime[i - 1] + rng.normal(0, 12)
    out = {"ADV": np.round((1700 + regime * 8 + rng.normal(0, 400, len(idx))) * scale),
           "DEC": np.round((1600 - regime * 8 + rng.normal(0, 400, len(idx))) * scale)}
    for L, k in ((21, 4.0), (63, 2.5), (126, 1.6), (252, 1.0)):
        out[f"NH_{L}"] = np.round(np.clip(60 + regime * 2 + rng.normal(0, 25, len(idx)), 0, None) * k * scale)
        out[f"NL_{L}"] = np.round(np.clip(45 - regime * 2 + rng.normal(0, 25, len(idx)), 0, None) * k * scale)
    out["ELIGIBLE"] = np.round(np.full(len(idx), 3300 * scale))
    return pd.DataFrame(out, index=idx).astype(float)


def synthetic_raw(exchange: str, n_syms: int = 400) -> dict:
    """breadth.prepare() に渡せる合成の日足（デモ用）"""
    idx = pd.bdate_range(end="2026-11-17", periods=800)
    rng = np.random.default_rng(zlib.crc32(("raw" + exchange).encode()))
    drift = rng.normal(0.0003, 0.001, n_syms)
    c = pd.DataFrame(np.exp(np.cumsum(rng.normal(drift, 0.025, (len(idx), n_syms)), axis=0))
                     * rng.uniform(3, 200, n_syms), index=idx, columns=[f"{exchange[:2]}{i}" for i in range(n_syms)])
    vol = pd.DataFrame(rng.lognormal(13, 0.5, c.shape), index=idx, columns=c.columns)
    return {"Close": c, "High": c * 1.01, "Low": c * 0.99, "Volume": vol, "names": {},
            "updated": pd.Timestamp.now().normalize()}


def synthetic_nfci() -> pd.Series:
    idx = pd.date_range(end="2026-11-17", periods=600, freq="W-FRI")
    rng = np.random.default_rng(2)
    return pd.Series(-0.45 + np.cumsum(rng.normal(0, 0.02, len(idx))) * 0.3, index=idx)
