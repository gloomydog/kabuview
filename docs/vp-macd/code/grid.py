"""1段目の格子（1,441 通り）。data.pkl（価格）と grid.pkl（結果）を cwd に書く"""
import pickle, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
from bt import *

D = load()
pickle.dump(D, open("data.pkl", "wb"))
lams = np.round(np.arange(0.80, 1.001, 0.02), 2)
grid = [("close", 1, 20, False)]
for var in ("vwma", "written", "p1sr", "2c-o", "p1r"):
    for N in (1, 3, 5, 10, 20, 40):
        if var == "vwma" and N == 1:
            continue
        for M in ((10, 20, 60) if var in ("written", "p1sr", "p1r") else (20,)):
            for lag in (False, True):
                grid.append((var, N, M, lag))
rows = []
for var, N, M, lag in grid:
    ps = {s: pstar(D[s], var, N, M, lag) for s in SYMS}
    for lam in lams:
        rec = {"var": var, "N": N, "M": M, "lag": lag, "lam": lam}
        for s in SYMS:
            ret, held = daily_returns(D[s], signals(ps[s], lam))
            for pn, (a, b) in PERIODS.items():
                x = stats(ret, held, a, b)
                for k in ("sharpe", "cagr", "mdd", "trades", "expo"):
                    rec[f"{s}|{pn}|{k}"] = x[k]
        rows.append(rec)
R = pd.DataFrame(rows)
for pn in PERIODS:
    R[f"sh|{pn}"] = R[[f"{s}|{pn}|sharpe" for s in SYMS]].mean(axis=1)
    R[f"tr|{pn}"] = R[[f"{s}|{pn}|trades" for s in SYMS]].mean(axis=1)
R.to_pickle("grid.pkl")
print(len(R), "runs")
