# KabuView

A stock charting app for Linux.
The UI and chart rendering are written in Rust (egui). Data fetching and indicator math run in Python, and the heavy breadth aggregation runs in a small Rust library.
It covers the indicators used in US growth-stock trading (O'Neil / CAN SLIM, Minervini, Stockbee, etc.). It also includes market breadth indicators such as NFCI, Net New High/Low, and NAAIM for judging the overall market.

---

![](images/image.png)

![](images/image2.png)

## Contents

1. [Setup and launch](#1-setup-and-launch)
2. [Screen and controls](#2-screen-and-controls)
3. [Timeframes, multi-chart, sync](#3-timeframes-multi-chart-sync)
4. [Drawing tools](#4-drawing-tools)
5. [Indicators (calculation and background)](#5-indicators-calculation-and-background)
6. [Market, Screener, Groups](#6-market-screener-groups)
7. [Watchlists, Export, NAAIM entry](#7-watchlists-export-naaim-entry)
8. [Data sources and refresh](#8-data-sources-and-refresh)
9. [File locations](#9-file-locations)
10. [Architecture and building](#10-architecture-and-building)
11. [Troubleshooting](#11-troubleshooting)
12. [License](#12-license)

---

## 1. Setup and launch

Requirements: Linux x86_64 (glibc 2.43+), X11 or Wayland, OpenGL, and Python 3.11+.

```bash
sudo apt install python3-venv          
python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
./run.sh            # launch (live data)
./run.sh --demo     # launch with synthetic data, no network needed
```

- `run.sh` starts the bundled prebuilt binary `bin/kabuview-rs`, which spawns the Python data server (`.venv/bin/python -m kabuview.server`) in the background. You don't need Rust installed.
- To use a different Python: `KABUVIEW_PYTHON=/path/to/python ./run.sh`

### Desktop icon

```bash
./install_desktop.sh              # add KabuView to the app menu and the desktop
./install_desktop.sh --menu-only  # app menu only
```

No sudo needed. Run it again if you move this folder. `uninstall.sh` removes the icons.

### Uninstall

```bash
./uninstall.sh --dry-run   # list what would be removed
./uninstall.sh             # remove caches, settings, saved data, screenshots, .venv and build outputs (asks first)
```

Options: `-y` (no prompt), `--keep-config` (keep settings, drawings, watchlists and saved forward EPS), `--keep-screenshots`, `--yfinance-cache` (also remove `~/.cache/py-yfinance`, shared with other yfinance users), `--purge` (also delete this folder, sources and `.git` included).

---

## 2. Screen and controls

```
┌ Toolbar row 1: Watchlist / Market / Screener / Groups | symbol | timeframe | Ext | Indicators | Layout | Sync | Refresh | Export | Screenshot
├ Toolbar row 2: drawing tools | This TF only | Clear
├ Left: watchlist ┬ Center: charts (price pane + lower panes) ┬ Right: Market / Screener / Groups
└ Status bar (loading state, warnings, compute backend)
```

### Mouse

| Action | Effect |
|---|---|
| Drag the chart | Scroll horizontally. If the pane's price axis is set manually, you can also pan vertically |
| Wheel | Zoom the time axis around the cursor. Shift+wheel scrolls horizontally |
| Drag or wheel on the price axis | Scale vertically. Double-click the axis to go back to auto |
| Double-click the chart | Reset the visible range and the vertical scale |
| Drag a pane divider | Resize panes. Double-click a divider to reset |
| Click a legend name | Show or hide that series |
| × at the left of a legend | Close that pane |

### Keyboard

| Key | Effect |
|---|---|
| Type letters/digits | Goes into the symbol box; Enter opens the symbol. While typing, suggestions appear (ticker prefix matches, largest market cap first, then name matches); pick with ↑↓ + Enter or click (e.g. `CR` → CRWD, CRM, CRH, CRWV, CRDO…) |
| ↓ / Space | Next symbol in the list you last opened a symbol from (watchlist, Screener, or a Groups member list) |
| ↑ / Shift+Space | Previous symbol |
| F5 | Re-fetch the latest data |
| Ctrl+Z / Ctrl+Y | Undo / redo drawings (per symbol, up to 100 steps) |
| Delete | Delete the selected drawing |
| Esc | Cancel the drawing tool |
| Ctrl+Shift+S | Screenshot to `~/Pictures/KabuView/` |

- **Crosshair:** the axes show the date (with weekday) and the value at the cursor. The legend shows the values of the bar under the cursor.
- **Line hover:** touch a moving average, VWAP, Bollinger/Keltner band or any other line and it glows, with its name, value and a short description next to the cursor.
- **Watermark:** the symbol and timeframe appear faintly behind the price pane. Toggle it in Indicators → Appearance.
- Legends wrap onto more lines when they don't fit.

---

## 3. Timeframes, multi-chart, sync

- **Timeframes:** 5m / 15m / 30m / 1h / 4h / 1D / 1W / 1M / 1Q / 1Y.
  - 1W, 1M, 1Q and 1Y are built from daily bars; 4h is built from 1h bars. Weeks start on Monday.
  - Yahoo limits intraday history (60 days for 5m, 15m and 30m; 2 years for 1h). Fetched bars are cached and appended to, so the history grows the longer you use the app.
- **Ext (extended hours):** adds pre-market (4:00–9:30 ET) and after-hours (16:00–20:00 ET) bars to intraday charts.
  - Extended-hours bars have a gray background.
  - 4h bars are cut at 4:00 / 8:00 / 12:00 / 16:00.
  - Daily and higher timeframes use regular hours only.
- **Layout:** 1, 2 side-by-side, 2 stacked, 3, or 4 (2×2).
  - Each chart has its own symbol, timeframe and indicators.
  - Toolbar actions apply to the chart you clicked last (blue border).
- **Sync:**
  - Charts on the same timeframe show exactly the same range. Charts on different timeframes align only their right-edge time.
  - The crosshair is synced too. Price axes stay independent.
- **Per-chart indicator settings:** "Copy Overlays/Panes to all charts" in the settings window copies one chart's settings to every chart.

---

## 4. Drawing tools

| Tool | Usage / what it shows |
|---|---|
| Trend / Arrow / Ray | Click two points. Ray extends to the right edge; Arrow adds an arrowhead at the second point |
| H-Line / V-Line | Click one point. The horizontal line gets a price-axis label; the vertical line snaps to a bar and gets a date label |
| Fib | Retracement with point 1 = 1 and point 2 = 0 (levels 0 / 0.236 / 0.382 / 0.5 / 0.618 / 0.786 / 1) |
| Zone | Rectangle from two corners |
| Range | Price change, % change, bar count, duration and ATR multiple between two points |
| Risk | Position-size calculator (see below) |
| Text | Text at the clicked point (double-click to edit) |
| AVWAP | Anchored VWAP accumulated from the clicked bar (see below) |

- **Editing a drawing:**
  - Drag a drawing to move it; drag its handles to reshape it.
  - Right-click for numeric coordinate editing, color, timeframe visibility, and delete.
- **Lower panes:** you can draw in lower panes too (RSI, volume, RS, …). A drawing is stored in the scale of the pane it was started in and shown there. AVWAP and Risk are price-pane only.
- **Timeframe visibility (per drawing):** choose All, this timeframe only, Intraday (5m–4h), Daily+ (1D–1Y), or individual checkboxes. With "This TF only" on in the drawing toolbar, new drawings show only on the current timeframe.
- **Storage:** drawings are saved per symbol and anchored to time and price. They appear in the same place in other charts and timeframes of the same symbol.

### Risk (position sizing)

Click the entry price first, then the stop price.

- Risk per share = |entry − stop|.
- Dollar risk = account size × risk % per trade. Set both in Indicators → Risk.
- Shares = floor(dollar risk ÷ risk per share). Also shown: position value = shares × entry, and its share of the account.
- The stop distance is shown as a %, as a multiple of ATR(14), and as a multiple of ADR%. Lines are drawn at the 1R / 2R / 3R targets.
- A stop above the entry is treated as a short.

**Background:** this is fixed-fractional risk. Every loss is capped at the same fraction of the account (e.g. 0.5–1%), so a wider stop means fewer shares. Comparing the stop distance with ATR or ADR shows whether a stop is too tight or too loose for the stock's normal movement.

---

## 5. Indicators (calculation and background)

Toggle indicators in Indicators (the settings window) → Overlays / Panes. Indicators that need only OHLCV (moving averages, BB, Keltner, VWAP, ADR%, VCP, volume, RSI, ATR, MA deviation, ...) are computed in the UI (`rs/src/ind.rs`), so changing their settings applies instantly without asking the server. RS, earnings, 52-week distances and breadth come from Python (`kabuview/spec.py`, `indicators.py`). Both use the same formulas (checked by a comparison test).

### 5.1 Price-pane overlays

**EMA (exponential moving average)**
- **Calculation:** α = 2/(n+1), EMAₜ = α·Cₜ + (1−α)·EMAₜ₋₁.
  - It starts from the first bar, like TradingView's `ta.ema`, so it shows up even on recent IPOs.
  - Several lengths can be given, comma-separated (e.g. `10,21`).
- **Background:** an average that weights recent prices more. With growth stocks, the 10- and 21-day EMAs are common pullback references during uptrends.

**SMA (simple moving average)**
- **Calculation:** the mean of the last n closes. Hidden until n bars exist.
- **Background:** the 50-, 150- and 200-day lines are used for trend qualification (Minervini's Trend Template) and are widely watched as institutional support.

**Keltner Channels**
- **Calculation:** middle = EMA(n); bands = middle ± k × ATR(m) (RMA). Defaults 20, 2, 10 (same as TradingView). The setting is "length, k, ATR length".
- **Background:** an ATR-based envelope, smoother than Bollinger Bands. Bollinger Bands inside the Keltner Channel is the classic squeeze (TTM Squeeze).

**Bollinger Bands**
- **Calculation:** middle = SMA(n); bands = middle ± k × population standard deviation over n. Defaults: 20, 2.
- **Background:** the band width follows volatility. A breakout after the bands narrow (a squeeze) is the usual setup to watch.

**VWAP**
- **Calculation:** typical price TP = (H+L+C)/3; VWAP = Σ(TP × volume) ÷ Σ volume.
  - It resets each Session / Week / Month / Quarter / Year.
- **Background:** the average cost of everyone who traded in that period. Price above VWAP means buyers are in control.

**AVWAP (Anchored VWAP) / AVWAP from earnings**
- **Calculation:** VWAP accumulated from a chosen bar. The anchor is the bar you click with the AVWAP tool, or the latest earnings date.
- **Background:** the average cost of buyers since a key event (earnings, a gap, a high or a low). These lines often act as support or resistance.

**ADR% and distance from the 52-week high/low** (shown in the legend)
- **ADR%** = mean(high ÷ low − 1) × 100 over 20 bars.
  - This is the typical daily range.
  - Useful for sizing stops and comparing how much stocks move.
- **52wH% and 52wL%:**
  - 52wH% = close ÷ 52-week high − 1; 52wL% = close ÷ 52-week low − 1.
  - Computed on 252 daily bars, with at least 200 required, then mapped to each bar.
  - These check two Trend Template rules in numbers: within 25% of the high, and at least 30% above the low.

**Pocket Pivot (blue ▲)**
- **Calculation:** an up day whose volume exceeds the largest down-day volume of the prior 10 days.
- **Background:** Gil Morales and Chris Kacher's early buy signal inside a base. It shows buying demand overpowering recent selling volume.

**Volume dry-up (orange dot in the volume pane)**
- **Calculation:** the lowest volume of the last 10 bars, and below 60% of the prior 50-bar average.
- **Background:** selling has dried up on a pullback. It typically appears in the final contraction of a VCP.

**VCP contractions (orange dotted lines with depth %, on 1D / 1W)**
- **Calculation:**
  - Swing highs and lows come from a ZigZag. The reversal threshold is max(4%, min(15%, 2 × ADR%)).
  - The base starts at the highest swing high of the last 120 bars (60 on weekly).
  - Up to 6 high-to-low pullbacks from that point are drawn.
  - If the last three pullbacks shrink in turn, the info box shows "VCP".
- **Background:** Mark Minervini's Volatility Contraction Pattern.
  - Pullbacks that shrink (e.g. 25% → 12% → 6%) show supply being absorbed.
  - The high of the last small contraction is the pivot (the buy point).

**3WT (3 Weeks Tight)**
- **Calculation:** a week whose close is within ±1.5% of the prior week's close, two weeks in a row, so three weekly closes are nearly equal. It is marked on the last day of that week.
- **Background:** an O'Neil / IBD pattern. Institutions are holding rather than selling, and the high of the tight area acts as a buy point.

**Inside bar (gray dot, last 120 bars)**
- **Calculation:** high ≤ previous high and low ≥ previous low.
- **Background:** range contraction; a quick check for tight price action.

**Earnings (E marker at the bottom, info box at top right)**
- **What is shown:**
  - An "E" on each earnings date.
  - The next earnings date (orange when within 14 days).
  - EPS and revenue year-over-year growth for the last 4 quarters, and the last surprise.
  - "accelerating" when growth has risen three quarters in a row.
- **Data:**
  - EPS and revenue come from SEC EDGAR (10-Q / 10-K XBRL, GAAP diluted EPS).
  - Q4 = full year − (Q1+Q2+Q3).
  - The year-ago quarter is the one whose period end is about one year earlier (±25 days).
  - Stocks not in SEC data fall back to Yahoo (adjusted EPS). The info box shows the source.
- **Background:**
  - These check CAN SLIM's C (latest quarterly EPS +25% or more) and A (annual growth), along with revenue growth and acceleration.
  - GAAP EPS includes one-off items, so growth rates can differ from the adjusted EPS that IBD and others use.

### 5.2 Stock lower panes

**Volume / RVOL**
- **Calculation:**
  - Volume with its 50-day average. Up days are green, down days red.
  - RVOL = volume ÷ the average of the prior 50 bars (shown in the legend).
- **Background:** a breakout ideally comes on volume at least 1.5× the average.

**Dollar Volume:** close × volume, with its 50-day average. A liquidity check: can institutions trade the stock at size?

**RS Rating (IBD style)**
- **Calculation:**
  - Score = 0.4 × C/C₆₃ + 0.2 × C/C₁₂₆ + 0.2 × C/C₁₈₉ + 0.2 × C/C₂₅₂. This is a one-year return with the latest quarter double-weighted.
  - Each score is ranked against the breadth universe: every stock on the selected exchanges, after the price and SPAC filters.
  - With p = the fraction of stocks scoring lower, Rating = floor(p × 99) + 1, giving 1–99.
  - Computed on daily bars and mapped to other timeframes by date. Reference lines at 70 and 90.
- **Background:** relative strength against the whole market. O'Neil looks for 80+, and Minervini's Trend Template requires 70+.

**RS Line / Mansfield RS** (switch between the two RS modes)
- **RS Line** = close ÷ benchmark (SPY by default).
  - A blue dot marks an RS new high over the lookback (252 bars on daily, 52 on weekly).
  - An RS Line making a new high before price does is a strong sign.
- **Mansfield RS** = (RS Line ÷ SMA(RS Line, n) − 1) × 100.
  - Above 0 means the stock is outperforming the benchmark.
  - Used in Stan Weinstein's stage analysis.

**ATR / ATR% multiple**
- **ATR:**
  - True Range = max(H−L, |H−prev C|, |L−prev C|).
  - ATR smooths it with Wilder's RMA, seeded with the simple mean of the first n values (same as TradingView).
  - The legend shows ATR% = ATR ÷ close.
- **ATR% multiple (default):**
  - = % distance from the 50-day SMA ÷ ATR% (jfsrev / Fred6724).
  - Orange at 7×, red at 10× and above.
- **Background:** dividing the distance from the moving average by the stock's normal daily range lets you compare stocks. Readings beyond 7–10× mean the stock is extended, a common cue to take partial profits.

**MA Deviation (daisuke_gewinn / trendfirst version)**
- **Calculation:**
  - Deviation = close ÷ MA × 100 − 100. The MA is an SMA or EMA, 25 by default.
  - Center line = SMA of the deviation over (length × σ) bars.
  - Bands = center ± σ × population standard deviation over the same window (σ = 2 by default).
  - Area above the upper band is filled red; area below the lower band is filled green.
- **Background:** compares today's deviation from the MA with the stock's own history of deviations. Readings outside the bands are statistically stretched, and mean reversion (a pullback or bounce) becomes more likely.

**RSI**
- **Calculation:** gains and losses are each smoothed with Wilder's RMA(n); RSI = 100 − 100 ÷ (1 + avg gain ÷ avg loss). Default 14 (same as TradingView `ta.rsi`). Lines at 70 / 50 / 30 (overbought / oversold levels are configurable).
- **Background:** momentum. Above 70 is overbought, below 30 oversold; in strong uptrends 40–50 tends to hold on pullbacks.

**VP-MACD (volume-price-adjusted MACD)**
- **Calculation:** MACD(12, 26, 9) of an adjusted price P* instead of the close. Two formulas (Indicators → Panes):
  - **Optimized** (default): P* = 2·Close − Open = Close + (Close − Open). This is the paper's P·(1 + σ·r) with σ taken as the bar's own range ÷ close; neither volume nor volatility is left (the range cancels: C·σ̂·r = C − O). λ = 0.82.
  - **Paper** (Lin et al. 2026, arXiv:2604.26063, Eq. 8–10 as written): σᵢ = population STD of (High − Low) over the last σ bars ÷ Close; rᵢ = (Close − Open) ÷ (High − Low); P*ₜ = Σ Closeᵢ·Volumeᵢ·σᵢ·rᵢ ÷ Σ Volumeᵢ over the previous N bars. N and σ aren't given in the paper (default 20). Because rᵢ is signed, this P* swings around 0 instead of tracking price.
  - Marks (long-only, as in the paper): buy ▲ when VP-MACD crosses above λ × Signal while flat; sell ▼ when it crosses below the plain Signal while long. The dashed line is λ × Signal.
- **How the Optimized setting was chosen:** daily SPY / QQQ / DIA / IWM, next-open execution, 4 bp per side. The formula (as written, P·(1+σr), volume-weighted close, 2C−O, plain close), N, σ window, today included or not, and λ (0.60–1.00) were chosen on 2018–2022 only, using the mean Sharpe over the 4 ETFs averaged over neighbouring λ. Then checked on 2005–2017 and 2023–Feb 2026. Mean Sharpe (train / 2005–17 / 2023–26): Optimized 0.85 / 0.40 / 0.58, MACD + λ 0.86 0.63 / 0.36 / 0.57, plain MACD 0.48 / 0.38 / 0.35, paper formula (N 20, σ 20, λ 0.88) 0.16 / 0.39 / 0.39. Volume weighting did not help in any form. None of the out-of-sample differences is statistically significant (block bootstrap); see the report [docs/vp-macd/vp-macd_en.pdf](docs/vp-macd/vp-macd_en.pdf).
- **Background:** adding the candle body pushes the input further in the direction the day closed, so crosses come a little earlier, and λ < 1 relaxes the entry (earlier while Signal > 0, later while Signal < 0). As a stand-alone long/flat rule it still trailed buy-and-hold in 2005–17 and 2023–26 (lower drawdowns, lower return); treat it as a better-timed MACD, not a replacement for holding.

**Up/Down Volume Ratio (50-day)**
- **Calculation:** total volume on up days ÷ total volume on down days over 50 days. Baseline at 1.
- **Background:** IBD's Up/Down Volume Ratio. Above 1 means more volume on up days, a sign of institutional accumulation.

**P/E (TTM · hindsight forward · forward)**
- **Forward** (cyan): price ÷ NTM consensus EPS. NTM = this fiscal year's and next fiscal year's estimates, weighted by how much of this fiscal year has passed (Yahoo). The source has no history, so the estimates are saved once a day for every stock in the watchlists and for any stock opened with this pane on; the line grows from the day saving started.
- **TTM** (grey): price ÷ GAAP diluted EPS of the last 4 quarters that had been reported by that day (SEC). Each quarter counts from its release date (8-K Item 2.02), or from its 10-Q / 10-K filing date if no release is found, so nothing is used before it was public. The latest quarter appears once its 10-Q / 10-K is in SEC's XBRL data.
- **Hindsight forward** (orange): price ÷ the actual GAAP EPS of the next 4 quarters that hadn't been reported yet on that day. This is the forward P/E the stock would have had if the estimates had been exactly right. It ends about a year before today, because those quarters haven't been reported yet.
- **Adjustments:** SEC EPS is converted to today's share count (each value is divided by the splits after its filing date). Prices have the dividend adjustment taken back out (split adjustment only), so old P/Es aren't understated for dividend payers. Negative EPS is left blank.
- **Background:** Yahoo's estimates are adjusted (non-GAAP), while SEC figures are GAAP, so companies with large stock-based compensation or one-off items show Forward below TTM / Hindsight. Compare each line with its own history, not with the other lines.

### 5.3 Market breadth and conditions

The universe is the common stock on the exchanges chosen in Indicators → Breadth (NASDAQ / NYSE / AMEX / CUSTOM). ETFs, warrants, preferreds and similar are excluded. The default filters (adjustable) are previous close > $2, dollar volume > $10,000, and no SPACs.

**A/D Line**
- **Calculation:** the running total of (advancers − decliners).
- **Background:** if the index makes new highs while the A/D Line lags (a divergence), the rally is concentrated in a few large caps.

**Net New Highs/Lows** (same method as Fred6724's TradingView script)
- **Calculation:**
  - New high = today's high ≥ the highest high of the previous (length − 1) bars. New lows work the same way.
  - Lengths: 1M = 21, 3M = 63, 6M = 126, 52W = 252 bars.
  - Net = new highs − new lows.
  - The background turns green after 3 straight days (configurable) of positive Net, red after 3 of negative.
  - "of N" in the legend is that day's universe size.
- **Background:** the more stocks make new highs, the broader the advance. Rising new lows while the index climbs is a warning.

**McClellan Oscillator / Summation Index** (ratio-adjusted)
- **Calculation:**
  - RANA = (advancers − decliners) ÷ (advancers + decliners) × 1000.
  - Oscillator = EMA19(RANA) − EMA39(RANA).
  - Summation = running total of the Oscillator.
- **Background:** breadth momentum, the gap between short- and medium-term trends. Normalizing by issue count keeps it comparable as the universe changes. Watch the Oscillator's zero crosses and the Summation's direction.

**Cumulative Net New Highs−Lows**
- **Calculation:** the running total of 52-week Net NH−NL, with a 20-day average.
- **Background:** the line above its average means new highs are dominating.

**4% Breadth / 4% Breadth ratio** (Stockbee)
- **Calculation:**
  - Up count = stocks up ≥ 4% on higher volume than the prior day. Down count = stocks down ≤ −4%.
  - Ratio = up ÷ down, summed over 5 and 10 days. Lines at 1, 2 and 0.5.
- **Background:** counts stocks making momentum moves. Repeated days with 300–500+ up stocks mean a strong market; a ratio above 2 marks a short-term up phase.

**% of stocks above MA (20 / 40 / 50 / 200)**
- **Calculation:** the share of stocks (among those with enough history) closing above their n-day SMA.
- **Background:**
  - The 40-day version matches Worden's T2108. Below 20% is oversold, above 80% overbought.
  - The 200-day version shows the long-term backdrop.

**Up / Down Volume (whole market)**
- **Calculation:** total volume of advancing stocks (green) and of declining stocks (red), with their ratio and the 10-day ratio.
- **Background:** breadth by volume. Days with a ratio of 9× or more (90% up days) tend to mark reversals after capitulation.

**Zweig Breadth Thrust**
- **Calculation:** 10-day EMA of advancers ÷ (advancers + decliners). "THRUST" marks the day it crosses above 0.615 after being below 0.40 within the last 11 bars.
- **Background:** Martin Zweig's signal. Swinging from oversold to most stocks advancing in about 10 days is rare, and typically seen early in new bull markets.

**Distribution Days** (NASDAQ Composite, SPY, QQQ)
- **Calculation:**
  - A DD is a day when the index falls 0.2% or more on higher volume than the prior day.
  - DDs are counted over the last 25 sessions. A DD drops off once the index closes 5% above that day's close.
  - Reference line at 5.
  - Stalling days also count as DDs (toggle in the Breadth tab): an up day of less than +0.4% on higher volume, closing in the lower half of its range, within 3% of the 25-day high, where buying stalls near the highs.
- **Background:** O'Neil's market-direction tool, counting days of institutional selling. A cluster of 4–6 or more warns of a top.

**NAAIM Exposure Index**
- **What it is:**
  - The average equity exposure reported by active managers in the National Association of Active Investment Managers.
  - Weekly, as of Wednesday's close, published Thursday.
  - Shown with a 10-week average and lines at 100 and 25.
  - History from 2006 is bundled; later weeks are entered by hand (section 7).
- **Background:** a contrarian gauge. Around 100 means excessive bullishness, around 25 excessive pessimism, and reversals often follow.

**NFCI** (Chicago Fed National Financial Conditions Index, weekly)
- Above 0 means tighter-than-average financial conditions; below 0, looser. A rising NFCI means credit and funding conditions are deteriorating.

**VIX (with VIX3M)**
- **What it is:** 30-day expected volatility implied by S&P 500 options. Lines at 20 and 30; the legend shows VIX ÷ VIX3M.
- **Background:** the "fear gauge". VIX/VIX3M above 1 (an inverted term structure, i.e. backwardation) signals acute short-term stress, often late in a selloff.

**Leader Health**
- **What it is:** leaders = stocks whose RS score is in the top 20% of the universe that day (≈ RS Rating 80+, ranked per exchange). The pane shows the share of leaders above their 20- and 50-day MAs (cyan, blue) against the whole market's % above 50MA (grey dashed). Stretches where the spread (leaders − market) is in the top 25% of the past year are shaded orange. The legend shows the spread, the number of leaders, and Breaks: leaders that closed above the 50-day MA the day before and below it today, on volume at least 1.5× the prior 50-day average. "BRK" marks the first day on which the last 5 days' breaks reach 6% of the leaders.
- **Background:** flags a narrow market, where leaders hold up but the rest don't follow. On NASDAQ data for 2017–2026, days in the top-quartile spread were followed by an average 20-day SPY return of −0.06%, against +1.64% on other days. The average worst drawdown within 20 days was −3.7%, against −2.2%. BRK marks choppy stretches with deeper drawdowns, although the 20-day returns that follow are not worse.

**Fear × Damage**
- **What it is:** Fear = VIX percentile over the past year (0–100); Health = % above 50MA. Both are split at 50 and the background is shaded by quadrant. Green = Healthy (low fear, little damage). Blue = Fear without damage. Orange = Capitulation zone (high fear, heavy damage). Red = Complacent damage (low fear, heavy damage). The current quadrant is shown top right.
- **Background:** shows when fear and actual damage disagree. Over 2017–2026, "Fear without damage" was the best quadrant: the average 20-day SPY return was +1.7%, with 77% of those returns positive, against +1.2% for all days. Treating "Complacent damage" as a topping warning did not hold up in this sample (+1.0% average 20-day return).

**Capitulation → Thrust**
- **What it is:** the three washout conditions are VIX/VIX3M > 1, % above 20MA < 15%, and down volume ÷ up volume ≥ 4. Bars show how many conditions are met each day (0–3). "WASH" marks a day on which all three have occurred within 3 days; only the first day of a run is marked. "THRUST" marks the first day within the next 10 sessions on which up volume ÷ down volume ≥ 3 and the number of 4% gainers is at least 2× its prior 20-day average. A green triangle also appears on the price pane.
- **Background:** confirms a rebound after capitulation with volume and breadth, like a breadth-based follow-through day. On NASDAQ data for 2017–2026 it fired 12 times. The 20-day SPY return was positive 9 times, averaging +2.9%. It caught the March 2020 and April 2025 lows, but also fired on bear-market rallies in 2022. Treat it as a guide, since the sample is small.

**Put/Call ratio (SPY, QQQ)**
- **Calculation:** put volume ÷ call volume across the nearest 4 expirations (yfinance option chains).
  - History isn't available from the source, so one snapshot per day is saved at startup to build it.
- **Background:** a contrarian gauge. A high ratio (heavy put buying) means pessimism, which tends to peak near bottoms.

---

## 6. Market, Screener, Groups

These are side panels on the right; toggle them from the toolbar.

### Market
- **Index table** (SPY / QQQ / NASDAQ Composite / IWM / DIA):
  - Close and daily change.
  - Whether price is above the 21 EMA and the 50- and 200-day lines (+ / −).
  - Distance from the 50-day line, and the Distribution Day count.
  - Click a row to open its chart.
- **Breadth summary:**
  - % above 20/50/200MA, with the change from 5 days ago.
  - New highs / new lows, the 10-day average of Net NH−NL, and the 3-day streak signal.
  - Advancers/decliners and their ratio; the A/D Line's 10-day change.
  - McClellan; the 10-day change of Cumulative NH−NL.
  - 4% Breadth; NAAIM (week-over-week); NFCI (4-week change).
- **Chart:** a one-year chart of % above MA. Hover to read a date's values.

### Screener (Minervini Trend Template)
Runs on the latest day of the breadth universe.
1. Close above the 150- and 200-day lines
2. 150-day line above the 200-day line
3. 200-day line higher than about a month (22 bars) ago
4. 50-day line above the 150- and 200-day lines
5. Close above the 50-day line
6. At least 30% above the 52-week low
7. Within 25% of the 52-week high
8. RS Rating ≥ 70

- **Extra filters:** minimum RS Rating, price, 50-day average dollar volume, distance from the 52-week high, and ADR%.
- **TT column:** how many of the 8 conditions are met.
- **Actions:** click a column header to sort, click a row to open the chart. "+ Watchlist" adds the results to the current list or to a new one.

### Groups (industry / sector RS)
- **Perf** (default view, DeepVue style):
  - Pick a period: 1D / 1W / 1M / 3M / 6M / YTD / 1Y. YTD is measured from the last close of the previous year.
  - Each group's return is the median return of its stocks; groups are sorted best to worst, with bars centered on zero (blue = up, pink = down).
  - Click a group to list its members, sorted by their return over the same period.
- **Table:** RS Ratings across the universe, grouped by industry (or sector) and ranked by the median.
  - N = member count; only groups with 3 or more members are shown.
  - Δ1w / Δ4w = change in the median over 1 and 4 weeks.
  - 4w ago = the group's rank 4 weeks ago.
  - >50MA% = share of members above their 50-day line.
- **Actions:**
  - Click a group to list its members by RS; click a member to open its chart.
  - "+ Watchlist" puts the group's members into a new list.
- **RRG** (Relative Rotation Graph style):
  - x = median RS (centered on 50); y = 1-week change (momentum).
  - Groups typically rotate clockwise: Leading (top right), Weakening (bottom right), Lagging (bottom left), Improving (top left).
  - Five-week tails are drawn. Click a point to list that group's members.
- **Background:** O'Neil found that most leading stocks come from leading groups. Follow where money is rotating, then look for the strongest stocks in the strongest groups.
- Industry and sector data come from NASDAQ's stock screener, which covers all US-listed stocks.

### Themes (ETF-based)
- Select **Themes** next to Industries / Sectors. About 50 themes (Cybersecurity, Quantum, Gold Miners, Uranium, Bitcoin Miners, S&P sectors, …), each mapped to a representative ETF (CIBR, QTUM, GDX, URA, WGMI, XLK, …).
- **Return** = the ETF's own return for the chosen period, so it matches what you could actually buy.
- **Members** = the ETF's top 10 holdings (from Yahoo Finance, cached for 7 days). Click a theme to list them with their returns; prices for holdings outside the Breadth universe (NYSE, Canadian listings, …) are fetched when you open the theme.
- RS, >50MA% and RRG for a theme use only the holdings that are in the Breadth universe.
- The first load downloads every ETF (about 30 seconds); "Reload" refreshes prices and holdings.
- **Edit the list** in `~/.config/kabuview/themes.json` (written with the defaults on first use). Each entry is `{"name": "...", "etf": "..."}`; add `"members": ["AAA", "BBB"]` to use your own member list instead of the ETF's holdings. Press Reload after editing.

---

## 7. Watchlists, Export, NAAIM entry

### Watchlist (left)
- Click a symbol to open it. Right-click to move it up or down or remove it. Add symbols in the box at the bottom (comma-separated for several).
- "…" lets you create, rename, delete and sort lists (A→Z or by daily change).
- Last price and daily change refresh every 60 seconds.
- **Table** (button at the top) widens the list into a table. Click a header to sort; a third click returns to list order. ↑↓ / Space follow the order shown.
  - **RV 20d / 10d:** relative volume = today's volume ÷ the average of the prior 20 / 10 days. During the US session it is projected to a full day with SPY's usual intraday volume curve. A dot marks 1.5 or more. Other markets are not projected.
  - **RS Days 20d / 5d:** how many of the last 20 / 5 days the stock beat SPY (Nikkei 225 for `.T`). "–" if it hasn't traded long enough.
  - **Mkt Cap:** net assets for ETFs. Symbols that have no market cap (indices, currencies, …) are left out of the table but stay in the watchlist.
  - **DCR / WCR:** daily / weekly closing range, i.e. where the price sits between the low (0%) and high (100%). Blue at 50% or more, pink below.
  - **Industry:** shown in blue when it matches the open symbol's industry.

### Export (price data)
- **Options:**
  - Pick symbols: the open charts, any watchlist, or typed in.
  - Pick one or more timeframes, a date range, and CSV or TSV.
  - Choose one file per symbol × timeframe, or one combined file.
- **Output:**
  - Saved to `~/kabuview_export/` by default.
  - Columns: Date, Open, High, Low, Close, Volume, adjusted for dividends and splits like the charts.
- **Index members:**
  - Click an index or index ETF (SPY, QQQ, DIA, ^GSPC, ^NDX, ^DJI, ^IXIC, …) to list its constituents on the right.
  - Lists cover S&P 500, Nasdaq-100, Dow 30, and all NASDAQ / NYSE listings.
  - Filter the list and check members in bulk to add them to the export.

### NAAIM (Indicators → NAAIM)
- **Entering values:**
  - Enter each week's value with its Wednesday date; an existing date is overwritten.
  - Double-click to edit; multi-select to delete.
  - Paste to import in bulk, in "July 29, 2026 79.70" or "2026-07-29,79.70" format.
- **Search:** `2020` or `2020-03` filters the list; a full date such as `2020-03-18` jumps to the nearest week.
- **Export:**
  - Writes every NAAIM week to CSV / TSV.
  - Each week includes S&P 500, NASDAQ, Dow and QQQ closes: Wednesday's close, or the previous session's if the market was closed, not dividend-adjusted.

### Settings window (Indicators) tabs
- **Overlays:** price-pane overlays.
- **Panes:** lower panes, plus extra price-pane displays.
- **Breadth:** exchanges, filters, lengths, years of history, FRED key, SEC contact, and "Update now".
- **NAAIM.**
- **Risk:** account size and risk %.
- **Appearance:** background and grid colors, and the watermark.

---

## 8. Data sources and refresh

| Data | Source | Refresh / storage |
|---|---|---|
| Prices (charts, watchlist) | Yahoo Finance (yfinance), dividend- and split-adjusted | Cached per symbol and timeframe; later loads fetch only new bars. A split or dividend that changes past values triggers a full re-fetch |
| Daily bars for the whole breadth universe | Symbol list from nasdaqtrader.com, prices from Yahoo | Fetched at most once per day: skipped at startup if already updated after the last US close (16:00 ET + 20 min; holidays and 13:00 early closes come from a built-in calendar). Incremental updates start 7 days before the last cached date. "Update now" forces it |
| Earnings dates, surprises, next date | Yahoo Finance | Cached per symbol for 1 day |
| EPS, revenue, past release dates | SEC EDGAR (companyfacts XBRL; 8-K Item 2.02 from submissions) | Same as above. SEC requires a User-Agent with a contact, so set an e-mail in the Breadth tab |
| Industry / sector, market cap | NASDAQ stock screener; Yahoo (`info`) for ETFs and foreign stocks in the watchlist table | Cached 7 days; the NASDAQ list is refreshed daily while the watchlist table is in use |
| Index constituents | Wikipedia (S&P 500 / Nasdaq-100 / Dow 30), nasdaqtrader (all listings) | Cached 7 days |
| NFCI | FRED (API if a key is set), else the Chicago Fed | Weekly |
| NAAIM | Bundled history from 2006, then manual entry | — |
| VIX, VIX3M | Yahoo (^VIX, ^VIX3M) | Same as prices |
| Put/Call ratio | Yahoo option chains (SPY, QQQ) | One snapshot per day. A value taken during the session is provisional and is replaced by the final value at the first launch after the close |
| Forward EPS estimates (P/E pane) | Yahoo (`info`, `earnings_estimate`) | One row per trading day per stock (watchlists + charts opened with the P/E pane), provisional/final like Put/Call |

- **Fetch failures:** if the latest data can't be fetched (network error, Yahoo rate limit, …), cached data is shown and the status bar says "⚠ … not up to date" with the reason. Press F5 to retry.
- **Breadth accuracy:** breadth won't match official figures exactly, partly because delisted stocks aren't included.
- **Cache cleanup at startup:**
  - Intraday history beyond 5m 1y / 15m 2y / 30m 3y / 1h 5y is dropped.
  - Price caches for symbols not opened in 120 days are deleted.

---

## 9. File locations

| Path | Contents |
|---|---|
| `~/.config/kabuview/settings.json` | Settings: shared ones such as breadth, plus the Rust UI's settings under `"rs"` |
| `~/.config/kabuview/drawings.json` | Drawings, per symbol |
| `~/.config/kabuview/watchlists.json` | Watchlists |
| `~/.config/kabuview/naaim.csv` | NAAIM values |
| `~/.config/kabuview/universe.txt` | CUSTOM universe (one symbol per line, optional) |
| `~/.config/kabuview/themes.json` | Themes: name → ETF (and optional member list) |
| `~/.cache/kabuview/prices/` | Price cache |
| `~/.cache/kabuview/raw_*.pkl` | Daily bars for the breadth universe |
| `~/.cache/kabuview/fund/` | Earnings and fundamentals |
| `~/.cache/kabuview/pcr.csv` | Put/Call ratio history |
| `~/.local/share/kabuview/forward/<symbol>.csv` | Saved forward EPS estimates (can't be re-downloaded, so this is kept outside the cache) |
| `~/.cache/kabuview/etf_holdings.json` | ETF top holdings for Themes (7-day cache) |
| `~/.cache/kabuview/watch_info.json` | Market cap and industry of ETFs and foreign stocks (watchlist table) |
| `~/.cache/kabuview/sectors.csv`, `members_*.csv`, `sec_tickers.json`, `nfci.csv` | Industries, constituents, SEC ticker map, NFCI |
| `~/Pictures/KabuView/` | Screenshots |

- Config files are saved with mode 600 because they hold the FRED key and your e-mail.
- Both the Rust UI and Python write settings.json, so each takes `settings.json.lock` before changing it.
- Every file is written to a temporary file and then swapped in, so a crash mid-write can't corrupt it.

---

## 10. Architecture and building

```
bin/kabuview-rs (Rust / egui)    ── UI, rendering, input, drawing tools, watchlists, OHLCV-only indicators (ind.rs)
        │  JSON over stdin/stdout (arrays as base64 float64)
        ▼
python -m kabuview.server        ── data fetching (yfinance, SEC, nasdaqtrader, ...), RS / earnings / breadth panes (spec.py)
        │  ctypes
        ▼
kabuview/_native/libmvcore.so    ── breadth pre-computation in one pass (mv_prepare: daily change, MAs, new highs/lows, RS score) and per-row counts (Rust + rayon)
```

| Path | Contents |
|---|---|
| `rs/` | The Rust UI: `main.rs` (app), `chart.rs` (charts), `ind.rs` (indicator math), `drawings.rs` (drawing tools), `panels.rs` (panels and settings), `bridge.rs` (server link) |
| `kabuview/server.py` | Data server |
| `kabuview/spec.py` | Server-side panes (RS, earnings, breadth, ...) |
| `kabuview/indicators.py` | Indicator math |
| `kabuview/breadth.py` | Breadth fetching, aggregation and screener |
| `kabuview/groups.py` | Group RS and RRG |
| `kabuview/fundamentals.py` | Earnings and fundamentals (SEC / Yahoo), point-in-time EPS for P/E, Put/Call ratio |
| `kabuview/valuation.py` | P/E: daily forward-estimate snapshots, dividend un-adjustment |
| `kabuview/data.py` | Price fetching, caching and bar resampling |
| `rust/mvcore/` | Compute library (libmvcore.so) |

- **Rebuilding:** the UI with `./build_rs.sh` (needs Rust); the compute library with `./build_rust.sh`.
- **Checking the compute library:** `.venv/bin/python -c "from kabuview import fast; print(fast.STATUS)"` should print `rust v6`.
  - If the library can't be loaded, the app falls back to pandas automatically, with identical results.
  - Disable the library with `KABUVIEW_NO_RUST=1`.
- **Environment variables:**
  - `KABUVIEW_PYTHON`: the Python to use.
  - `KABUVIEW_ROOT`: where the kabuview package lives.
  - `KABUVIEW_SEC_EMAIL`: the SEC contact.
  - `KABUVIEW_NO_RUST`: disables the compute library.

---

## 11. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| No fresh data, or `Cookie/crumb fetch failed (DNSError)` | curl_cffi, used by yfinance, can't resolve names. Happens with Tailscale MagicDNS (`/etc/resolv.conf` points to 100.100.100.100). Restore normal DNS, e.g. `sudo tailscale set --accept-dns=false` |
| `HTTP 429` / `YFRateLimitError` | Yahoo rate limit. Wait, then press F5. Common right after a full breadth download or a large export |
| Earnings box still says "Yahoo" | The stock isn't in SEC data (non-US stocks, ETFs), or SEC refused the request. Set the SEC e-mail in the Breadth tab |
| Market chart or breadth panes are empty | Breadth data is still downloading; check progress in the status bar |
| Won't start | Run `./run.sh` in a terminal to see the error; check whether `./run.sh --demo` works |

---

## 12. License

MIT@gloomydog2026
