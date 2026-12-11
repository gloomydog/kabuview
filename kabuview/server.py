"""Rust 版 KabuView 用のデータサーバー（標準入出力で JSON を1行ずつやり取り）

    python -m kabuview.server [--demo]

要求 → 応答（同じ "id" を付けて返す。要求ごとにスレッドで処理するので順不同）
  {"id":1,"cmd":"chart","symbol":"QQQ","tf":"1D","ext":false}
      → {"id":1,"ok":true,"data":{"t":<int64 b64>,"o":..,"h":..,"l":..,"c":..,"v":<f64 b64>,
                                 "series":{"AD":..,"NET":..,"NH":..,"NL":..,"NFCI":..,"RS":..},
                                 "meta":{...}}}
  {"id":2,"cmd":"quotes","symbols":["SPY","QQQ"]}        → {"id":2,"ok":true,"data":{"SPY":[last,chg%],..}}
  {"id":5,"cmd":"watch_table","symbols":["SPY","NVDA"]}   → {"SPY":{"last":..,"chg":..,"rv20":..,"mcap":..},..}（一覧表の列。watch.py）
  {"id":3,"cmd":"breadth","force":false}                   → すぐ ok。読み込み完了で {"event":"breadth_ready"}
  {"id":4,"cmd":"refresh"}                                 → メモリ上のキャッシュを捨てる
通知: {"event":"status","msg":"..."}
配列は little-endian の float64 / int64 を base64 にしたもの（NaN をそのまま渡すため）。
時刻は取引所の現地時刻を UTC とみなした epoch 秒。
"""
from __future__ import annotations

import base64
import json
import sys
import threading
from collections import OrderedDict
import time
import traceback
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import pandas as pd

from . import breadth as BR
from . import data as D
from . import indicators as ind

from pathlib import Path  # noqa: E402

CONFIG_DIR = Path.home() / ".config" / "kabuview"
SETTINGS_FILE = CONFIG_DIR / "settings.json"          # Python 版と共通（Breadth の取引所・フィルター等）
DEFAULTS = {"exchanges": ["NASDAQ"], "nh_filters": {}, "nhnl_period": "52 WEEKS", "breadth_years": 3,
            "nhnl_streak": 3, "nhnl_hi_thr": 0, "nhnl_lo_thr": 0, "fred_api_key": "", "dd_stall": True}


from . import safeio as SIO

# 市場全体の Breadth を使うペイン（どれも表示しないなら Breadth の系列を揃えない）
BREADTH_PANES = ("ad", "nhnl", "mco", "mcs", "cumnhnl", "b4", "b4r", "pctma", "udv", "zbt", "lh", "fd", "cap")


class LRU(OrderedDict):
    """上限つきの辞書（古く使われていないものから捨てる）。スレッド間で使うのでロックつき"""

    def __init__(self, maxsize: int):
        super().__init__()
        self.maxsize = maxsize
        self._lk = threading.RLock()

    def get(self, k, default=None):
        with self._lk:
            if k in self:
                self.move_to_end(k)
                return super().__getitem__(k)
            return default

    def __getitem__(self, k):
        with self._lk:
            v = super().__getitem__(k)
            self.move_to_end(k)
            return v

    def __setitem__(self, k, v):
        with self._lk:
            super().__setitem__(k, v)
            self.move_to_end(k)
            while len(self) > self.maxsize:
                self.popitem(last=False)


def load_json(p, default):
    try:
        return json.loads(Path(p).read_text())
    except Exception:
        return default


_out_lock = threading.Lock()


def send(obj: dict):
    line = json.dumps(obj, separators=(",", ":"))
    with _out_lock:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()


def status(msg: str):
    send({"event": "status", "msg": msg})


def b64f(a) -> str:
    return base64.b64encode(np.ascontiguousarray(np.asarray(a, dtype="<f8")).tobytes()).decode()


def b64i(a) -> str:
    return base64.b64encode(np.ascontiguousarray(np.asarray(a, dtype="<i8")).tobytes()).decode()


class Server:
    def __init__(self, demo: bool = False):
        self.demo = demo
        self.cfg = {**DEFAULTS, **load_json(SETTINGS_FILE, {})}
        self.prep: dict = {}
        self.counts: dict = {}
        self.breadth_loading = False
        self.nfci = None
        self.rs_cache = LRU(256)            # 銘柄ごとの RS Rating
        self.rs_u: dict = {}                # 取引所の組み合わせ → 母集団の RS スコア（日付ごとに並べ替え済み。大きいので別に1つだけ）
        self.rs_u_lock = threading.Lock()   # 母集団を同時に2回作らない（数百 MB になることがある）
        self.br_cache = None                # (取引所, counts, 設定) → combine() の結果
        self.lock = threading.Lock()
        self.pool = ThreadPoolExecutor(max_workers=4)
        self.price_cache = LRU(64)          # (銘柄, 足, 時間外) → (取得時刻, DataFrame)
        self.groups_cache = None
        self.stock_cache = None             # (key, Groups 用の銘柄表)。Themes と共有
        self.themes_cache = None
        self.latest: dict = {}              # チャートの枠 → 最新の要求 id
        self.fund_pending: set = set()
        self.fwd_pending: set = set()
        self.vol_curve = None               # (日付, 出来高の時間帯別の割合)。ウォッチリストの RV 用
        self.info_tried: dict = {}          # 銘柄 → 時価総額・業種を Yahoo に取りに行った時刻
        self.sectors_tried = 0.0
        self.refreshing: set = set()        # 裏で最新化中の (銘柄, 足, 時間外)
        self.first_chart = threading.Event()  # 最初のチャートを返すまで Breadth の読み込みを待たせる

    # ------------------------------------------------------------ 価格
    def prices(self, sym: str, tf: str, ext: bool = False, todo: list | None = None) -> pd.DataFrame:
        """todo を渡すと、ディスクに古いデータがあればネットワークを待たずにそれを返し、
        最新化すべき key を todo に積む（呼び出し側が refresh_later で裏で取り直す）"""
        key = (sym, tf, ext)
        hit = self.price_cache.get(key)
        if hit and time.time() - hit[0] < (60 if tf in D.INTRADAY else 900):
            return hit[1]
        if todo is not None and not self.demo:
            df = D.cached_prices(sym, tf, prepost=ext)
            if df is not None:
                self.price_cache[key] = (time.time(), df)
                todo.append(key)
                return df
        df = D.synthetic_prices(sym, tf) if self.demo else D.fetch_prices(sym, tf, prepost=ext)
        self.price_cache[key] = (time.time(), df)
        return df

    def refresh_later(self, keys: list):
        """先に保存済みデータで返した価格を裏で取り直し、変わっていれば prices_updated を通知"""
        keys = list(dict.fromkeys(keys))
        if keys:
            self.pool.submit(self._safe, self._refresh, keys)

    def _refresh(self, keys: list):
        changed = set()
        for key in keys:
            with self.lock:
                if key in self.refreshing:
                    continue
                self.refreshing.add(key)
            try:
                sym, tf, ext = key
                old = self.price_cache.get(key)
                new = D.fetch_prices(sym, tf, prepost=ext)
                self.price_cache[key] = (time.time(), new)
                o = old[1] if old else None
                if (o is None or len(o) != len(new) or not o.tail(3).equals(new.tail(3))
                        or o.attrs.get("stale") != new.attrs.get("stale")):
                    changed.add(sym)
                    with self.rs_cache._lk:              # 古い日足で作った RS Rating は捨てる
                        for k in [k for k in self.rs_cache if k[0] == sym]:
                            self.rs_cache.pop(k, None)
            except Exception as e:
                status(f"{key[0]} {key[1]}: update failed ({e})")
            finally:
                with self.lock:
                    self.refreshing.discard(key)
        if changed:
            send({"event": "prices_updated", "symbols": sorted(changed)})

    # ------------------------------------------------------------ Breadth
    def exchanges(self) -> list[str]:
        return [e for e in self.cfg.get("exchanges", ["NASDAQ"]) if e in BR.EXCHANGES] or ["NASDAQ"]

    def load_breadth(self, mode: str = "auto"):
        """mode: auto = 直近の引け後に取得済みなら何もしない（= 1日1回）/ update = 今すぐ差分更新 / full = 全期間取り直し"""
        with self.lock:
            if self.breadth_loading:
                return
            self.breadth_loading = True
        changed = False
        try:
            filters = {**BR.DEFAULT_FILTERS, **self.cfg.get("nh_filters", {})}
            years = int(self.cfg.get("breadth_years", BR.DEFAULT_YEARS))
            for ex in self.exchanges():
                p = self.prep.get(ex)
                if mode == "auto" and p is not None and (self.demo or BR.is_fresh({"updated_at": p.get("updated_at")})):
                    continue
                try:
                    if self.demo:
                        prep = BR.prepare(D.synthetic_raw(ex))
                    else:
                        prep = BR.load_prepared(ex, status, force=mode == "full", years=years,
                                                incremental=mode == "update")
                    self.prep[ex] = prep
                    self.counts[ex] = BR.counts_from(prep, filters)
                    changed = True
                except Exception as e:
                    status(f"Breadth[{ex}] failed: {e}")
            if not self.demo:
                try:
                    from . import fundamentals as FU
                    FU.pcr_update()
                except Exception as e:
                    status(f"Put/Call snapshot failed: {e}")
                self.pool.submit(self._safe, self._forward_watchlists)
            if changed or self.nfci is None:
                self.rs_cache.clear()
                self.rs_u.clear()
                self.groups_cache = None
                self.stock_cache = None
                self.themes_cache = None
                try:
                    self.nfci = D.synthetic_nfci() if self.demo else D.fetch_nfci(self.cfg.get("fred_api_key", ""))[0]
                except Exception as e:
                    status(f"NFCI failed: {e}")
        finally:
            self.breadth_loading = False
        if changed or mode != "auto":
            send({"event": "breadth_ready"})
        else:
            send({"event": "breadth_fresh"})

    def rs_rating(self, sym: str, daily: pd.Series | None):
        sel = [ex for ex in self.exchanges() if ex in self.prep]
        if not sel or daily is None:
            return None
        key = (sym, tuple(sel))
        hit = self.rs_cache.get(key)
        if hit is None:
            hit = self.rs_cache[key] = BR.rs_rating(daily, self.rank_universe(tuple(sel)))
        return hit

    def rank_universe(self, sel: tuple):
        """RS Rating の母集団（並べ替え済み）。一度作れば銘柄ごとの Rating は二分探索だけ"""
        U = self.rs_u.get(sel)
        if U is None:
            with self.rs_u_lock:
                U = self.rs_u.get(sel)
                if U is None:
                    self.rs_u.clear()               # 前の組み合わせの母集団は捨てる（メモリ節約）
                    U = self.rs_u[sel] = BR.rank_universe(
                        BR.rs_universe([self.prep[e] for e in sel], self.cfg.get("nh_filters")))
        return U

    # ------------------------------------------------------------ コマンド
    def idx_daily(self, todo: list | None = None) -> dict:
        """Distribution Days 用の指数日足（NASDAQ / SPY / QQQ）"""
        out = {}
        for s_, label in (("^IXIC", "NASDAQ"), ("SPY", "SPY"), ("QQQ", "QQQ")):
            try:
                out[label] = self.prices(s_, "1D", todo=todo)
            except Exception:
                pass
        return out

    def combined_breadth(self):
        sel = [ex for ex in self.exchanges() if ex in self.counts]
        if not sel:
            return None, sel
        c = self.cfg
        params = (c.get("nhnl_period", "52 WEEKS"), int(c.get("nhnl_streak", 3)),
                  float(c.get("nhnl_hi_thr", 0)), float(c.get("nhnl_lo_thr", 0)))
        counts = [self.counts[ex] for ex in sel]
        hit = self.br_cache
        # counts は読み込み・フィルター変更のたびに作り直されるので、同じオブジェクトなら結果も同じ
        if (hit is not None and hit[0] == tuple(sel) and hit[2] == params
                and len(hit[1]) == len(counts) and all(a is b for a, b in zip(hit[1], counts))):
            return hit[3], sel
        br = BR.combine(dict(zip(sel, counts)), *params)
        self.br_cache = (tuple(sel), counts, params, br)
        return br, sel

    @staticmethod
    def _regime(br, show, P, al) -> dict:
        """Fear × Damage・Capitulation → Thrust（日足の Breadth と VIX で計算してから各バーに揃える）。
        1回きりの出来事（投げ売り・反発の日）は累積回数で送り、バーごとの増え方で印を付ける
        （週足でも週の途中の出来事が消えない）"""
        from . import regime as RG

        def daily(sym):
            s = P(sym, "1D")["Close"]
            s.index = s.index.normalize()
            return s[~s.index.duplicated(keep="last")].sort_index()

        out = {}
        vix = daily("^VIX")
        if show.get("fd"):
            f = RG.fear_damage(vix, br["PCT50"])
            out["fd"] = {k: al(f[k]) for k in f.columns}
        if show.get("cap"):
            c = RG.capitulation_thrust(vix, daily("^VIX3M"), br["PCT20"], br["UPVOL"], br["DNVOL"], br["B4UP"])
            d = {k: al(c[k]) for k in ("NCOND", "TERM", "DNUP")}
            d["PCT20"] = al(br["PCT20"])
            for k in ("WASH", "THRUST"):
                d[k + "_CUM"] = al(c[k].fillna(0).cumsum().where(c[k].notna()))
            out["cap"] = d
        return out

    def cmd_chart(self, req):
        sym, tf, ext = req["symbol"].upper(), req.get("tf", "1D"), bool(req.get("ext"))
        cfg = req.get("cfg") or {}
        show = {"volume": True, "rs": True, "ad": True, "nhnl": True, "nfci": True, **(cfg.get("show") or {})}
        todo: list = []                           # 保存済みデータで先に返した価格（あとで裏で取り直す）
        try:
            return self._chart(req, sym, tf, ext, cfg, show, todo)
        finally:
            self.refresh_later(todo)

    def _chart(self, req, sym, tf, ext, cfg, show, todo):
        from . import spec
        from . import naaim as NAAIM
        P = lambda s_, tf_, ext_=False: self.prices(s_, tf_, ext_, todo=todo)
        df = P(sym, tf, ext)
        idx = df.index
        intraday = tf in D.INTRADAY
        aligner = D.BarAligner(idx, intraday)     # バー側の計算は1回だけ（Breadth だけで 30 本近く揃える）
        al = lambda s_, age=7: aligner(s_, max_age_days=age)
        x = {"ext_hours": ext}
        meta = {"stale": df.attrs.get("stale"), "symbol": sym, "tf": tf}
        try:
            adr = float(ind.adr_pct(df).iloc[-1])
            meta["adr"] = adr if np.isfinite(adr) else None
        except Exception:
            pass
        br, sel = self.combined_breadth()
        if br is not None and any(show.get(k, k in ("ad", "nhnl")) for k in BREADTH_PANES):
            x["breadth"] = {k: al(br[k]) for k in br.columns}
            x["universe"] = "+".join(sel)
            x["nhnl_period"] = self.cfg.get("nhnl_period", "52 WEEKS")
        if self.nfci is not None and len(self.nfci):
            x["nfci"] = al(self.nfci, 21)
            x["nfci_last"] = f"{self.nfci.index[-1]:%Y-%m-%d}"
        mode = cfg.get("rs_mode", "RS Rating")
        if show.get("rs", True):
            try:
                if mode == "RS Rating":
                    daily = df["Close"] if tf == "1D" else P(sym, "1D")["Close"]
                    r = self.rs_rating(sym, daily)
                    if r is not None:
                        x["rs_rating"] = al(r)
                        selp = [ex for ex in self.exchanges() if ex in self.prep]
                        U = self.rs_u.get(tuple(selp))
                        n_ = U.n_last() if U is not None else 0
                        x["rs_universe"] = f"{'+'.join(selp)}, {n_} stocks"
                else:
                    bench = (cfg.get("bench") or "SPY").upper()
                    if bench != sym:
                        b = P(bench, tf, ext)["Close"]
                        x["bench"] = b[~b.index.duplicated(keep="last")].sort_index().reindex(idx, method="ffill")
                        x["bench_name"] = bench
            except Exception as e:
                meta["rs_error"] = str(e)
        if show.get("dd"):
            st = bool(self.cfg.get("dd_stall", True))
            x["dd"] = {k: al(ind.distribution_days(v, stalling=st)[0]) for k, v in self.idx_daily(todo).items()}
        # 52週高安からの距離・3 Weeks Tight（日足から計算して各バーに）
        try:
            daily = df if tf == "1D" else (P(sym, "1D") if tf not in ("1M", "1Q", "1Y") else None)
        except Exception:
            daily = None
        if daily is not None and len(daily) > 30 and show.get("stats", True):
            hi = daily["High"].rolling(252, min_periods=200).max()
            lo = daily["Low"].rolling(252, min_periods=200).min()
            x["d52h"] = al((daily["Close"] / hi - 1) * 100, 10)
            x["d52l"] = al((daily["Close"] / lo - 1) * 100, 10)
        if daily is not None and tf in ("1D", "1W") and show.get("patterns", True):
            ds = ind.three_weeks_tight(daily)
            m = np.zeros(len(idx), bool)
            if len(ds):
                p_ = np.searchsorted(idx.values, ds.values, side="right") - 1
                m[p_[p_ >= 0]] = True
            x["twt"] = m
        if show.get("earn", True):
            x["fund"] = self.fund_summary(sym)
        if show.get("vix"):
            try:
                x["vix"] = al(P("^VIX", "1D")["Close"], 5)
                x["vix3m"] = al(P("^VIX3M", "1D")["Close"], 5)
            except Exception as e:
                meta["vix_error"] = str(e)
        if br is not None and (show.get("fd") or show.get("cap")):
            try:
                x.update(self._regime(br, show, P, al))
            except Exception as e:
                meta["regime_error"] = str(e)
        if show.get("pcr"):
            from . import fundamentals as FU
            pc = FU.pcr_demo() if self.demo else FU.pcr_load()
            if len(pc):
                x["pcr"] = {k: al(pc[k], 3) for k in pc.columns if pc[k].notna().any()}
        if show.get("pe"):
            self._pe(sym, tf, df, al, x, meta)
        if show.get("naaim"):
            try:
                na = D.synthetic_naaim() if self.demo and hasattr(D, "synthetic_naaim") else NAAIM.load(CONFIG_DIR)
                x["naaim"] = al(na, 14)
                x["naaim_ma"] = al(na.rolling(10, min_periods=10).mean(), 14)
                x["naaim_last"] = f"{na.index[-1]:%Y-%m-%d}"
            except Exception as e:
                meta["naaim_error"] = str(e)
        panes = spec.build(df, tf, sym, cfg, x)
        t = idx.values.astype("datetime64[s]").astype(np.int64)
        return {"t": b64i(t), **{k[0].lower(): b64f(df[k].to_numpy(float))
                                 for k in ("Open", "High", "Low", "Close", "Volume")},
                "panes": panes, "meta": meta}

    # ------------------------------------------------------------ Market / Screener
    def _forward_watchlists(self):
        """ウォッチリストの全銘柄の予想 EPS をその日の分だけ保存（Forward PE の履歴は自前で貯める）"""
        from . import valuation as VA
        wl = load_json(CONFIG_DIR / "watchlists.json", {})
        syms = [s_ for lst in (wl.get("lists") or {}).values() for s_ in lst]
        n = VA.update_many(syms, status)
        if n:
            status(f"Forward EPS saved for {n} symbols")

    def _pe(self, sym, tf, df, al, x, meta):
        """PE ペイン用: TTM（SEC）・後から見た Forward（SEC）・Forward（Yahoo 予想、毎日保存）"""
        from . import fundamentals as FU
        from . import valuation as VA
        close = df["Close"].to_numpy(float)
        d = None if self.demo else self.fund_raw(sym)
        if d and d.get("dividends"):              # チャートの株価は配当調整済みなので、PE には調整前の株価を使う
            try:
                daily = df if tf == "1D" else self.prices(sym, "1D")
                fac = al(VA.dividend_factor(daily["Close"], d["dividends"]))
                if fac is not None:
                    close = close / np.where(np.isfinite(fac) & (fac > 0), fac, 1.0)
            except Exception as e:
                meta["pe_error"] = str(e)
        steps = FU.pe_steps(d.get("sec_eps_pit") or []) if d else []
        if steps:
            for col, key in ((1, "pe_ttm"), (2, "pe_hind")):
                eps = al(VA.steps_series(steps, col), 200)   # 四半期ごとの階段。決算が途絶えたら半年強で切る
                x[key] = VA.pe(close, eps)
        if self.demo or sym.startswith("^") or "=" in sym:
            return
        fw = VA.load(sym)
        if len(fw):
            x["pe_fwd"] = VA.pe(close, al(fw["ntm_eps"], 10))
            x["pe_fwd_n"] = int(fw["ntm_eps"].notna().sum())
        from . import mcal
        key = (sym, mcal.current_session())      # 失敗・対象外（ETF など）でも同じ取引日・同じ状態では1回だけ
        with self.lock:
            if key in self.fwd_pending or not VA.needs_update(sym):
                return
            self.fwd_pending.add(key)

        def job():
            try:
                if VA.update(sym):
                    send({"event": "fund_ready", "symbol": sym})
            except Exception as e:
                status(f"{sym}: forward EPS failed ({e})")
        self.pool.submit(job)

    def fund_raw(self, sym: str):
        """決算・業績の生データ（キャッシュのみ。無ければ裏で取得して fund_ready を通知し None）"""
        from . import fundamentals as FU
        d = FU.cached(sym)
        if d is not None:
            return d
        if sym.startswith("^") or "=" in sym:
            return None
        with self.lock:
            if sym in self.fund_pending:
                return None
            self.fund_pending.add(sym)

        def job():
            try:
                FU.load(sym)
                send({"event": "fund_ready", "symbol": sym})
            except Exception as e:
                status(f"{sym}: earnings data failed ({e})")
            finally:
                self.fund_pending.discard(sym)
        self.pool.submit(job)
        return None

    def fund_summary(self, sym: str):
        """決算・業績（キャッシュのみ。無ければ裏で取得して fund_ready を通知）"""
        from . import fundamentals as FU
        if self.demo:
            return FU.summary(FU.demo(sym), pd.Timestamp("2026-11-18"))
        d = self.fund_raw(sym)
        return FU.summary(d) if d is not None else None

    def cmd_market(self, req):
        from .market import INDICES, LABELS, index_row
        rows = []
        for s_ in INDICES:
            try:
                r = index_row(self.prices(s_, "1D"), stalling=bool(self.cfg.get("dd_stall", True)))
                rows.append({"symbol": s_, "label": LABELS.get(s_, s_),
                             **{k: (None if v is None or (isinstance(v, float) and v != v) else
                                    (bool(v) if isinstance(v, (bool, np.bool_)) else float(v)))
                                for k, v in r.items()}})
            except Exception as e:
                rows.append({"symbol": s_, "label": LABELS.get(s_, s_), "error": str(e)})
        out = {"indices": rows}
        br, sel = self.combined_breadth()
        if br is not None:
            out["universe"] = "+".join(sel)
            out["date"] = f"{br.index[-1]:%Y-%m-%d}"
            last = lambda k: (float(br[k].dropna().iloc[-1]) if k in br and len(br[k].dropna()) else None)
            ago = lambda k, n: (float(br[k].dropna().iloc[-1 - n]) if k in br and len(br[k].dropna()) > n else None)
            out["b"] = {k: last(k) for k in ("PCT20", "PCT50", "PCT200", "NH", "NL", "STATE", "ADV", "DEC", "AD",
                                             "MCO", "MCS", "CUMNHNL", "B4UP", "B4DN", "R5", "R10")}
            out["b5"] = {k: ago(k, 5) for k in ("PCT20", "PCT50", "PCT200", "MCS")}
            out["b10"] = {k: ago(k, 10) for k in ("AD", "CUMNHNL")}
            out["net10"] = float(br["NHNL"].dropna().tail(10).mean()) if "NHNL" in br else None
            cut = br.index[-1] - pd.DateOffset(years=1)
            sub = br[br.index >= cut]
            out["pct_t"] = b64i(sub.index.values.astype("datetime64[s]").astype(np.int64))
            out["pct"] = {str(n): b64f(sub[f"PCT{n}"].to_numpy(float)) for n in (20, 50, 200) if f"PCT{n}" in sub}
        try:
            from . import naaim as NAAIM
            na = NAAIM.load(CONFIG_DIR)
            if len(na) > 1:
                out["naaim"] = [float(na.iloc[-1]), float(na.iloc[-2]), f"{na.index[-1]:%m/%d}"]
        except Exception:
            pass
        if self.nfci is not None and len(self.nfci) > 4:
            out["nfci"] = [float(self.nfci.iloc[-1]), float(self.nfci.iloc[-5])]
        return out

    def cmd_screen(self, req):
        sel = [ex for ex in self.exchanges() if ex in self.prep]
        if not sel:
            return {"rows": [], "info": "No universe data yet (Settings → Breadth: check an exchange)."}
        preps = [self.prep[e] for e in sel]
        res = BR.screen(preps, {**BR.DEFAULT_FILTERS, **self.cfg.get("nh_filters", {})}, req.get("crit") or {})
        date = max(p.get("screen_date") for p in preps)
        rows = []
        for sym, r in res.iterrows():
            g = lambda k: (None if pd.isna(r.get(k)) else float(r.get(k)))
            rows.append({"symbol": str(sym), "name": str(r.get("name", ""))[:40], "close": g("close"),
                         "chg": g("chg"), "rs": g("rs"), "tt": g("tt"), "off_high": g("off_high"),
                         "ext50": g("ext50"), "adr": g("adr"), "dvol50": g("dvol50")})
        return {"rows": rows, "info": f"{len(res)} matches out of {res.attrs.get('universe', 0)} stocks "
                                      f"({'+'.join(sel)}, data {pd.Timestamp(date):%Y-%m-%d})"}

    def _stock_table(self, sel, force=False):
        from . import groups as G
        key = (tuple(sel), json.dumps(self.cfg.get("nh_filters", {}), sort_keys=True))
        if self.stock_cache is None or self.stock_cache[0] != key or force:
            filters = {**BR.DEFAULT_FILTERS, **self.cfg.get("nh_filters", {})}
            self.stock_cache = (key, G.stock_table([self.prep[e] for e in sel], filters))
        return key, self.stock_cache[1]

    def cmd_groups(self, req):
        from . import groups as G
        sel = [ex for ex in self.exchanges() if ex in self.prep]
        if not sel:
            return {"industry": [], "sector": [], "members": {}, "info": "No universe data yet (Settings -> Breadth)."}
        key, st = self._stock_table(sel, bool(req.get("force")))
        if self.groups_cache is None or self.groups_cache[0] != key or req.get("force"):
            if self.demo:
                sec, how = G.demo_sectors(st.index), "demo"
            else:
                sec, how = G.load_sectors(bool(req.get("force")))
            out = G.group_tables(st, sec)
            date = max(self.prep[e].get("screen_date") for e in sel)
            out["info"] = (f"{len(out['industry'])} industries · {out['matched']} of {out['universe']} stocks classified "
                           f"({'+'.join(sel)}, data {pd.Timestamp(date):%Y-%m-%d}; sectors {how})")
            self.groups_cache = (key, out)
        return self.groups_cache[1]

    def _daily(self, sym: str) -> pd.DataFrame:
        return D.synthetic_prices(sym, "1D") if self.demo else D.fetch_prices(sym, "1D")

    def cmd_themes(self, req):
        """テーマ（代表 ETF）別のリターン。ETF の価格と上位保有銘柄を取りに行くので Groups とは別の要求"""
        from . import groups as G, themes as TH
        sel = [ex for ex in self.exchanges() if ex in self.prep]
        force = bool(req.get("force"))
        key = (self._stock_table(sel, force)[0] if sel else None)
        if self.themes_cache is None or self.themes_cache[0] != key or force:
            st = self._stock_table(sel)[1] if sel else pd.DataFrame(columns=["rs", "name", "chg", "close"])
            themes = TH.load_themes()
            etfs = sorted({t["etf"] for t in themes if t["etf"]})
            status(f"Themes: loading {len(etfs)} ETFs…")
            hold = TH.demo_holdings(themes, st.index) if self.demo else TH.holdings(etfs, force)
            etf_ret = TH.price_returns(etfs, self._daily)
            out = TH.theme_tables(st, themes, hold, etf_ret)
            out["periods"] = [lab for lab, _ in G.PERIODS]
            missing = [e for e in etfs if e not in etf_ret]
            out["info"] = (f"{len(themes)} themes · return = ETF return · members = ETF top holdings"
                           + (f" · no price: {', '.join(missing)}" if missing else ""))
            status("Themes: ready")
            self.themes_cache = (key, out)
        return self.themes_cache[1]

    def cmd_theme_members(self, req):
        """テーマの構成銘柄のうち母集団に無いもの（NYSE・外国株など）の価格を取って埋める"""
        out = self.cmd_themes({})
        k = f"theme:{req.get('theme', '')}"
        rows = out["members"].get(k, [])
        todo = [r[0] for r in rows if r[4] is None]
        if todo:
            from . import themes as TH
            got = TH.price_returns(todo, self._daily)
            for r in rows:
                if r[0] in got:
                    perf, close, chg = got[r[0]]
                    r[3], r[4], r[5] = chg, close, perf
        return {"key": k, "rows": rows}

    # ------------------------------------------------------------ 設定（Python 版と共通の settings.json）
    BREADTH_KEYS = ("exchanges", "nh_filters", "nhnl_period", "breadth_years", "nhnl_streak", "nhnl_hi_thr",
                    "nhnl_lo_thr", "fred_api_key", "sec_email", "dd_stall")

    def cmd_get_config(self, req):
        return {k: self.cfg.get(k) for k in self.BREADTH_KEYS}

    def cmd_set_config(self, req):
        new = {k: v for k, v in (req.get("values") or {}).items() if k in self.BREADTH_KEYS}
        old = {k: self.cfg.get(k) for k in new}
        SIO.update_json(SETTINGS_FILE, lambda cur: cur.update(new))   # Rust 側と排他・原子的・600
        self.cfg.update(new)
        if "nh_filters" in new and new["nh_filters"] != old.get("nh_filters"):
            f = {**BR.DEFAULT_FILTERS, **new["nh_filters"]}
            for ex, prep in self.prep.items():
                self.counts[ex] = BR.counts_from(prep, f)
            self.rs_cache.clear()
            self.rs_u.clear()
        reload = ("exchanges" in new and new["exchanges"] != old.get("exchanges")) or \
                 ("breadth_years" in new and new["breadth_years"] != old.get("breadth_years"))
        if "breadth_years" in new and new["breadth_years"] != old.get("breadth_years"):
            self.prep.clear()
            self.counts.clear()
        if reload:
            self.rs_cache.clear()
            self.rs_u.clear()
            self.pool.submit(self._safe, self.load_breadth, "auto")
        return {"reload": reload}

    # ------------------------------------------------------------ NAAIM
    def _naaim(self):
        from . import naaim as NAAIM
        return NAAIM, NAAIM.load(CONFIG_DIR)

    def _naaim_rows(self, s):
        from . import naaim as NAAIM
        ch = s.diff()
        nxt = NAAIM.next_wednesday(s.index[-1]) if len(s) else pd.Timestamp.now().normalize()
        return {"dates": [f"{d:%Y-%m-%d}" for d in s.index], "values": [float(v) for v in s.values],
                "chg": [None if c_ != c_ else float(c_) for c_ in ch.values], "next": f"{nxt:%Y-%m-%d}"}

    def cmd_naaim_list(self, req):
        _, s = self._naaim()
        return self._naaim_rows(s)

    def cmd_naaim_upsert(self, req):
        NAAIM, s = self._naaim()
        s = NAAIM.upsert(s, pd.Timestamp(req["date"]), float(req["value"]))
        NAAIM.save(s, CONFIG_DIR)
        return self._naaim_rows(s)

    def cmd_naaim_delete(self, req):
        NAAIM, s = self._naaim()
        ds = [pd.Timestamp(d) for d in req.get("dates", [])]
        s = s.drop(index=[d for d in ds if d in s.index])
        NAAIM.save(s, CONFIG_DIR)
        return self._naaim_rows(s)

    def cmd_naaim_import(self, req):
        NAAIM, s = self._naaim()
        new = NAAIM.parse_text(req.get("text", ""))
        s = pd.concat([s[~s.index.isin(new.index)], new]).sort_index()
        NAAIM.save(s, CONFIG_DIR)
        return {**self._naaim_rows(s), "imported": len(new)}

    def cmd_naaim_export(self, req):
        NAAIM, s = self._naaim()
        fn = str(Path(req["path"]).expanduser())
        n = NAAIM.export_csv(s, fn, demo=self.demo, sep="\t" if fn.endswith((".tsv", ".txt")) else ",")
        return {"rows": n, "path": fn}

    # ------------------------------------------------------------ 株価エクスポート・構成銘柄
    def cmd_constituents(self, req):
        from . import constituents as C
        df, how = C.demo(req["name"]) if self.demo else C.load(req["name"], force=bool(req.get("force")))
        return {"how": how, "rows": [[str(a), str(b), str(c_)] for a, b, c_ in zip(df["Symbol"], df["Name"], df["Sector"])],
                "indexes": C.INDEXES}

    def cmd_index_for(self, req):
        from . import constituents as C
        return {"index": C.index_for(req.get("symbol", "")), "indexes": C.INDEXES}

    def cmd_export(self, req):
        from .exporting import export_prices
        st = pd.Timestamp(req["start"]) if req.get("start") else None
        en = pd.Timestamp(req["end"]) if req.get("end") else None
        return export_prices(req["symbols"], req["tfs"], req["folder"], bool(req.get("combined")),
                             "\t" if req.get("sep") == "tab" else ",", st, en, demo=self.demo, progress=status)

    def cmd_symbols(self, req):
        """銘柄入力欄の候補 [[ティッカー, 銘柄名], ...]（人気順）"""
        from . import symbols as SY
        return {"rows": SY.load(self.demo)}

    def cmd_quotes(self, req):
        syms = [s.upper() for s in req.get("symbols", [])]
        q = D.synthetic_quotes(syms) if self.demo else D.fetch_quotes(syms)
        return {k: [float(a), float(b) if b == b else None] for k, (a, b) in q.items()}

    def cmd_watch_table(self, req):
        """ウォッチリストの一覧表。last / chg も返すので、表示中は quotes の代わりになる"""
        from . import watch as W
        syms = list(dict.fromkeys(s.upper() for s in req.get("symbols", [])))
        if self.demo:
            px = {s: D.synthetic_prices(s, "1D") for s in {*syms, *map(W.bench_for, syms)}}
            info, session = W.demo_infos(syms), None
        else:
            px = W.download(syms)
            if not px:
                raise RuntimeError("watchlist prices could not be downloaded")
            session = W.session_fraction(self._volume_curve())
            info = self._watch_infos(syms)
        out = {}
        for s in syms:
            r = {}
            if s in px:
                r = W.row(px[s], px.get(W.bench_for(s)) if s != W.bench_for(s) else None,
                          session if W.is_us(s) else None)
            i = info.get(s) or {}
            out[s] = {**r, "mcap": i.get("mcap"), "cur": i.get("cur"), "industry": i.get("industry") or "",
                      "nocap": s in info and not i.get("mcap")}      # 時価総額が無い銘柄は一覧表に出さない
        return out

    def _volume_curve(self):
        """SPY の5分足から（1日1回）。取れなければ None = 経過時間に比例とみなす"""
        from . import mcal, watch as W
        day, done = mcal.current_session()
        if done:
            return None                     # 取引時間外は換算しない
        if self.vol_curve is None or self.vol_curve[0] != day:
            try:
                self.vol_curve = (day, W.volume_curve(self.prices("SPY", "5m")))
            except Exception:
                return None
        return self.vol_curve[1]

    def _watch_infos(self, syms):
        """時価総額・業種。NASDAQ の一覧に無い銘柄は裏で Yahoo から取り、揃ったら watch_info を通知"""
        from . import groups as G, watch as W
        now = time.time()
        try:
            sec, _ = G.load_sectors(max_age=86400 if now - self.sectors_tried > 3600 else float("inf"))
            if "mcap" not in sec and now - self.sectors_tried > 3600:
                sec, _ = G.load_sectors(force=True)
        except Exception as e:
            status(f"Market cap / industry: {e}")
            sec = pd.DataFrame(columns=["sector", "industry", "mcap"])
        if now - self.sectors_tried > 3600:
            self.sectors_tried = now        # 失敗しても毎分は取りに行かない
        info, missing = W.infos(syms, sec)
        missing = [s for s in missing if now - self.info_tried.get(s, 0) > 3600]
        if missing:
            self.info_tried.update(dict.fromkeys(missing, now))

            def job():
                if W.fetch_infos(missing):
                    send({"event": "watch_info"})
            self.pool.submit(self._safe, job)
        return info

    def cmd_breadth(self, req):
        mode = req.get("mode") or ("full" if req.get("force") else "auto")
        self.pool.submit(self._safe, self._breadth_after_chart, mode)
        return {"started": True}

    def _breadth_after_chart(self, mode: str):
        # 起動直後は最初のチャートを先に返す（Breadth の読み込みは数秒 CPU を使うので取り合いになる）
        self.first_chart.wait(10)
        self.load_breadth(mode)

    def cmd_refresh(self, req):
        self.price_cache.clear()
        self.cfg = {**DEFAULTS, **load_json(SETTINGS_FILE, {})}
        return {"ok": True}

    def cmd_ping(self, req):
        from . import fast
        return {"pong": True, "core": fast.STATUS, "demo": self.demo}

    def _safe(self, fn, *a):
        try:
            fn(*a)
        except Exception as e:
            status(f"error: {e}")

    def handle(self, req: dict):
        rid = req.get("id")
        slot = req.get("slot")
        if slot is not None and self.latest.get(slot, rid) != rid:
            # 同じチャートに新しい要求が来ている（銘柄を素早く送ったなど）→ 取得せずに捨てる
            send({"id": rid, "ok": False, "error": "superseded"})
            return
        try:
            fn = getattr(self, "cmd_" + str(req.get("cmd")), None)
            if fn is None:
                raise ValueError(f"unknown cmd {req.get('cmd')}")
            send({"id": rid, "ok": True, "data": fn(req)})
        except Exception as e:
            send({"id": rid, "ok": False, "error": f"{type(e).__name__}: {e}",
                  "trace": traceback.format_exc(limit=3)})
        finally:
            if req.get("cmd") == "chart":
                self.first_chart.set()


def main():
    demo = "--demo" in sys.argv
    # 標準出力は応答専用。ライブラリの print / 警告は stderr へ
    real_out = sys.stdout
    sys.stdout = sys.stderr
    global send

    def send_real(obj: dict):
        line = json.dumps(obj, separators=(",", ":"))
        with _out_lock:
            real_out.write(line + "\n")
            real_out.flush()
    send = send_real
    globals()["send"] = send_real
    for name in ("settings.json", "drawings.json", "watchlists.json", "naaim.csv"):
        SIO.secure_existing(CONFIG_DIR / name)
    srv = Server(demo=demo)
    send({"event": "ready", "demo": demo})
    if not demo:
        srv.pool.submit(srv._safe, D.prune_price_cache)
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except ValueError:
            continue
        if req.get("slot") is not None:
            srv.latest[req["slot"]] = req.get("id")
        srv.pool.submit(srv.handle, req)


if __name__ == "__main__":
    main()
