"""Rust 版用: チャートのペイン構成（線・棒・帯・基準線など）を JSON にする。
Python 版 chart.py の _build と同じ指標・色・ペイン順。配列は base64 の float64。
"""
from __future__ import annotations

import base64

import numpy as np
import pandas as pd

from . import indicators as ind
from .data import INTRADAY

UP, DN = "#26a69a", "#ef5350"
MA_COLORS = ["#f7c948", "#2962ff", "#e040fb", "#00bcd4", "#ff9800", "#ffffff"]


def f64(a) -> str:
    return base64.b64encode(np.ascontiguousarray(np.asarray(a, dtype="<f8")).tobytes()).decode()


def u8(a) -> str:
    return base64.b64encode(np.ascontiguousarray(np.asarray(a, dtype=np.uint8)).tobytes()).decode()


def parse_periods(text) -> list[int]:
    out = []
    for t in str(text).replace(" ", ",").split(","):
        if t.strip().isdigit() and int(t) > 0:
            out.append(int(t))
    return out


def parse_kc(text) -> tuple[int, float, int]:
    """Keltner: "length, multiplier[, ATR length]"（既定 20, 2, 10 = TradingView と同じ）"""
    t = [x.strip() for x in str(text).split(",")]
    try:
        n = max(1, int(t[0]))
        k = float(t[1]) if len(t) > 1 and t[1] else 2.0
        a = max(1, int(t[2])) if len(t) > 2 and t[2] else 10
        return n, k, a
    except Exception:
        return 20, 2.0, 10


def parse_bb(text) -> tuple[int, float]:
    try:
        a, b = [t.strip() for t in str(text).split(",")[:2]]
        return max(2, int(a)), float(b)
    except Exception:
        return 20, 2.0


class P:
    """1 ペイン"""

    def __init__(self, key, title, weight, show_key=None, compact=False, floor0=False, decimals=2, fixed=None):
        self.d = {"key": key, "title": title, "weight": weight, "show_key": show_key or key, "compact": compact,
                  "floor0": floor0, "decimals": decimals, "fixed": fixed, "items": []}

    def line(self, y, color, name, width=1.3, ranged=True, dash=False, breaks=None):
        it = {"t": "line", "y": f64(y), "color": color, "name": name, "width": width, "ranged": ranged, "dash": dash}
        if breaks is not None:
            it["breaks"] = u8(breaks)
        self.d["items"].append(it)

    def bars(self, y, ci, colors, name="", ranged=True):
        self.d["items"].append({"t": "bars", "y": f64(y), "ci": u8(ci), "colors": colors, "name": name,
                                "ranged": ranged})

    def level(self, y, color, label=""):
        self.d["items"].append({"t": "level", "y": float(y), "color": color, "label": label})

    def readout(self, y, color, name):
        self.d["items"].append({"t": "readout", "y": f64(y), "color": color, "name": name})

    def add(self, item):
        self.d["items"].append(item)

    def marks(self, y, mask, color, shape="dot", pos="at", text="", size=3.0):
        """印: shape = dot / tri_up / tri_down / text、pos = at / above / below / bottom（ペインの下端）"""
        m = np.asarray(mask, bool)
        if m.any():
            self.d["items"].append({"t": "marks", "y": f64(y), "mask": u8(m), "color": color, "shape": shape,
                                    "pos": pos, "text": text, "size": size})


def build(df: pd.DataFrame, tf: str, sym: str, cfg: dict, x: dict) -> list[dict]:
    """x: サーバー側で揃えた追加データ（bench, rs_rating, rs_universe, breadth, universe, nhnl_period,
    dd, naaim, naaim_ma, naaim_last, nfci, nfci_last, ext_hours）

    cfg["local_ind"] が真なら、OHLCV だけで計算できるもの（ローソク足・移動平均・BB・Keltner・VWAP・ADR%・
    VCP の押し・インサイドバー・Pocket Pivot、出来高 / U/D 比 / Dollar Volume / RSI / ATR / 乖離率のペイン）は
    作らない（Rust 版の画面が自分で計算する: rs/src/ind.rs）"""
    local = bool(cfg.get("local_ind"))
    show = {"volume": True, "rs": True, "ad": True, "nhnl": True, "nfci": True, **(cfg.get("show") or {})}
    n = len(df)
    o, h, l, c, v = (df[k].to_numpy(float) for k in ("Open", "High", "Low", "Close", "Volume"))
    close = df["Close"]
    panes = []
    up_ci = (c < o).astype(np.uint8)              # 0 = 上昇色, 1 = 下落色

    # ---- price
    pr = P("price", "price", 6.0, decimals=4 if n and abs(c[-1]) < 1 else 2)
    if not local:
        pr.add({"t": "candles"})
    if tf in INTRADAY and x.get("ext_hours") and "." not in sym:
        mins = df.index.hour * 60 + df.index.minute
        mask = (mins < 570) | (mins >= 960)
        if mask.any():
            pr.add({"t": "shade", "mask": u8(mask)})
    k = 0
    if not local and cfg.get("ema_on", True):
        for p in parse_periods(cfg.get("ema", "21")):
            pr.line(ind.ema(close, p).to_numpy(), MA_COLORS[k % 6], f"EMA{p}", ranged=False); k += 1
    if not local and cfg.get("sma_on", True):
        for p in parse_periods(cfg.get("sma", "50,200")):
            pr.line(ind.sma(close, p).to_numpy(), MA_COLORS[k % 6], f"SMA{p}", ranged=False); k += 1
    if not local and cfg.get("bb"):
        bn, bk = parse_bb(cfg.get("bb_params", "20,2"))
        mid, up_, lo_ = (s.to_numpy() for s in ind.bollinger(close, bn, bk))
        col = "#4dd0e1"
        pr.add({"t": "fill", "y1": f64(up_), "y2": f64(lo_), "color": "#4dd0e116", "names": ["upper", "lower"]})
        pr.line(mid, col, f"BB({bn},{bk:g}) mid", width=1.0, ranged=False, dash=True)
        pr.line(up_, col, "upper", width=1.0, ranged=False)
        pr.line(lo_, col, "lower", width=1.0, ranged=False)
    if not local and cfg.get("kc"):
        kn, kk, ka = parse_kc(cfg.get("kc_params", "20,2,10"))
        mid, up_, lo_ = (s_.to_numpy() for s_ in ind.keltner(df, kn, kk, ka))
        col = "#2196f3"
        pr.add({"t": "fill", "y1": f64(up_), "y2": f64(lo_), "color": "#2196f312", "names": ["KC upper", "KC lower"]})
        pr.line(mid, col, f"KC({kn},{kk:g},{ka})", width=1.0, ranged=False, dash=True)
        pr.line(up_, col, "KC upper", width=1.0, ranged=False)
        pr.line(lo_, col, "KC lower", width=1.0, ranged=False)
    if not local and cfg.get("vwap"):
        anc = cfg.get("vwap_anchor", "Session")
        vw = ind.vwap(df, anc).to_numpy()
        starts = ind.vwap_period_starts(df, anc)
        pr.line(vw, "#f06292", f"VWAP({anc})", width=1.6, ranged=False,
                breaks=starts if starts.mean() < 0.5 else None)
    daily_tf = tf in ("1D", "1W")
    # ---- 値幅・52週高安からの距離（凡例に表示）
    if show.get("stats", True):
        if not local:
            pr.readout(ind.adr_pct(df).to_numpy(), "#9598a1", "ADR%")
        if x.get("d52h") is not None:
            pr.readout(x["d52h"], "#9598a1", "52wH%")
            pr.readout(x["d52l"], "#9598a1", "52wL%")
    # ---- パターン（VCP の押し・3 Weeks Tight・インサイド）
    info = []
    if show.get("patterns", True) and daily_tf:
        legs = [] if local else ind.contractions(df, 120 if tf == "1D" else 60)
        if legs:
            depths = [(hh - ll) / hh * 100 for _, hh, _, ll in legs]
            pr.add({"t": "segs", "x1": [float(a) for a, _, _, _ in legs], "y1": [b for _, b, _, _ in legs],
                    "x2": [float(c_) for _, _, c_, _ in legs], "y2": [d_ for _, _, _, d_ in legs],
                    "labels": [f"-{d_:.0f}%" for d_ in depths], "color": "#ffb74d"})
            tight = len(depths) >= 2 and all(depths[i] < depths[i - 1] for i in range(len(depths) - 1, max(0, len(depths) - 3), -1))
            info.append([("VCP " if tight else "Pullbacks ") + " > ".join(f"{d_:.0f}%" for d_ in depths[-5:]),
                         "#4caf50" if tight else "#9598a1"])
        if x.get("twt") is not None:
            pr.marks(h, x["twt"], "#ab47bc", shape="text", pos="above", text="3WT")
        if not local:
            ins = np.array(ind.inside_bar(df), dtype=bool)
            ins[: max(0, n - 120)] = False
            pr.marks(h, ins, "#9598a1", shape="dot", pos="above", size=1.8)
    if not local and show.get("vmarks", True) and tf not in INTRADAY:
        pr.marks(l, ind.pocket_pivot(df), "#2962ff", shape="tri_up", pos="below", size=4.0)
    # ---- 決算
    fs = x.get("fund")
    if show.get("earn", True) and fs is not None:
        ds = pd.DatetimeIndex(pd.to_datetime(fs.get("dates", [])))
        if len(ds) and n:
            mask = np.zeros(n, bool)
            if tf in INTRADAY:
                day = df.index.normalize()
                p_ = np.searchsorted(day.values, ds.values, side="left")
                ok = (p_ < n)
                ok[ok] = day.values[p_[ok]] == ds.values[ok]
                mask[p_[ok]] = True
            else:
                p_ = np.searchsorted(df.index.values, ds.values, side="right") - 1
                ok = (p_ >= 0) & (ds.values >= df.index.values[0])
                mask[p_[ok]] = True
            pr.marks(l, mask, "#f7c948", shape="text", pos="bottom", text="E")
        if fs.get("next"):
            dd = fs.get("next_days")
            info.append([f"Next earnings {fs['next']}" + (f" ({dd}d)" if dd is not None else ""),
                         "#ff9800" if dd is not None and dd <= 14 else "#d1d4dc"])
        def gtxt(vals):
            return "  ".join("n/a" if v is None else f"{v:+.0f}%" for v in vals)
        if fs.get("eps_g"):
            eg = [v for v in fs["eps_g"] if v is not None]
            acc = len(eg) >= 3 and eg[-1] > eg[-2] > eg[-3]
            info.append([f"EPS YoY ({fs.get('eps_src', '')})  {gtxt(fs['eps_g'])}" + ("  accelerating" if acc else ""),
                         "#4caf50" if eg and eg[-1] >= 25 else "#d1d4dc"])
        if fs.get("sales_g"):
            sg = [v for v in fs["sales_g"] if v is not None]
            sacc = len(sg) >= 3 and sg[-1] > sg[-2] > sg[-3]
            info.append([f"Sales YoY ({fs.get('sales_src', '')})  {gtxt(fs['sales_g'])}" + ("  accelerating" if sacc else ""), "#4caf50" if sg and sg[-1] >= 20 else "#d1d4dc"])
        if fs.get("last_surprise") is not None:
            sp = fs["last_surprise"]
            info.append([f"Last surprise {sp:+.1f}%", "#4caf50" if sp >= 0 else "#ef5350"])
        if show.get("er_avwap") and fs.get("dates"):
            last = pd.Timestamp(fs["dates"][-1])
            i0 = int(np.searchsorted(df.index.normalize().values, last.to_datetime64()))
            if 0 <= i0 < n:
                pr.line(ind.anchored_vwap(df, i0), "#ffd54f", f"AVWAP ER {last:%m/%d}", width=1.6, ranged=False)
    if info:
        pr.add({"t": "info", "lines": info})
    panes.append(pr.d)

    # ---- volume / dollar volume
    if not local and show.get("volume", True):
        V = P("volume", "Volume", 1.5, compact=True, floor0=True)
        V.bars(v, up_ci, ["#26a69a99", "#ef535099"], "Vol")
        V.line(ind.sma(df["Volume"], 50).to_numpy(), "#f7c948", "SMA50", width=1.1, ranged=False)
        V.readout(ind.rvol(df).to_numpy(), "#b2b5be", "RVOL")
        if show.get("vmarks", True) and tf not in INTRADAY:
            V.marks(v, ind.dry_up(df), "#ff9800", shape="dot", pos="above", size=2.5)
        panes.append(V.d)
    if not local and show.get("udvr", False):
        U = P("udvr", "Up/Down Volume ratio (50)", 1.2)
        U.level(1.0, "#787b86", "1")
        U.line(ind.ud_volume_ratio(df, 50).to_numpy(), "#26c6da", "U/D")
        panes.append(U.d)
    if not local and show.get("dvol", False):
        D = P("dvol", "Dollar Volume (Close × Volume)", 1.5, compact=True, floor0=True)
        dv = c * v
        D.bars(dv, up_ci, ["#26a69a99", "#ef535099"], "$Vol")
        D.line(pd.Series(dv).rolling(50, min_periods=50).mean().to_numpy(), "#f7c948", "SMA50", width=1.1,
               ranged=False)
        panes.append(D.d)

    # ---- RSI
    if not local and show.get("rsi", False):
        rn = max(1, int(cfg.get("rsi_len", 14)))
        ob, os_ = float(cfg.get("rsi_ob", 70)), float(cfg.get("rsi_os", 30))
        RS_ = P("rsi", f"RSI ({rn}, Wilder)", 1.3, decimals=1, fixed=[0, 100])
        RS_.add({"t": "fill", "y1": f64(np.full(n, ob)), "y2": f64(np.full(n, os_)), "color": "#7e57c21a", "names": []})
        RS_.level(ob, "#787b86", f"{ob:g}")
        RS_.level(50, "#434651")
        RS_.level(os_, "#787b86", f"{os_:g}")
        RS_.line(ind.rsi(close, rn).to_numpy(), "#7e57c2", "RSI", width=1.4)
        panes.append(RS_.d)

    # ---- VP-MACD
    if not local and show.get("vpmacd", False):
        vn, vm = max(1, int(cfg.get("vpm_n", 20))), max(1, int(cfg.get("vpm_std", 20)))
        lam = float(cfg.get("vpm_lambda", 0.82))
        fm = "Paper" if cfg.get("vpm_formula") == "Paper" else "Optimized"
        line_, sig_, buy, sell = ind.vp_macd(df, vn, vm, 12, 26, 9, lam, fm)
        title = (f"VP-MACD paper (12, 26, 9; N {vn}, σ {vm}, λ {lam:.2f})" if fm == "Paper"
                 else f"VP-MACD optimized: P* = 2C − O (12, 26, 9; λ {lam:.2f})")
        VM = P("vpmacd", title, 1.4, decimals=3)
        VM.level(0, "#787b86")
        hist = line_ - sig_
        VM.bars(hist, (hist < 0).astype(np.uint8), ["#26a69a99", "#ef535099"], "Hist")
        VM.line(line_, "#2962ff", "VP-MACD", width=1.4)
        VM.line(sig_, "#ff9800", "Signal", width=1.2)
        if lam != 1.0:
            VM.line(lam * sig_, "#9598a1", "λ·Signal", width=1.0, ranged=False, dash=True)
        VM.marks(line_, buy, "#4caf50", shape="tri_up", pos="below", size=4.0)
        VM.marks(line_, sell, "#f44336", shape="tri_down", pos="above", size=4.0)
        panes.append(VM.d)

    # ---- relative strength
    mode = cfg.get("rs_mode", "RS Rating")
    bench = x.get("bench")
    if show.get("rs", True) and mode == "RS Rating":
        uni = x.get("rs_universe")
        R = P("rsr", f"RS Rating (IBD-style, vs {uni})" if uni else
              "RS Rating — needs breadth data (Settings → Breadth)", 1.6, show_key="rs", decimals=0, fixed=[1, 99])
        if x.get("rs_rating") is not None:
            R.line(x["rs_rating"], "#2962ff", "RS Rating", width=1.6)
        R.level(70, "#ff9800", "70")
        R.level(90, "#4caf50", "90")
        panes.append(R.d)
    elif show.get("rs", True) and bench is not None:
        look = ind.RS_LOOKBACK.get(tf, 252)
        rs = ind.rs_line(close, bench)
        bname = x.get("bench_name", "")
        if mode == "Mansfield":
            R = P("rs", f"Mansfield RS vs {bname} ({look})", 1.6)
            R.level(0, "#787b86")
            R.line(ind.mansfield_rs(rs, look).to_numpy(), "#ff9800", "MRS")
        else:
            R = P("rs", f"RS Line vs {bname}", 1.6, decimals=4)
            R.line(rs.to_numpy(), "#ff9800", "RS")
            nh = ind.rs_new_high(rs, look).to_numpy()
            if nh.any():
                R.add({"t": "scatter", "y": f64(rs.to_numpy()), "mask": u8(nh), "color": "#2962ff"})
        panes.append(R.d)

    # ---- ATR
    if not local and show.get("atr", False):
        alen = int(cfg.get("atr_len", 14))
        if cfg.get("atr_mode", "ATR% multiple") == "ATR% multiple":
            mlen = int(cfg.get("atrx_ma", 50))
            lv = sorted(cfg.get("atrx_levels", [7, 10]))
            T = P("atrx", f"ATR% multiple from {mlen}-SMA (ATR {alen})", 1.5, show_key="atr",
                  fixed=[-0.5 * lv[-1], lv[-1]])
            m = ind.atr_pct_multiple(df, alen, mlen)
            mult = m["MULT"].to_numpy()
            with np.errstate(invalid="ignore"):
                ci = np.where(mult >= lv[-1], 2, np.where(mult >= lv[0], 1, np.where(mult >= 0, 0, 3)))
            T.level(0, "#787b86")
            T.bars(mult, ci, ["#4caf50", "#ff9800", "#f44336", "#78909c"], "x")
            T.readout(m["ATRP"].to_numpy(), "#b39ddb", "ATR%")
            T.readout(m["GAIN"].to_numpy(), "#787b86", "from MA%")
            for v_, col in zip(lv, ("#ff9800", "#f44336")):
                T.level(v_, col, f"{v_:g}×")
        else:
            T = P("atr", f"ATR ({alen}, RMA)", 1.3)
            a = ind.atr(df, alen).to_numpy()
            T.line(a, "#b39ddb", "ATR")
            with np.errstate(invalid="ignore", divide="ignore"):
                T.readout(a / c * 100, "#787b86", "ATR%")
        panes.append(T.d)

    # ---- 乖離率（MA Deviation Rate: daisuke_gewinn / trendfirst 版）
    if not local and show.get("dev", False):
        dtype = cfg.get("dev_type", "SMA")
        dlen = int(cfg.get("dev_len", 25))
        k_ = max(1, int(cfg.get("dev_std", 2)))
        DP = P("dev", f"MA Deviation ({dtype} {dlen}, {k_}σ)", 1.4)
        ma = ind.ema(close, dlen) if dtype == "EMA" else ind.sma(close, dlen)
        with np.errstate(invalid="ignore", divide="ignore"):
            rate = (close / ma * 100 - 100)
        win = dlen * k_
        center = rate.rolling(win, min_periods=win).mean()
        sd = rate.rolling(win, min_periods=win).std(ddof=0)          # ta.stdev と同じ（母標準偏差）
        hi, lo = center + sd * k_, center - sd * k_
        r_, c_, h_, l_ = (x_.to_numpy(float) for x_ in (rate, center, hi, lo))
        DP.add({"t": "fill", "y1": f64(c_), "y2": f64(h_), "color": "#80808020", "names": ["HiBound"]})
        DP.add({"t": "fill", "y1": f64(c_), "y2": f64(l_), "color": "#80808020", "names": ["LoBound"]})
        with np.errstate(invalid="ignore"):
            up = r_ > h_
            dn = r_ < l_
        # はみ出した部分を塗る（前後1本を含めて帯がつながるように）
        upx = up | np.r_[up[1:], False] | np.r_[False, up[:-1]]
        dnx = dn | np.r_[dn[1:], False] | np.r_[False, dn[:-1]]
        DP.add({"t": "fill", "y1": f64(np.where(upx, np.maximum(r_, h_), np.nan)), "y2": f64(np.where(upx, h_, np.nan)),
                "color": "#fc0303", "names": ["Dev%"]})
        DP.add({"t": "fill", "y1": f64(np.where(dnx, np.minimum(r_, l_), np.nan)), "y2": f64(np.where(dnx, l_, np.nan)),
                "color": "#00e676", "names": ["Dev%"]})
        DP.line(c_, "#9598a1", "Center", width=1.0)
        DP.line(h_, "#ffffffb3", "HiBound", width=1.0, dash=True)
        DP.line(l_, "#ffffffb3", "LoBound", width=1.0, dash=True)
        DP.line(r_, "#f23645", "Dev%", width=1.2)
        panes.append(DP.d)

    # ---- breadth
    br = x.get("breadth")
    uni = x.get("universe", "")
    if br is not None:
        if show.get("ad", True):
            A = P("ad", f"A/D Line ({uni})", 1.5, compact=True)
            A.line(br["AD"], "#00bcd4", "AD")
            panes.append(A.d)
        if show.get("nhnl", True):
            N = P("nhnl", f"Net Highs/Lows {x.get('nhnl_period', '')} ({uni})", 1.8, compact=True, decimals=0)
            if cfg.get("nhnl_bg", True):
                N.add({"t": "band", "state": f64(br["STATE"]), "top": f64(br["HI_DOT"]), "bot": f64(br["LO_DOT"])})
            N.level(0, "#787b86")
            net = np.asarray(br["NHNL"], float)
            if cfg.get("nhnl_split"):
                N.bars(br["NH"], np.zeros(n), ["#4caf50"])
                N.bars(-np.asarray(br["NL"], float), np.zeros(n), ["#f44336"])
            else:
                N.bars(net, (~(np.nan_to_num(net) > 0)).astype(np.uint8), ["#4caf50", "#f44336"])
            N.readout(net, "#d1d4dc", "Net")
            N.readout(br["NH"], "#4caf50", "Highs")
            N.readout(br["NL"], "#f44336", "Lows")
            if "ELIG" in br and np.isfinite(br["ELIG"]).any():
                N.readout(br["ELIG"], "#787b86", "of")
            panes.append(N.d)
        if show.get("mco") and br.get("MCO") is not None:
            M = P("mco", f"McClellan Oscillator ({uni}, ratio-adjusted)", 1.4, decimals=1)
            M.level(0, "#787b86")
            mco = np.asarray(br["MCO"], float)
            M.bars(mco, (np.nan_to_num(mco) < 0).astype(np.uint8), ["#4caf50", "#f44336"], "MCO")
            panes.append(M.d)
        if show.get("mcs") and br.get("MCS") is not None:
            S = P("mcs", f"McClellan Summation Index ({uni})", 1.3, compact=True)
            S.level(0, "#787b86")
            S.line(br["MCS"], "#ffb74d", "MSI")
            panes.append(S.d)
        if show.get("cumnhnl") and br.get("CUMNHNL") is not None:
            C2 = P("cumnhnl", f"Cumulative Net New Highs−Lows 52w ({uni})", 1.3, compact=True)
            cn = np.asarray(br["CUMNHNL"], float)
            C2.line(cn, "#26c6da", "Cum")
            C2.line(pd.Series(cn).rolling(20, min_periods=20).mean().to_numpy(), "#f7c948", "SMA20", width=1.0,
                    ranged=False)
            panes.append(C2.d)
        if show.get("b4") and br.get("B4UP") is not None:
            F4 = P("b4", f"4% Breadth — stocks ±4% on higher volume ({uni})", 1.4, compact=True, decimals=0)
            F4.level(0, "#787b86")
            up4, dn4 = np.asarray(br["B4UP"], float), np.asarray(br["B4DN"], float)
            F4.bars(up4, np.zeros(n), ["#4caf50"], "Up")
            F4.bars(-dn4, np.zeros(n), ["#f44336"])
            F4.readout(dn4, "#f44336", "Down")
            panes.append(F4.d)
        if show.get("b4r") and br.get("R5") is not None:
            R4 = P("b4r", f"4% Breadth ratio — up÷down, 5 & 10 days ({uni})", 1.3)
            R4.line(br["R5"], "#2962ff", "5d")
            R4.line(br["R10"], "#ff9800", "10d")
            R4.level(1.0, "#787b86", "1")
            R4.level(2.0, "#4caf50", "2")
            R4.level(0.5, "#f44336", "0.5")
            panes.append(R4.d)
    if br is not None:
        if show.get("pctma") and br.get("PCT50") is not None:
            PM = P("pctma", f"% of stocks above moving average ({uni})", 1.4, decimals=0, fixed=[0, 100])
            for lv_ in (20, 50, 80):
                PM.level(lv_, "#434651")
            for k_, col in (("PCT20", "#9598a1"), ("PCT40", "#26c6da"), ("PCT50", "#2962ff"), ("PCT200", "#ff9800")):
                if br.get(k_) is not None:
                    PM.line(br[k_], col, k_.replace("PCT", "") + "MA", width=1.3)
            panes.append(PM.d)
        if show.get("udv") and br.get("UPVOL") is not None:
            UV = P("udv", f"Up / Down volume — whole market ({uni})", 1.3, compact=True)
            UV.level(0, "#787b86")
            UV.bars(br["UPVOL"], np.zeros(n), ["#4caf50"], "Up")
            UV.bars(-np.asarray(br["DNVOL"], float), np.zeros(n), ["#f44336"])
            UV.readout(br["DNVOL"], "#f44336", "Down")
            UV.readout(br["UDR"], "#d1d4dc", "Ratio")
            UV.readout(br["UDR10"], "#9598a1", "10d")
            panes.append(UV.d)
        if show.get("zbt") and br.get("ZBT") is not None:
            Z = P("zbt", f"Zweig Breadth Thrust — 10d EMA of advancers ÷ (adv + dec) ({uni})", 1.3, decimals=3, fixed=[0.3, 0.7])
            Z.level(0.40, "#f44336", "0.40")
            Z.level(0.615, "#4caf50", "0.615")
            Z.line(br["ZBT"], "#ffb74d", "ZBT")
            sig = np.nan_to_num(np.asarray(br["ZBT_SIG"], float)) > 0
            Z.marks(br["ZBT"], sig, "#4caf50", shape="text", pos="above", text="THRUST")
            panes.append(Z.d)
        if show.get("lh") and br.get("LH50") is not None:
            LH = P("lh", f"Leader Health — RS top 20% above 20 / 50MA vs whole market ({uni})", 1.5, decimals=0,
                   fixed=[0, 100])
            for lv_ in (20, 50, 80):
                LH.level(lv_, "#434651")
            lh50, mkt = np.asarray(br["LH50"], float), np.asarray(br["PCT50"], float)
            pr_ = np.asarray(br.get("LHSP_PR", np.full(n, np.nan)), float)
            with np.errstate(invalid="ignore"):
                narrow = pr_ >= 75
            nx = narrow | np.r_[narrow[1:], False]               # 区間の右端も塗る
            LH.add({"t": "fill", "y1": f64(lh50), "y2": f64(mkt), "color": "#78909c26", "names": ["Leaders >50MA"]})
            LH.add({"t": "fill", "y1": f64(np.where(nx, lh50, np.nan)), "y2": f64(np.where(nx, mkt, np.nan)),
                    "color": "#ff980059", "names": ["Leaders >50MA"]})
            LH.line(br["LH20"], "#26c6da", "Leaders >20MA", width=1.1)
            LH.line(lh50, "#2962ff", "Leaders >50MA", width=1.6)
            LH.line(mkt, "#9598a1", "All >50MA", width=1.1, dash=True)
            LH.readout(br["LHSP"], "#ff9800", "Spread")
            LH.readout(pr_, "#787b86", "Spread 1y pct")
            LH.readout(br["LEAD"], "#787b86", "Leaders")
            LH.readout(br["LBRK"], "#f44336", "Breaks")
            b5 = np.asarray(br["LBRK5"], float)
            with np.errstate(invalid="ignore"):
                hot = b5 >= 6
            LH.marks(np.full(n, 100.0), hot & ~np.r_[False, hot[:-1]], "#f44336", shape="text", pos="bottom",
                     text="BRK")
            panes.append(LH.d)
    if show.get("vix") and x.get("vix") is not None:
        VX = P("vix", "VIX (CBOE volatility index)", 1.2)
        VX.level(20, "#787b86", "20")
        VX.level(30, "#f44336", "30")
        VX.line(x["vix"], "#ef5350", "VIX", width=1.4)
        if x.get("vix3m") is not None:
            VX.line(x["vix3m"], "#9598a1", "VIX3M", width=1.0, ranged=False)
            with np.errstate(invalid="ignore", divide="ignore"):
                VX.readout(np.asarray(x["vix"]) / np.asarray(x["vix3m"]), "#d1d4dc", "VIX/VIX3M")
        panes.append(VX.d)
    fd = x.get("fd")
    if show.get("fd") and fd is not None:
        from . import regime as RG
        FD = P("fd", "Fear × Damage — VIX 1y percentile vs % of stocks above 50MA" + (f" ({uni})" if uni else ""),
               1.4, decimals=0, fixed=[0, 100])
        q = np.asarray(fd["Q"], float)
        for k_, col in enumerate(RG.FD_COLORS):
            m = q == k_
            mx = m | np.r_[m[1:], False]
            FD.add({"t": "fill", "y1": f64(np.where(mx, 100.0, np.nan)), "y2": f64(np.where(mx, 0.0, np.nan)),
                    "color": col + "1f", "names": []})
        FD.level(RG.FD_FEAR, "#787b86", "50")
        FD.line(fd["FEAR"], "#ef5350", "Fear (VIX pct)", width=1.4)
        FD.line(fd["HEALTH"], "#2962ff", "Health (% >50MA)", width=1.4)
        last = q[np.isfinite(q)]
        if len(last):
            k_ = int(last[-1])
            FD.add({"t": "info", "lines": [[RG.FD_NAMES[k_], RG.FD_COLORS[k_]]]})
        panes.append(FD.d)
    cp = x.get("cap")
    if show.get("cap") and cp is not None:
        from . import regime as RG
        CP = P("cap", f"Capitulation → Thrust — washout: VIX/VIX3M > {RG.CAP_TERM:g}, % >20MA < {RG.CAP_PCT20:g}, "
                      f"down/up vol ≥ {RG.CAP_DNUP:g} (within {RG.CAP_WIN}d)", 1.2, decimals=0, fixed=[0, 3.6])
        nc = np.asarray(cp["NCOND"], float)
        CP.bars(nc, np.clip(np.nan_to_num(nc), 0, 3).astype(np.uint8),
                ["#00000000", "#ffb74d80", "#ff7043b0", "#f44336"], "Conditions")
        CP.level(3, "#434651")

        def ev(k_):
            cum = np.asarray(cp[k_ + "_CUM"], float)
            prev = np.r_[np.nan, cum[:-1]]
            with np.errstate(invalid="ignore"):
                return (cum > np.nan_to_num(prev)) & np.isfinite(cum) & np.isfinite(prev)
        wash = ev("WASH")
        CP.marks(np.full(n, 3.0), wash & ~np.r_[False, wash[:-1]], "#f44336", shape="text", pos="above", text="WASH")
        thr = ev("THRUST")
        CP.marks(np.full(n, 3.0), thr, "#4caf50", shape="text", pos="above", text="THRUST")
        pr.marks(l, thr, "#4caf50", shape="tri_up", pos="below", size=5.0)     # 価格ペインにも反発の日を
        CP.readout(cp["TERM"], "#ef5350", "VIX/VIX3M")
        CP.readout(cp["PCT20"], "#9598a1", "% >20MA")
        CP.readout(cp["DNUP"], "#f44336", "Dn/Up vol")
        panes.append(CP.d)
    if show.get("pcr") and x.get("pcr") is not None:
        PC = P("pcr", "Put/Call ratio — option volume, nearest 4 expirations (saved daily)", 1.2)
        PC.level(1.0, "#787b86", "1")
        for k_, col in (("SPY_vol", "#2962ff"), ("QQQ_vol", "#ff9800")):
            if k_ in x["pcr"]:
                yv = x["pcr"][k_]
                PC.line(yv, col, k_.replace("_vol", ""), width=1.3)
                PC.marks(yv, np.isfinite(yv), col, shape="dot", pos="at", size=2.0)
        panes.append(PC.d)
    if show.get("pe"):
        PE = P("pe", "P/E — TTM: GAAP EPS of last 4 reported quarters (SEC) · Hindsight fwd: actual EPS of the next 4 quarters "
                     "(SEC) · Forward: NTM estimate (Yahoo, saved daily)", 1.4, decimals=1, floor0=True)
        got = False
        for k_, col, name, w in (("pe_ttm", "#9598a1", "TTM", 1.3), ("pe_hind", "#ff9800", "Hindsight fwd", 1.3),
                                 ("pe_fwd", "#26c6da", "Forward", 1.6)):
            yv = x.get(k_)
            if yv is not None and np.isfinite(yv).any():
                PE.line(yv, col, name, width=w)
                got = True
        if x.get("pe_fwd") is not None and x.get("pe_fwd_n", 0) < 30:   # 保存し始めは点で見えるように
            PE.marks(x["pe_fwd"], np.isfinite(x["pe_fwd"]), "#26c6da", shape="dot", pos="at", size=2.0)
        if not got:
            PE.d["title"] = "P/E — no data yet (needs SEC filings for US stocks; forward estimates are saved from today on)"
        panes.append(PE.d)
    ddd = x.get("dd")
    if show.get("dd") and ddd:
        DD = P("dd", "Distribution Days (25 sessions, IBD rules; incl. stalling days if enabled)", 1.2, decimals=0, floor0=True, fixed=[0, 6])
        for (name, arr), col in zip(ddd.items(), ("#2962ff", "#ff9800", "#e040fb")):
            DD.line(arr, col, name, width=1.6)
        DD.level(5, "#f44336", "5")
        panes.append(DD.d)
    if show.get("naaim") and x.get("naaim") is not None:
        last = x.get("naaim_last")
        NA = P("naaim", "NAAIM Exposure Index (weekly)" + (f"  latest {last}" if last else ""), 1.3)
        NA.line(x["naaim"], "#4dd0e1", "NAAIM", width=1.6)
        NA.line(x["naaim_ma"], "#f7c948", "10w MA", width=1.0, ranged=False)
        NA.level(100, "#f44336", "100")
        NA.level(25, "#4caf50", "25")
        panes.append(NA.d)
    if show.get("nfci", True) and (x.get("nfci") is not None or x.get("nfci_err")):
        last = x.get("nfci_last")
        F = P("nfci", "NFCI (>0 = tighter than average)" + (f"  latest {last}" if last else ""), 1.3, decimals=4)
        F.level(0, "#787b86")
        if x.get("nfci") is not None:
            F.line(x["nfci"], "#e040fb", "NFCI")
        else:
            F.d["title"] = f"NFCI failed: {str(x['nfci_err'])[:160]}"
        panes.append(F.d)
    return panes
