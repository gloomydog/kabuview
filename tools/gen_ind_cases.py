"""Rust の ind.rs と Python の spec.py（全部入り）の突き合わせ用データを作る。
    PYTHONPATH=. .venv/bin/python tools/gen_ind_cases.py /tmp/cases.json
    cd rs && MV_IND_CASES=/tmp/cases.json cargo test --release -- --nocapture
（~/.cache/kabuview/prices の保存済みの株価を使う）"""
import json, os, pickle, sys
import numpy as np, pandas as pd
from kabuview import spec, data as D
from kabuview.server import b64f, b64i
P = os.path.expanduser("~/.cache/kabuview/prices")
def load(name):
    with open(f"{P}/{name}.pkl", "rb") as fh:
        d = pickle.load(fh)
    return d if isinstance(d, pd.DataFrame) else d["df"]
ALL = {"ema": "10, 21", "sma": "50,150,200", "bb": True, "bb_params": "20,2.5", "kc": True, "kc_params": "20,1.5",
       "vwap": True, "vwap_anchor": "Session", "atr_len": 14, "atr_mode": "ATR% multiple", "dev_type": "SMA",
       "dev_len": 25, "dev_std": 2, "rsi_len": 14, "rsi_ob": 70, "rsi_os": 30,
       "vpm_n": 20, "vpm_std": 20, "vpm_lambda": 0.82, "vpm_formula": "Optimized",
       "show": {"volume": True, "udvr": True, "dvol": True, "rsi": True, "vpmacd": True, "atr": True, "dev": True, "rs": False,
                "stats": True, "patterns": True, "vmarks": True, "earn": False, "ad": False, "nhnl": False, "nfci": False}}
def v(**kw):
    c = json.loads(json.dumps(ALL)); show = kw.pop("show", {})
    c.update(kw); c["show"].update(show); return c
daily = load("AAPL_1d")
cases = [
    ("AAPL 1D", daily, "1D", v()),
    ("AAPL 1D vwap Week, ATR, dev EMA", daily, "1D", v(vwap_anchor="Week", atr_mode="ATR", dev_type="EMA", dev_std=3, rsi_len=7, vpm_n=10, vpm_std=5, vpm_lambda=1.0, vpm_formula="Paper")),
    ("AAPL 1W", D.from_base(daily, "1W"), "1W", v(vwap_anchor="Month")),
    ("AAPL 1M", D.from_base(daily, "1M"), "1M", v(vwap_anchor="Quarter")),
    ("AAPL 1Y", D.from_base(daily, "1Y"), "1Y", v(vwap_anchor="Year")),
]
for f in sorted(os.listdir(P)):
    if f.endswith("_1d.pkl") and f[:-7] not in ("AAPL",):
        df = load(f[:-4])
        if len(df) > 30:
            cases.append((f"{f[:-7]} 1D", df, "1D", v(kc_params="10", bb_params="bad")))
        if len(cases) > 60: break
for f in ("QQQ_5m", "DELL_15m", "QQQ_15m"):
    try:
        df = load(f); tf = f.split("_")[1]
        cases.append((f, df, tf, v()))
        if tf == "5m":
            cases.append((f + " 1h", D.from_base(df, "1h") if "1h" in getattr(D, "RESAMPLE", {}) else df, tf, v(vwap_anchor="Week")))
    except Exception as e:
        print("skip", f, e, file=sys.stderr)
# 欠損値の入ったデータ
d2 = daily.iloc[-800:].copy()
rng = np.random.default_rng(1)
for col in ("Open", "High", "Low", "Close", "Volume"):
    d2.loc[d2.index[rng.choice(len(d2), 15, replace=False)], col] = np.nan
cases.append(("AAPL with NaN", d2, "1D", v()))
out = []
for name, df, tf, cfg in cases:
    df = df.dropna(how="all")
    n = len(df)
    x = {}
    if tf == "1D":   # サーバー側の項目も混ぜて、並べ方も確かめる
        x["d52h"] = np.linspace(-10, 0, n); x["d52l"] = np.linspace(0, 50, n)
        m = np.zeros(n, bool); m[::37] = True; x["twt"] = m
    full = spec.build(df, tf, "TEST", dict(cfg), x)
    loc = spec.build(df, tf, "TEST", {**cfg, "local_ind": True}, x)
    t = df.index.values.astype("datetime64[s]").astype(np.int64)
    out.append({"name": name, "cfg": cfg, "full": full,
                "data": {"t": b64i(t), **{k[0].lower(): b64f(df[k].to_numpy(float)) for k in ("Open", "High", "Low", "Close", "Volume")},
                         "panes": loc, "meta": {"symbol": "TEST", "tf": tf}}})
json.dump(out, open(sys.argv[1], "w"))
print(len(out), "cases")
