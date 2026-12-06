"""図の作成: python figs.py ja|en <出力フォルダ>（analysis.py の出力がある cwd で）"""
import json, sys
import numpy as np, pandas as pd, matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
lang, outdir = sys.argv[1], sys.argv[2]
plt.rcParams.update({"font.family": "Noto Sans CJK JP", "font.size": 9, "axes.spines.top": False,
                     "axes.spines.right": False, "axes.grid": True, "grid.alpha": 0.25, "figure.dpi": 150})
R = json.load(open("results.json")); E = json.load(open("equity.json"))
J = lang == "ja"
P = ["pre 2005-17", "train 2018-22", "test 2023-26/2"]
PL = (["2005–17（検証）", "2018–22（選択）", "2023–26/2（検証）"] if J else ["2005–17 (holdout)", "2018–22 (selection)", "2023–Feb 2026 (holdout)"])
COL = ["#7f8c8d", "#2962ff", "#ff9800"]

# 1 アブレーション
ab = R["ablation"]
names_ja = {"MACD (close, λ=1)": "MACD（終値, λ=1）", "MACD + λ": "MACD + λ", "Body: 2C − O, λ=1": "実体 2C−O, λ=1",
            "Body: 2C − O + λ  [selected]": "実体 2C−O + λ【採用】", "Volatility-scaled body: C(1+σr)": "ボラ調整した実体 C(1+σr)",
            "Body + volume (VWMA5 of 2C − O)": "実体 + 出来高（2C−O の VWMA5）", "Volume only (VWMA20 of close)": "出来高のみ（終値の VWMA20）",
            "Paper Eq. 8 as written (N20, σ20)": "論文の式 (8) そのまま（N20, σ20）"}
fig, ax = plt.subplots(figsize=(7.2, 3.6))
y = np.arange(len(ab))
for k, (p, lab, c) in enumerate(zip(P, PL, COL)):
    ax.barh(y + (k - 1) * 0.26, [a[p] for a in ab], height=0.25, color=c, label=lab)
ax.set_yticks(y, [(names_ja[a["name"]] if J else a["name"]) + f"  (λ {a['lam']:.2f})" for a in ab])
ax.invert_yaxis(); ax.axvline(0, color="k", lw=0.6)
ax.set_xlabel("4本平均の年率 Sharpe" if J else "Annualized Sharpe, mean of 4 ETFs")
ax.legend(loc="lower right", fontsize=7.5, frameon=False)
fig.tight_layout(); fig.savefig(f"{outdir}/fig_ablation.png"); plt.close(fig)

# 2 λ 感度
lams = R["lams"]
fig, axs = plt.subplots(1, 3, figsize=(7.2, 2.4), sharey=True)
for ax, p, lab in zip(axs, P, PL):
    for nm, c in (("MACD", "#7f8c8d"), ("2C−O", "#2962ff")):
        ax.plot(lams, R["lam_curve"][nm][p], color=c, lw=1.6, label=("MACD（終値）" if J and nm == "MACD" else nm))
    ax.axvline(0.82, color="#e53935", lw=0.8, ls="--")
    ax.set_title(lab, fontsize=8.5); ax.set_xlabel("λ")
axs[0].set_ylabel("Sharpe"); axs[0].legend(frameon=False, fontsize=7.5)
fig.tight_layout(); fig.savefig(f"{outdir}/fig_lambda.png"); plt.close(fig)

# 3 実体の重み k
K = R["k_curve"]
fig, ax = plt.subplots(figsize=(4.6, 2.6))
for p, lab, c in zip(P, PL, COL):
    ax.plot(K["k"], K[p], marker="o", ms=3, color=c, label=lab)
ax.axvline(1.0, color="#e53935", lw=0.8, ls="--")
ax.set_xlabel("k（P* = C + k(C − O)）" if J else "k  (P* = C + k(C − O))"); ax.set_ylabel("Sharpe")
ax.legend(frameon=False, fontsize=7)
fig.tight_layout(); fig.savefig(f"{outdir}/fig_k.png"); plt.close(fig)

# 4 資産曲線
fig, axs = plt.subplots(2, 2, figsize=(7.2, 4.6), sharex=True)
for ax, s in zip(axs.ravel(), ["SPY", "QQQ", "DIA", "IWM"]):
    e = E[s]; t = pd.to_datetime(e["t"])
    ax.axvspan(pd.Timestamp("2018-01-01"), pd.Timestamp("2023-01-01"), color="#2962ff", alpha=0.07)
    ax.plot(t, e["bh"], color="#bdbdbd", lw=1.0, label="買い持ち" if J else "Buy & hold")
    ax.plot(t, e["macd"], color="#7f8c8d", lw=1.0, label="MACD")
    ax.plot(t, e["opt"], color="#2962ff", lw=1.2, label="2C−O + λ0.82")
    ax.set_yscale("log"); ax.set_title(s, fontsize=9)
    from matplotlib.ticker import FuncFormatter, NullFormatter
    ax.yaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:g}×")); ax.yaxis.set_minor_formatter(NullFormatter())
axs[0, 0].legend(frameon=False, fontsize=7)
fig.text(0.5, 0.005, ("青い帯 = パラメータ選択に使った期間（2018–22）" if J else "Shaded = selection period (2018–22)"), ha="center", fontsize=7.5)
fig.tight_layout(rect=(0, 0.03, 1, 1)); fig.savefig(f"{outdir}/fig_equity.png"); plt.close(fig)

# 5 論文の式の P*
d = pd.read_csv("pstar_spy.csv", index_col=0, parse_dates=True)
fig, ax = plt.subplots(figsize=(7.2, 2.4))
ax.plot(d.index, d["close"], color="#7f8c8d", lw=1.0, label="SPY 終値" if J else "SPY close")
ax.set_ylabel("$")
ax2 = ax.twinx(); ax2.plot(d.index, d["written"], color="#e53935", lw=1.0, label="論文の式の P*（右軸）" if J else "P* by Eq. 8 as written (right)")
ax2.axhline(0, color="#e53935", lw=0.5, ls=":"); ax2.spines["right"].set_visible(True); ax2.grid(False)
h1, l1 = ax.get_legend_handles_labels(); h2, l2 = ax2.get_legend_handles_labels()
ax.legend(h1 + h2, l1 + l2, frameon=False, fontsize=7.5, loc="upper left")
fig.tight_layout(); fig.savefig(f"{outdir}/fig_pstar.png"); plt.close(fig)
print("figs ok", lang)
