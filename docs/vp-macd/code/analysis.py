"""アブレーション・λ と k の感度・指数別・ブートストラップ・論文の再現。grid.py の後に同じ cwd で実行"""
import pickle, json, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
from bt import *
D = pickle.load(open("data.pkl", "rb"))
R = pd.read_pickle("grid.pkl")
key = ["var", "N", "M", "lag"]
R = R.sort_values(key + ["lam"])
tr, pre, te = "sh|train 2018-22", "sh|pre 2005-17", "sh|test 2023-26/2"
R["plateau"] = R.groupby(key)[tr].transform(lambda s: s.rolling(3, center=True, min_periods=2).mean())
out = {"n_runs": len(R)}

def run(p_fn, lam):
    res = {}
    for s in SYMS:
        df = D[s]; ret, held = daily_returns(df, signals(p_fn(df), lam)); res[s] = (ret, held)
    return res
def msh(res, pn):
    a, b = PERIODS[pn]; return float(np.mean([stats(*res[s], a, b)["sharpe"] for s in SYMS]))
def summarize(res):
    return {pn: {"sharpe": msh(res, pn), **{s: stats(*res[s], *PERIODS[pn]) for s in SYMS}} for pn in PERIODS}

# --- アブレーション（各行の λ は学習期間で選ぶ）
C = lambda df: df["Close"]
def body(k=1.0): return lambda df: df["Close"] + k * (df["Close"] - df["Open"])
def volbody(df):
    rng = df["High"] - df["Low"]; r = ((df["Close"] - df["Open"]) / rng).where(rng > 0, 0.0)
    sd = rng.rolling(20).std(ddof=0) / df["Close"]; return df["Close"] * (1 + sd * r)
def vw(fn, N):
    return lambda df: (fn(df) * df["Volume"]).rolling(N).sum() / df["Volume"].rolling(N).sum()
def written(N=20, M=20):
    return lambda df: pstar(df, "written", N, M, True)
lams = np.round(np.arange(0.60, 1.001, 0.02), 2)
abl = [("MACD (close, λ=1)", C, [1.0]),
       ("MACD + λ", C, lams),
       ("Body: 2C − O, λ=1", body(), [1.0]),
       ("Body: 2C − O + λ  [selected]", body(), lams),
       ("Volatility-scaled body: C(1+σr)", volbody, lams),
       ("Body + volume (VWMA5 of 2C − O)", vw(body(), 5), lams),
       ("Volume only (VWMA20 of close)", vw(C, 20), lams),
       ("Paper Eq. 8 as written (N20, σ20)", written(), lams)]
ab_rows = []
for name, fn, ls in abl:
    cache = {}
    best = None
    for l in ls:
        res = run(fn, l); cache[l] = msh(res, "train 2018-22")
    # 台地（隣の λ との平均）で選ぶ
    keys = list(ls); pl = {l: np.mean([cache[k] for k in keys[max(0,i-1):i+2]]) for i, l in enumerate(keys)}
    lb = max(pl, key=pl.get)
    res = run(fn, lb)
    ab_rows.append({"name": name, "lam": float(lb), **{pn: msh(res, pn) for pn in PERIODS},
                    "trades_test": float(np.mean([stats(*res[s], *PERIODS["test 2023-26/2"])["trades"] for s in SYMS]))})
out["ablation"] = ab_rows

# --- 式ごとのベスト（グリッドから）
best = R.loc[R.groupby("var")["plateau"].idxmax()].sort_values("plateau", ascending=False)
out["grid_best"] = [{k: (v.item() if hasattr(v, "item") else v) for k, v in r.items()}
                    for r in best[key + ["lam", tr, "plateau", pre, te]].to_dict("records")]

# --- λ 感度
out["lam_curve"] = {nm: {pn: [msh(run(fn, l), pn) for l in lams] for pn in PERIODS}
                    for nm, fn in (("MACD", C), ("2C−O", body()))}
out["lams"] = lams.tolist()
# --- k 感度
ks = [0, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0]
out["k_curve"] = {"k": ks, **{pn: [msh(run(body(k), 0.82), pn) for k in ks] for pn in PERIODS}}

# --- 銘柄別
sel, base, basel = run(body(), 0.82), run(C, 1.0), run(C, 0.86)
per = []
for pn, (a, b) in PERIODS.items():
    for s in SYMS:
        per.append({"period": pn, "sym": s, "opt": stats(*sel[s], a, b), "macd": stats(*base[s], a, b), "bh": bh(D[s], a, b)})
out["per_symbol"] = per
# 資産曲線（2005〜）
eq = {}
for s in SYMS:
    r0 = D[s]["Close"].pct_change().fillna(0).loc["2005":]
    eq[s] = {"t": [d.strftime("%Y-%m-%d") for d in r0.index],
             "opt": (1 + sel[s][0].loc["2005":]).cumprod().tolist(),
             "macd": (1 + base[s][0].loc["2005":]).cumprod().tolist(),
             "bh": (1 + r0).cumprod().tolist()}
json.dump(eq, open("equity.json", "w"))

# --- ブロック・ブートストラップ: Sharpe の差（最適化版 − MACD）、4本の平均、検証2期間
rng = np.random.default_rng(0)
def boot(pn, ref, reps=2000, L=20):
    a, b = PERIODS[pn]
    X = {s: (sel[s][0].loc[a:b].to_numpy(), ref[s][0].loc[a:b].to_numpy()) for s in SYMS}
    n = len(next(iter(X.values()))[0]); diffs = []
    for _ in range(reps):
        st = rng.integers(0, n - L, size=n // L + 1); idx = (st[:, None] + np.arange(L)).ravel()[:n]
        d = []
        for s in SYMS:
            x, y = X[s][0][idx], X[s][1][idx]
            d.append(x.mean() / x.std() * np.sqrt(252) - y.mean() / y.std() * np.sqrt(252))
        diffs.append(np.mean(d))
    diffs = np.array(diffs)
    return {"mean": float(diffs.mean()), "lo": float(np.percentile(diffs, 2.5)), "hi": float(np.percentile(diffs, 97.5)),
            "p_le0": float((diffs <= 0).mean())}
out["bootstrap"] = {f"{pn} vs {nm}": boot(pn, ref) for pn in ("pre 2005-17", "test 2023-26/2")
                    for nm, ref in (("MACD", base), ("MACD+λ0.86", basel))}

# --- 論文の再現: 取引回数（2023〜2026/2、論文の指数別 λ）
paper_lam = {"SPY": 0.88, "QQQ": 0.98, "DIA": 0.86}
rep = {}
for s, l in paper_lam.items():
    df = D[s]; a, b = PERIODS["test 2023-26/2"]
    def cnt(p): return stats(*daily_returns(df, signals(p, l)), a, b)["trades"]
    rep[s] = {"paper": {"SPY": 6, "QQQ": 21, "DIA": 13}[s], "written": cnt(pstar(df, "written", 20, 20, True)),
              "baseline_macd": stats(*daily_returns(df, signals(df["Close"], 1.0)), a, b)["trades"],
              "paper_baseline": {"SPY": 40, "QQQ": 35, "DIA": 40}[s]}
out["repro"] = rep
# 値幅の打ち消し: C·σ̂·r = C − O を数値で確認
df = D["SPY"]; rng_ = df["High"] - df["Low"]; ok = rng_ > 0
lhs = (df["Close"] * (rng_ / df["Close"]) * ((df["Close"] - df["Open"]) / rng_))[ok]
out["identity_maxerr"] = float((lhs - (df["Close"] - df["Open"])[ok]).abs().max())
json.dump(out, open("results.json", "w"), indent=1, default=float)
print(json.dumps({k: out[k] for k in ("bootstrap", "k_curve")}, indent=1, default=float))
for r in out["per_symbol"]:
    f = lambda q: f'{q["sharpe"]:.2f}/{q["cagr"]:+.1%}/{q["mdd"]:.0%}/{q["trades"]}'
    print(r["period"], r["sym"], "opt", f(r["opt"]), "macd", f(r["macd"]), "bh", f(r["bh"]))

# 図1 用: 論文の式どおりの P*（SPY、2023-06〜2024-06）
d = D["SPY"].loc["2023-06":"2024-06"]
w = pstar(D["SPY"], "written", 20, 20, True).loc[d.index]
pd.DataFrame({"close": d["Close"], "written": w, "body": 2 * d["Close"] - d["Open"]}).to_csv("pstar_spy.csv")
