//! OHLCV だけで計算できる指標とそのペイン（以前は Python の spec.py / indicators.py が作っていたもの）。
//! 設定を変えてもサーバーに問い合わせずにその場で作り直せる。計算は pandas / TradingView と同じ欠損値の扱いにそろえてある。
//! サーバーは Breadth・RS・決算・52週高安などサーバー側のデータが要るものだけを送り、ここで1つのペイン列に合わせる（merge）。
use crate::model::{hex, is_intraday, Bars, Item, Pane};
use crate::IndCfg;
use chrono::Datelike;
use eframe::egui::Color32;

const NAN: f64 = f64::NAN;
const MA_COLORS: [&str; 6] = ["#f7c948", "#2962ff", "#e040fb", "#00bcd4", "#ff9800", "#ffffff"];

// ---------------------------------------------------------------- 基本の計算（pandas と同じ欠損値の扱い）
/// rolling(w, min_periods=mp).mean()：窓の中の NaN でない値の平均（個数が mp 以上のとき）
pub fn rolling_mean(x: &[f64], w: usize, mp: usize) -> Vec<f64> {
    rolling_sum_impl(x, w, mp, true)
}

pub fn rolling_sum(x: &[f64], w: usize, mp: usize) -> Vec<f64> {
    rolling_sum_impl(x, w, mp, false)
}

fn rolling_sum_impl(x: &[f64], w: usize, mp: usize, mean: bool) -> Vec<f64> {
    let n = x.len();
    let (w, mp) = (w.max(1), mp.max(1));
    let mut out = vec![NAN; n];
    // Kahan の補正つきの累積（長い系列でも誤差がたまらない）
    let (mut s, mut comp, mut cnt) = (0.0f64, 0.0f64, 0usize);
    let add = |s: &mut f64, comp: &mut f64, v: f64| {
        let y = v - *comp;
        let t = *s + y;
        *comp = (t - *s) - y;
        *s = t;
    };
    for i in 0..n {
        if x[i].is_finite() {
            add(&mut s, &mut comp, x[i]);
            cnt += 1;
        }
        if i >= w && x[i - w].is_finite() {
            add(&mut s, &mut comp, -x[i - w]);
            cnt -= 1;
        }
        if cnt >= mp {
            out[i] = if mean { s / cnt as f64 } else { s };
        }
        if cnt == 0 {
            s = 0.0;
            comp = 0.0;
        }
    }
    out
}

pub fn sma(x: &[f64], n: usize) -> Vec<f64> {
    rolling_mean(x, n, n)
}

/// rolling(w, min_periods=mp).std(ddof=0)（母標準偏差）。pandas と同じく窓に入る値を足し、出る値を引く（Welford）
pub fn rolling_std(x: &[f64], w: usize, mp: usize) -> Vec<f64> {
    let n = x.len();
    let (w, mp) = (w.max(1), mp.max(1));
    let mut out = vec![NAN; n];
    let (mut nobs, mut mean, mut ssq) = (0usize, 0.0f64, 0.0f64);
    for i in 0..n {
        let v = x[i];
        if v.is_finite() {
            nobs += 1;
            let d = v - mean;
            mean += d / nobs as f64;
            ssq += (nobs - 1) as f64 * d * d / nobs as f64;
        }
        if i >= w && x[i - w].is_finite() {
            let r = x[i - w];
            nobs -= 1;
            if nobs > 0 {
                let d = r - mean;
                mean -= d / nobs as f64;
                ssq -= (nobs + 1) as f64 * d * d / nobs as f64;
            } else {
                mean = 0.0;
                ssq = 0.0;
            }
        }
        if nobs >= mp {
            out[i] = if nobs == 1 { 0.0 } else { (ssq / nobs as f64).max(0.0).sqrt() };
        }
    }
    out
}

/// rolling(w, min_periods=mp).max() / .min()
pub fn rolling_ext(x: &[f64], w: usize, mp: usize, max: bool) -> Vec<f64> {
    let n = x.len();
    let (w, mp) = (w.max(1), mp.max(1));
    let mut out = vec![NAN; n];
    for i in 0..n {
        let a = (i + 1).saturating_sub(w);
        let (mut best, mut c) = (NAN, 0usize);
        for &v in &x[a..=i] {
            if !v.is_nan() {
                c += 1;
                if best.is_nan() || (max && v > best) || (!max && v < best) {
                    best = v;
                }
            }
        }
        if c >= mp {
            out[i] = best;
        }
    }
    out
}

/// np.maximum と同じく、どちらかが NaN なら NaN
fn nan_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { NAN } else { a.max(b) }
}

pub fn shift1(x: &[f64]) -> Vec<f64> {
    let mut out = vec![NAN; x.len()];
    if x.len() > 1 {
        out[1..].copy_from_slice(&x[..x.len() - 1]);
    }
    out
}

pub fn diff(x: &[f64]) -> Vec<f64> {
    (0..x.len()).map(|i| if i == 0 { NAN } else { x[i] - x[i - 1] }).collect()
}

/// ewm(span=n, adjust=False, min_periods=1).mean()（TradingView の ta.ema と同じく最初のバーから）。
/// NaN の位置は直前の値のまま、重みは NaN の間も減衰する（pandas の ignore_na=False と同じ）
pub fn ema(x: &[f64], n: usize) -> Vec<f64> {
    let alpha = 2.0 / (n.max(1) as f64 + 1.0);
    let mut out = vec![NAN; x.len()];
    let (mut avg, mut old_wt) = (NAN, 1.0f64);
    for (i, &v) in x.iter().enumerate() {
        let obs = !v.is_nan();
        if avg.is_nan() {
            if obs {
                avg = v;
            }
        } else {
            old_wt *= 1.0 - alpha;
            if obs {
                if avg != v {
                    avg = (old_wt * avg + alpha * v) / (old_wt + alpha);
                }
                old_wt = 1.0;
            }
        }
        out[i] = avg;
    }
    out
}

/// VP-MACD（Lin et al. 2026, arXiv:2604.26063）。Python の indicators.vp_macd と同じ。
/// P*ₜ = Σ(前日までの n 本) Close·Vol·σ·r ÷ ΣVol、σ = STD_m(High−Low) ÷ Close、r = (Close−Open) ÷ (High−Low)。
/// 戻り値: (VP-MACD, Signal, 買い, 売り)。買い = λ·Signal の上抜け（ノーポジ時）、売り = Signal の下抜け（保有時）
/// paper = false（既定の Optimized）なら P* = 2·Close − Open（n・m・出来高は使わない。indicators.vp_macd の説明を参照）
pub fn vp_macd(b: &Bars, n: usize, m: usize, lam: f64, paper: bool) -> (Vec<f64>, Vec<f64>, Vec<bool>, Vec<bool>) {
    let len = b.len();
    let (o, h, l, c, v) = (&b.o, &b.h, &b.l, &b.c, &b.v);
    if !paper {
        let ps: Vec<f64> = (0..len).map(|i| 2.0 * c[i] - o[i]).collect();
        return macd_lambda(&ps, lam);
    }
    let rng: Vec<f64> = (0..len).map(|i| h[i] - l[i]).collect();
    let sd = rolling_std(&rng, m, m);
    let term: Vec<f64> = (0..len).map(|i| {
        let r = if rng[i] > 0.0 { (c[i] - o[i]) / rng[i] } else if rng[i].is_finite() { 0.0 } else { NAN };
        c[i] * v[i] * (sd[i] / c[i]) * r
    }).collect();
    let num = shift1(&rolling_sum(&term, n, n));
    let den = shift1(&rolling_sum(v, n, n));
    let ps: Vec<f64> = (0..len).map(|i| if den[i] > 0.0 { num[i] / den[i] } else { NAN }).collect();
    macd_lambda(&ps, lam)
}

/// P* の MACD(12, 26, 9) と λ つきの売買（ロングのみ）
fn macd_lambda(ps: &[f64], lam: f64) -> (Vec<f64>, Vec<f64>, Vec<bool>, Vec<bool>) {
    let len = ps.len();
    let (ef, es) = (ema(ps, 12), ema(ps, 26));
    let line: Vec<f64> = (0..len).map(|i| ef[i] - es[i]).collect();
    let sig = ema(&line, 9);
    let (mut buy, mut sell) = (vec![false; len], vec![false; len]);
    let mut held = false;
    for i in 1..len {
        let (a0, a1, s0, s1) = (line[i - 1], line[i], sig[i - 1], sig[i]);
        if !(a0.is_finite() && a1.is_finite() && s0.is_finite() && s1.is_finite()) {
            continue;
        }
        if !held && a0 <= lam * s0 && a1 > lam * s1 {
            buy[i] = true;
            held = true;
        } else if held && a0 >= s0 && a1 < s1 {
            sell[i] = true;
            held = false;
        }
    }
    (line, sig, buy, sell)
}

/// Wilder の RMA（TradingView の ta.rma: 最初の有効な n 本の SMA を初期値に）
pub fn rma(x: &[f64], n: usize) -> Vec<f64> {
    let len = x.len();
    let mut out = vec![NAN; len];
    let Some(s) = x.iter().position(|v| v.is_finite()) else { return out };
    if n == 0 || len - s < n || !x[s..s + n].iter().all(|v| v.is_finite()) {
        return out;
    }
    let mut a = x[s..s + n].iter().sum::<f64>() / n as f64;
    out[s + n - 1] = a;
    for i in s + n..len {
        if !x[i].is_nan() {
            a = (a * (n as f64 - 1.0) + x[i]) / n as f64;
        }
        out[i] = a;
    }
    out
}

/// True Range（最初のバーは 高値 − 安値）
fn true_range(b: &Bars) -> Vec<f64> {
    (0..b.len()).map(|i| {
        let pc = if i > 0 { b.c[i - 1] } else { NAN };
        [b.h[i] - b.l[i], (b.h[i] - pc).abs(), (b.l[i] - pc).abs()].into_iter().filter(|v| !v.is_nan()).fold(NAN, f64::max)
    }).collect()
}

/// ATR（Wilder の RMA。初期値は最初の n 本の TR 平均）
pub fn atr(b: &Bars, n: usize) -> Vec<f64> {
    let tr = true_range(b);
    let len = tr.len();
    let mut out = vec![NAN; len];
    let n = n.max(1);
    if len >= n {
        let mut a = tr[..n].iter().sum::<f64>() / n as f64;
        out[n - 1] = a;
        for i in n..len {
            a = (a * (n as f64 - 1.0) + tr[i]) / n as f64;
            out[i] = a;
        }
    }
    out
}

/// RSI（ta.rsi と同じ）
pub fn rsi(c: &[f64], n: usize) -> Vec<f64> {
    let ch = diff(c);
    let up = rma(&ch.iter().map(|&d| if d.is_nan() { NAN } else { d.max(0.0) }).collect::<Vec<_>>(), n);
    let dn = rma(&ch.iter().map(|&d| if d.is_nan() { NAN } else { (-d).max(0.0) }).collect::<Vec<_>>(), n);
    up.iter().zip(&dn).map(|(&u, &d)| {
        if !(u.is_finite() && d.is_finite()) { NAN } else if d == 0.0 { 100.0 } else if u == 0.0 { 0.0 } else { 100.0 - 100.0 / (1.0 + u / d) }
    }).collect()
}

/// ADR%: (高値 ÷ 安値 − 1) の n 本平均 × 100
pub fn adr_pct(b: &Bars, n: usize) -> Vec<f64> {
    let r: Vec<f64> = (0..b.len()).map(|i| b.h[i] / b.l[i] - 1.0).collect();
    rolling_mean(&r, n, (n / 2).max(5)).into_iter().map(|v| v * 100.0).collect()
}

/// VWAP の区切り（Session = 日、Week = 月曜始まり、Month / Quarter / Year）
fn period_key(t: i64, anchor: &str) -> i64 {
    let day = t.div_euclid(86400);
    match anchor {
        "Week" => (day + 3).div_euclid(7),
        "Month" | "Quarter" | "Year" => {
            let d = chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().naive_utc();
            let (y, m) = (d.year() as i64, d.month() as i64);
            match anchor {
                "Month" => y * 12 + m,
                "Quarter" => y * 4 + (m - 1) / 3,
                _ => y,
            }
        }
        _ => day,
    }
}

/// 期間ごとにリセットする VWAP（価格は hlc3）と、各バーが期間の最初か
pub fn vwap(b: &Bars, anchor: &str) -> (Vec<f64>, Vec<bool>) {
    let n = b.len();
    let (mut out, mut starts) = (vec![NAN; n], vec![false; n]);
    let (mut pv, mut vv, mut prev) = (0.0, 0.0, None);
    for i in 0..n {
        let k = period_key(b.t[i], anchor);
        if prev != Some(k) {
            starts[i] = true;
            pv = 0.0;
            vv = 0.0;
            prev = Some(k);
        }
        let tp = (b.h[i] + b.l[i] + b.c[i]) / 3.0;
        let x = tp * b.v[i];
        if !x.is_nan() {
            pv += x;
        }
        if !b.v[i].is_nan() {
            vv += b.v[i];
        }
        out[i] = if x.is_nan() || b.v[i].is_nan() || !(vv > 0.0) { NAN } else { pv / vv };
    }
    (out, starts)
}

/// 高値・安値の転換点（th = 転換とみなす変化率）。(位置, 高値なら true)
fn zigzag(h: &[f64], l: &[f64], th: f64) -> Vec<(usize, bool)> {
    let n = h.len();
    let mut piv = vec![];
    if n < 3 {
        return piv;
    }
    let (mut trend, mut hi_i, mut lo_i) = (0i32, 0usize, 0usize);
    for i in 1..n {
        if !(h[i].is_finite() && l[i].is_finite()) {
            continue;
        }
        if h[i] >= h[hi_i] {
            hi_i = i;
        }
        if l[i] <= l[lo_i] {
            lo_i = i;
        }
        if trend >= 0 && l[i] <= h[hi_i] * (1.0 - th) && i > hi_i {
            if trend == 1 || piv.is_empty() {
                piv.push((hi_i, true));
            }
            trend = -1;
            lo_i = i;
        } else if trend <= 0 && h[i] >= l[lo_i] * (1.0 + th) && i > lo_i {
            if trend == -1 {
                piv.push((lo_i, false));
            }
            trend = 1;
            hi_i = i;
        }
    }
    piv
}

/// VCP の押し（高値 → 安値）: [(i高値, 高値, i安値, 安値)]（最大6つ）
pub fn contractions(b: &Bars, window: usize) -> Vec<(usize, f64, usize, f64)> {
    let n = b.len();
    if n < 30 {
        return vec![];
    }
    let a = n.saturating_sub(window);
    let (h, l) = (&b.h[a..], &b.l[a..]);
    let adr = if n > 25 { adr_pct(b, 20)[n - 1] } else { 3.0 };
    let th = if adr.is_finite() { (2.0 * adr / 100.0).clamp(0.04, 0.15) } else { 0.06 };
    let mut piv = zigzag(h, l, th);
    let Some(&(last_i, last_h)) = piv.last() else { return vec![] };
    if last_h && last_i + 1 < l.len() {
        let lo = (last_i..l.len()).filter(|&i| !l[i].is_nan()).fold(None, |m: Option<usize>, i| match m {
            Some(j) if l[j] <= l[i] => Some(j),
            _ => Some(i),
        });
        if let Some(lo) = lo.filter(|&lo| lo > last_i) {
            piv.push((lo, false));
        }
    }
    let mut base: Option<usize> = None;
    for (k, &(i, is_h)) in piv.iter().enumerate() {
        if is_h && base.map(|bk| h[i] > h[piv[bk].0]).unwrap_or(true) {
            base = Some(k);
        }
    }
    let Some(mut k) = base else { return vec![] };
    let mut legs = vec![];
    while k + 1 < piv.len() {
        let (hi, lo) = (piv[k], piv[k + 1]);
        if hi.1 && !lo.1 {
            legs.push((a + hi.0, h[hi.0], a + lo.0, l[lo.0]));
        }
        k += if hi.1 { 2 } else { 1 };
    }
    let s = legs.len().saturating_sub(6);
    legs.split_off(s)
}

// ---------------------------------------------------------------- 設定の読み取り（spec.py と同じ）
fn parse_periods(text: &str) -> Vec<usize> {
    text.replace(' ', ",").split(',').filter_map(|t| {
        let t = t.trim();
        (!t.is_empty() && t.chars().all(|c| c.is_ascii_digit())).then(|| t.parse::<usize>().ok()).flatten().filter(|&p| p > 0)
    }).collect()
}

fn parse_bb(text: &str) -> (usize, f64) {
    let t: Vec<&str> = text.split(',').map(str::trim).collect();
    if t.len() >= 2 {
        if let (Ok(a), Ok(b)) = (t[0].parse::<i64>(), t[1].parse::<f64>()) {
            return (a.max(2) as usize, b);
        }
    }
    (20, 2.0)
}

fn parse_kc(text: &str) -> (usize, f64, usize) {
    let t: Vec<&str> = text.split(',').map(str::trim).collect();
    let n = match t.first().and_then(|x| x.parse::<i64>().ok()) {
        Some(n) => n.max(1) as usize,
        None => return (20, 2.0, 10),
    };
    let k = match t.get(1).filter(|x| !x.is_empty()) {
        Some(x) => match x.parse::<f64>() { Ok(v) => v, Err(_) => return (20, 2.0, 10) },
        None => 2.0,
    };
    let a = match t.get(2).filter(|x| !x.is_empty()) {
        Some(x) => match x.parse::<i64>() { Ok(v) => v.max(1) as usize, Err(_) => return (20, 2.0, 10) },
        None => 10,
    };
    (n, k, a)
}

/// Python の "{:g}" に近い表示（2.0 → "2"、2.5 → "2.5"）
fn g(x: f64) -> String {
    format!("{x}")
}

// ---------------------------------------------------------------- ペインを組み立てる
fn pane(key: &str, title: String, weight: f32) -> Pane {
    Pane { key: key.into(), title, show_key: key.into(), items: vec![], default_weight: weight, floor0: false, compact: false,
           decimals: 2, fixed: None }
}

fn line(y: Vec<f64>, color: &str, name: &str, width: f32, ranged: bool, dash: bool) -> Item {
    Item::Line { y, color: hex(color), width, name: name.into(), ranged, dash, breaks: None }
}

fn level(y: f64, color: &str, label: &str) -> Item {
    Item::Level { y, color: hex(color), label: label.into() }
}

fn marks(items: &mut Vec<Item>, y: &[f64], mask: Vec<bool>, color: &str, shape: &str, pos: &str, text: &str, size: f32) {
    if mask.iter().any(|&m| m) {
        items.push(Item::Marks { y: y.to_vec(), mask, color: hex(color), shape: shape.into(), pos: pos.into(), text: text.into(), size });
    }
}

fn colors(cs: &[&str]) -> Vec<Color32> {
    cs.iter().map(|c| hex(c)).collect()
}

fn show(cfg: &IndCfg, k: &str, def: bool) -> bool {
    *cfg.show.get(k).unwrap_or(&def)
}

/// 価格ペインの自前の部分（items と情報欄の行）と、自前のペイン（出来高など）
struct Local {
    price: Pane,
    info: Vec<(String, Color32)>,
    before_rs: Vec<Pane>,
    after_rs: Vec<Pane>,
}

fn build_local(b: &Bars, cfg: &IndCfg) -> Local {
    let n = b.len();
    let tf = b.tf.as_str();
    let (c, h, l, v, o) = (&b.c, &b.h, &b.l, &b.v, &b.o);
    let mut pr = pane("price", "price".into(), 6.0);
    pr.decimals = if n > 0 && c[n - 1].abs() < 1.0 { 4 } else { 2 };
    pr.items.push(Item::Candles);
    let mut k = 0;
    if cfg.ema_on {
        for p in parse_periods(&cfg.ema) {
            pr.items.push(line(ema(c, p), MA_COLORS[k % 6], &format!("EMA{p}"), 1.3, false, false));
            k += 1;
        }
    }
    if cfg.sma_on {
        for p in parse_periods(&cfg.sma) {
            pr.items.push(line(sma(c, p), MA_COLORS[k % 6], &format!("SMA{p}"), 1.3, false, false));
            k += 1;
        }
    }
    if cfg.bb {
        let (bn, bk) = parse_bb(&cfg.bb_params);
        let mid = sma(c, bn);
        let sd = rolling_std(c, bn, bn);
        let up: Vec<f64> = mid.iter().zip(&sd).map(|(m, s)| m + bk * s).collect();
        let lo: Vec<f64> = mid.iter().zip(&sd).map(|(m, s)| m - bk * s).collect();
        let col = "#4dd0e1";
        pr.items.push(Item::Fill { y1: up.clone(), y2: lo.clone(), color: hex("#4dd0e116"), names: vec!["upper".into(), "lower".into()] });
        pr.items.push(line(mid, col, &format!("BB({bn},{}) mid", g(bk)), 1.0, false, true));
        pr.items.push(line(up, col, "upper", 1.0, false, false));
        pr.items.push(line(lo, col, "lower", 1.0, false, false));
    }
    if cfg.kc {
        let (kn, kk, ka) = parse_kc(&cfg.kc_params);
        let mid = ema(c, kn);
        let a = atr(b, ka);
        let up: Vec<f64> = mid.iter().zip(&a).map(|(m, x)| m + kk * x).collect();
        let lo: Vec<f64> = mid.iter().zip(&a).map(|(m, x)| m - kk * x).collect();
        let col = "#2196f3";
        pr.items.push(Item::Fill { y1: up.clone(), y2: lo.clone(), color: hex("#2196f312"), names: vec!["KC upper".into(), "KC lower".into()] });
        pr.items.push(line(mid, col, &format!("KC({kn},{},{ka})", g(kk)), 1.0, false, true));
        pr.items.push(line(up, col, "KC upper", 1.0, false, false));
        pr.items.push(line(lo, col, "KC lower", 1.0, false, false));
    }
    if cfg.vwap {
        let anc = cfg.vwap_anchor.as_str();
        let (vw, starts) = vwap(b, anc);
        let few = n > 0 && (starts.iter().filter(|&&s| s).count() as f64) < 0.5 * n as f64;
        pr.items.push(Item::Line { y: vw, color: hex("#f06292"), width: 1.6, name: format!("VWAP({anc})"), ranged: false, dash: false,
                                   breaks: few.then_some(starts) });
    }
    if show(cfg, "stats", true) {
        pr.items.push(Item::Readout { y: adr_pct(b, 20), color: hex("#9598a1"), name: "ADR%".into() });
    }
    let mut info = vec![];
    let daily_tf = matches!(tf, "1D" | "1W");
    if show(cfg, "patterns", true) && daily_tf {
        let legs = contractions(b, if tf == "1D" { 120 } else { 60 });
        if !legs.is_empty() {
            let depths: Vec<f64> = legs.iter().map(|&(_, hh, _, ll)| (hh - ll) / hh * 100.0).collect();
            pr.items.push(Item::Segs {
                x1: legs.iter().map(|x| x.0 as f64).collect(), y1: legs.iter().map(|x| x.1).collect(),
                x2: legs.iter().map(|x| x.2 as f64).collect(), y2: legs.iter().map(|x| x.3).collect(),
                labels: depths.iter().map(|d| format!("-{d:.0}%")).collect(), color: hex("#ffb74d"),
            });
            let m = depths.len();
            let tight = m >= 2 && (m.saturating_sub(2).max(1)..m).all(|i| depths[i] < depths[i - 1]);
            let txt = depths[m.saturating_sub(5)..].iter().map(|d| format!("{d:.0}%")).collect::<Vec<_>>().join(" > ");
            info.push((format!("{}{txt}", if tight { "VCP " } else { "Pullbacks " }), hex(if tight { "#4caf50" } else { "#9598a1" })));
        }
        let mut ins: Vec<bool> = (0..n).map(|i| i > 0 && h[i] <= h[i - 1] && l[i] >= l[i - 1]).collect();
        ins[..n.saturating_sub(120)].iter_mut().for_each(|x| *x = false);
        marks(&mut pr.items, h, ins, "#9598a1", "dot", "above", "", 1.8);
    }
    let intr = is_intraday(tf);
    let d = diff(c);
    if show(cfg, "vmarks", true) && !intr {
        let down_vol: Vec<f64> = (0..n).map(|i| if d[i] < 0.0 { v[i] } else { 0.0 }).collect();
        let mx = shift1(&rolling_ext(&down_vol, 10, 10, true));
        let pp = (0..n).map(|i| d[i] > 0.0 && v[i] > mx[i] && mx[i] > 0.0).collect();
        marks(&mut pr.items, l, pp, "#2962ff", "tri_up", "below", "", 4.0);
    }

    let up_ci: Vec<u8> = (0..n).map(|i| (c[i] < o[i]) as u8).collect();
    let mut before_rs = vec![];
    if show(cfg, "volume", true) {
        let mut vp = pane("volume", "Volume".into(), 1.5);
        vp.compact = true;
        vp.floor0 = true;
        vp.items.push(Item::Bars { y: v.clone(), ci: up_ci.clone(), colors: colors(&["#26a69a99", "#ef535099"]), name: "Vol".into(), ranged: true });
        vp.items.push(line(sma(v, 50), "#f7c948", "SMA50", 1.1, false, false));
        let avg = shift1(&rolling_mean(v, 50, 25));
        vp.items.push(Item::Readout { y: (0..n).map(|i| v[i] / avg[i]).collect(), color: hex("#b2b5be"), name: "RVOL".into() });
        if show(cfg, "vmarks", true) && !intr {
            let low = rolling_ext(v, 10, 10, false);
            let du = (0..n).map(|i| v[i] <= low[i] && v[i] < avg[i] * 0.6 && v[i] > 0.0).collect();
            marks(&mut vp.items, v, du, "#ff9800", "dot", "above", "", 2.5);
        }
        before_rs.push(vp);
    }
    if show(cfg, "udvr", false) {
        let mut u = pane("udvr", "Up/Down Volume ratio (50)".into(), 1.2);
        u.items.push(level(1.0, "#787b86", "1"));
        let upv: Vec<f64> = (0..n).map(|i| if d[i] > 0.0 { v[i] } else { 0.0 }).collect();
        let dnv: Vec<f64> = (0..n).map(|i| if d[i] < 0.0 { v[i] } else { 0.0 }).collect();
        let (su, sd) = (rolling_sum(&upv, 50, 50), rolling_sum(&dnv, 50, 50));
        u.items.push(line((0..n).map(|i| if sd[i] > 0.0 { su[i] / sd[i] } else { NAN }).collect(), "#26c6da", "U/D", 1.3, true, false));
        before_rs.push(u);
    }
    if show(cfg, "dvol", false) {
        let mut dp = pane("dvol", "Dollar Volume (Close × Volume)".into(), 1.5);
        dp.compact = true;
        dp.floor0 = true;
        let dv: Vec<f64> = (0..n).map(|i| c[i] * v[i]).collect();
        let m = sma(&dv, 50);
        dp.items.push(Item::Bars { y: dv, ci: up_ci, colors: colors(&["#26a69a99", "#ef535099"]), name: "$Vol".into(), ranged: true });
        dp.items.push(line(m, "#f7c948", "SMA50", 1.1, false, false));
        before_rs.push(dp);
    }
    if show(cfg, "rsi", false) {
        let rn = (cfg.rsi_len as usize).max(1);
        let mut rp = pane("rsi", format!("RSI ({rn}, Wilder)"), 1.3);
        rp.decimals = 1;
        rp.fixed = Some((0.0, 100.0));
        rp.items.push(Item::Fill { y1: vec![cfg.rsi_ob; n], y2: vec![cfg.rsi_os; n], color: hex("#7e57c21a"), names: vec![] });
        rp.items.push(level(cfg.rsi_ob, "#787b86", &g(cfg.rsi_ob)));
        rp.items.push(level(50.0, "#434651", ""));
        rp.items.push(level(cfg.rsi_os, "#787b86", &g(cfg.rsi_os)));
        rp.items.push(line(rsi(c, rn), "#7e57c2", "RSI", 1.4, true, false));
        before_rs.push(rp);
    }
    if show(cfg, "vpmacd", false) {
        let (vn, vm, lam) = ((cfg.vpm_n as usize).max(1), (cfg.vpm_std as usize).max(1), cfg.vpm_lambda);
        let paper = cfg.vpm_formula == "Paper";
        let (ln, sg, buy, sell) = vp_macd(b, vn, vm, lam, paper);
        let title = if paper { format!("VP-MACD paper (12, 26, 9; N {vn}, σ {vm}, λ {lam:.2})") }
                    else { format!("VP-MACD optimized: P* = 2C − O (12, 26, 9; λ {lam:.2})") };
        let mut mp = pane("vpmacd", title, 1.4);
        mp.decimals = 3;
        mp.items.push(level(0.0, "#787b86", ""));
        let hist: Vec<f64> = (0..n).map(|i| ln[i] - sg[i]).collect();
        let ci = hist.iter().map(|&x| (x < 0.0) as u8).collect();
        mp.items.push(Item::Bars { y: hist, ci, colors: colors(&["#26a69a99", "#ef535099"]), name: "Hist".into(), ranged: true });
        mp.items.push(line(ln.clone(), "#2962ff", "VP-MACD", 1.4, true, false));
        mp.items.push(line(sg.clone(), "#ff9800", "Signal", 1.2, true, false));
        if lam != 1.0 {
            mp.items.push(line(sg.iter().map(|&s| lam * s).collect(), "#9598a1", "λ·Signal", 1.0, false, true));
        }
        marks(&mut mp.items, &ln, buy, "#4caf50", "tri_up", "below", "", 4.0);
        marks(&mut mp.items, &ln, sell, "#f44336", "tri_down", "above", "", 4.0);
        before_rs.push(mp);
    }

    let mut after_rs = vec![];
    if show(cfg, "atr", false) {
        let alen = (cfg.atr_len as usize).max(1);
        let a = atr(b, alen);
        if cfg.atr_mode == "ATR% multiple" {
            let (mlen, lv) = (50usize, [7.0f64, 10.0]);
            let mut tp = pane("atrx", format!("ATR% multiple from {mlen}-SMA (ATR {alen})"), 1.5);
            tp.show_key = "atr".into();
            tp.fixed = Some((-0.5 * lv[1], lv[1]));
            let ma = sma(c, mlen);
            let atrp: Vec<f64> = (0..n).map(|i| a[i] / c[i] * 100.0).collect();
            let gain: Vec<f64> = (0..n).map(|i| (c[i] / ma[i] - 1.0) * 100.0).collect();
            let mult: Vec<f64> = (0..n).map(|i| gain[i] / atrp[i]).collect();
            let ci = mult.iter().map(|&m| if m >= lv[1] { 2 } else if m >= lv[0] { 1 } else if m >= 0.0 { 0 } else { 3 }).collect();
            tp.items.push(level(0.0, "#787b86", ""));
            tp.items.push(Item::Bars { y: mult, ci, colors: colors(&["#4caf50", "#ff9800", "#f44336", "#78909c"]), name: "x".into(), ranged: true });
            tp.items.push(Item::Readout { y: atrp, color: hex("#b39ddb"), name: "ATR%".into() });
            tp.items.push(Item::Readout { y: gain, color: hex("#787b86"), name: "from MA%".into() });
            tp.items.push(level(lv[0], "#ff9800", &format!("{}×", g(lv[0]))));
            tp.items.push(level(lv[1], "#f44336", &format!("{}×", g(lv[1]))));
            after_rs.push(tp);
        } else {
            let mut tp = pane("atr", format!("ATR ({alen}, RMA)"), 1.3);
            let pct = (0..n).map(|i| a[i] / c[i] * 100.0).collect();
            tp.items.push(line(a, "#b39ddb", "ATR", 1.3, true, false));
            tp.items.push(Item::Readout { y: pct, color: hex("#787b86"), name: "ATR%".into() });
            after_rs.push(tp);
        }
    }
    if show(cfg, "dev", false) {
        let dlen = (cfg.dev_len as usize).max(1);
        let k_ = (cfg.dev_std as usize).max(1);
        let mut dp = pane("dev", format!("MA Deviation ({} {dlen}, {k_}σ)", cfg.dev_type), 1.4);
        let ma = if cfg.dev_type == "EMA" { ema(c, dlen) } else { sma(c, dlen) };
        let rate: Vec<f64> = (0..n).map(|i| c[i] / ma[i] * 100.0 - 100.0).collect();
        let win = dlen * k_;
        let center = rolling_mean(&rate, win, win);
        let sd = rolling_std(&rate, win, win);
        let hi: Vec<f64> = (0..n).map(|i| center[i] + sd[i] * k_ as f64).collect();
        let lo: Vec<f64> = (0..n).map(|i| center[i] - sd[i] * k_ as f64).collect();
        let grey = hex("#80808020");
        dp.items.push(Item::Fill { y1: center.clone(), y2: hi.clone(), color: grey, names: vec!["HiBound".into()] });
        dp.items.push(Item::Fill { y1: center.clone(), y2: lo.clone(), color: grey, names: vec!["LoBound".into()] });
        // はみ出した部分を塗る（前後1本を含めて帯がつながるように）
        let up: Vec<bool> = (0..n).map(|i| rate[i] > hi[i]).collect();
        let dn: Vec<bool> = (0..n).map(|i| rate[i] < lo[i]).collect();
        let ext = |m: &[bool], i: usize| m[i] || (i + 1 < n && m[i + 1]) || (i > 0 && m[i - 1]);
        dp.items.push(Item::Fill {
            y1: (0..n).map(|i| if ext(&up, i) { nan_max(rate[i], hi[i]) } else { NAN }).collect(),
            y2: (0..n).map(|i| if ext(&up, i) { hi[i] } else { NAN }).collect(), color: hex("#fc0303"), names: vec!["Dev%".into()] });
        dp.items.push(Item::Fill {
            y1: (0..n).map(|i| if ext(&dn, i) { -nan_max(-rate[i], -lo[i]) } else { NAN }).collect(),
            y2: (0..n).map(|i| if ext(&dn, i) { lo[i] } else { NAN }).collect(), color: hex("#00e676"), names: vec!["Dev%".into()] });
        dp.items.push(line(center, "#9598a1", "Center", 1.0, true, false));
        dp.items.push(line(hi, "#ffffffb3", "HiBound", 1.0, true, true));
        dp.items.push(line(lo, "#ffffffb3", "LoBound", 1.0, true, true));
        dp.items.push(line(rate, "#f23645", "Dev%", 1.2, true, false));
        after_rs.push(dp);
    }
    Local { price: pr, info, before_rs, after_rs }
}

/// 自前の指標とサーバーのペインを、以前の spec.py と同じ順に1つにまとめる:
/// 価格 → 出来高 / U/D 比 / Dollar Volume / RSI → RS → ATR / 乖離率 → Breadth などサーバーのペイン
pub fn merge(b: &Bars, cfg: &IndCfg, server: &[Pane]) -> Vec<Pane> {
    let Local { mut price, mut info, before_rs, after_rs } = build_local(b, cfg);
    let mut rest = vec![];
    let mut rs = vec![];
    for p in server {
        match p.key.as_str() {
            "price" => {
                for it in &p.items {
                    match it {
                        Item::Info { lines } => info.extend(lines.iter().cloned()),
                        Item::Candles => {}
                        other => price.items.push(other.clone()),
                    }
                }
            }
            "rs" | "rsr" => rs.push(p.clone()),
            _ => rest.push(p.clone()),
        }
    }
    if !info.is_empty() {
        price.items.push(Item::Info { lines: info });
    }
    let mut out = vec![price];
    out.extend(before_rs);
    out.extend(rs);
    out.extend(after_rs);
    out.extend(rest);
    out
}

/// 直近の ADR%（描画ツールの Range / Risk で使う）
pub fn adr_last(b: &Bars) -> f64 {
    adr_pct(b, 20).last().copied().unwrap_or(NAN)
}

/// 設定のうちサーバーの応答に関係する部分（これが変わらなければ問い合わせずに作り直せる）
pub fn server_part(cfg: &IndCfg) -> serde_json::Value {
    let mut v = serde_json::to_value(cfg).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        for k in ["ema_on", "ema", "sma_on", "sma", "bb", "bb_params", "kc", "kc_params", "vwap", "vwap_anchor", "atr_len",
                  "atr_mode", "dev_type", "dev_len", "dev_std", "rsi_len", "rsi_ob", "rsi_os", "vpm_n", "vpm_std", "vpm_lambda", "vpm_formula", "hidden", "heights"] {
            o.remove(k);
        }
        if let Some(s) = o.get_mut("show").and_then(|s| s.as_object_mut()) {
            for k in LOCAL_SHOW {
                s.remove(*k);
            }
        }
    }
    v
}

/// 表示の切り替えのうち、自前で作るペインだけに関係するもの
pub const LOCAL_SHOW: &[&str] = &["volume", "udvr", "dvol", "rsi", "vpmacd", "atr", "dev", "vmarks"];

#[cfg(test)]
mod tests {
    //! Python の spec.py（全部入り）と同じ結果になるかの突き合わせ。
    //! データ: MV_IND_CASES=<cases.json>（作り方は tools/gen_ind_cases.py）。無ければ何もしない
    use super::*;
    use serde_json::Value;

    fn close(a: f64, b: f64) -> bool {
        (a.is_nan() && b.is_nan()) || a == b || (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
    }
    fn vclose(a: &[f64], b: &[f64]) -> Option<usize> {
        if a.len() != b.len() {
            return Some(usize::MAX);
        }
        (0..a.len()).find(|&i| !close(a[i], b[i]))
    }
    fn sig(it: &Item) -> String {
        match it {
            Item::Candles => "candles".into(),
            Item::Line { name, color, .. } => format!("line {name} {color:?}"),
            Item::Bars { name, colors, .. } => format!("bars {name} {colors:?}"),
            Item::Level { y, label, .. } => format!("level {y} {label}"),
            Item::Fill { names, color, .. } => format!("fill {names:?} {color:?}"),
            Item::Readout { name, .. } => format!("readout {name}"),
            Item::Marks { color, shape, text, .. } => format!("marks {color:?} {shape} {text}"),
            Item::Segs { .. } => "segs".into(),
            Item::Info { .. } => "info".into(),
            Item::Shade { .. } => "shade".into(),
            Item::Band { .. } => "band".into(),
            Item::Scatter { .. } => "scatter".into(),
        }
    }
    /// 一致しなければ理由
    fn diff_item(a: &Item, b: &Item) -> Option<String> {
        let f = |w: &str, x: &[f64], y: &[f64]| vclose(x, y).map(|i| {
            let (xa, yb) = (x.get(i).copied().unwrap_or(-1.0), y.get(i).copied().unwrap_or(-1.0));
            format!("{w}[{i}] python {xa} rust {yb} (len {} / {})", x.len(), y.len())
        });
        match (a, b) {
            (Item::Line { y: x, width: w1, ranged: r1, dash: d1, breaks: b1, .. }, Item::Line { y, width: w2, ranged: r2, dash: d2, breaks: b2, .. }) => {
                if w1 != w2 || r1 != r2 || d1 != d2 || b1 != b2 { return Some(format!("style {w1} {r1} {d1} {:?} vs {w2} {r2} {d2} {:?}", b1.is_some(), b2.is_some())); }
                f("y", x, y)
            }
            (Item::Bars { y: x, ci: c1, ranged: r1, .. }, Item::Bars { y, ci: c2, ranged: r2, .. }) => {
                if c1 != c2 || r1 != r2 { return Some("ci/ranged".into()); }
                f("y", x, y)
            }
            (Item::Fill { y1: a1, y2: a2, .. }, Item::Fill { y1: b1, y2: b2, .. }) => f("y1", a1, b1).or_else(|| f("y2", a2, b2)),
            (Item::Readout { y: x, .. }, Item::Readout { y, .. }) => f("y", x, y),
            (Item::Marks { y: x, mask: m1, pos: p1, size: s1, .. }, Item::Marks { y, mask: m2, pos: p2, size: s2, .. }) => {
                if m1 != m2 { return Some(format!("mask differs at {:?}", (0..m1.len().min(m2.len())).find(|&i| m1[i] != m2[i]))); }
                if p1 != p2 || s1 != s2 { return Some("pos/size".into()); }
                f("y", x, y)
            }
            (Item::Segs { x1, y1, x2, y2, labels: l1, .. }, Item::Segs { x1: u1, y1: v1, x2: u2, y2: v2, labels: l2, .. }) => {
                if l1 != l2 { return Some(format!("labels {l1:?} vs {l2:?}")); }
                f("x1", x1, u1).or_else(|| f("y1", y1, v1)).or_else(|| f("x2", x2, u2)).or_else(|| f("y2", y2, v2))
            }
            (Item::Info { lines: l1 }, Item::Info { lines: l2 }) => (l1 != l2).then(|| format!("{l1:?} vs {l2:?}")),
            _ => None,
        }
    }

    #[test]
    fn matches_python() {
        let Ok(path) = std::env::var("MV_IND_CASES") else { return };
        let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut bad = 0;
        for c in &cases {
            let name = c["name"].as_str().unwrap();
            let cfg: IndCfg = serde_json::from_value(c["cfg"].clone()).unwrap();
            let (b, server) = Bars::from_json(&c["data"]);
            let got = merge(&b, &cfg, &server);
            let want: Vec<Pane> = c["full"].as_array().unwrap().iter().map(Pane::from_json).collect();
            let mut errs = vec![];
            let kw: Vec<&str> = want.iter().map(|p| p.key.as_str()).collect();
            let kg: Vec<&str> = got.iter().map(|p| p.key.as_str()).collect();
            if kw != kg {
                errs.push(format!("pane order {kw:?} vs {kg:?}"));
            }
            for (pw, pg) in want.iter().zip(&got) {
                if pw.title != pg.title || pw.decimals != pg.decimals || pw.fixed != pg.fixed || pw.default_weight != pg.default_weight
                    || pw.compact != pg.compact || pw.floor0 != pg.floor0 || pw.show_key != pg.show_key {
                    errs.push(format!("{}: header {:?} vs {:?}", pw.key, (&pw.title, pw.decimals, pw.fixed, pw.default_weight), (&pg.title, pg.decimals, pg.fixed, pg.default_weight)));
                }
                let mut used = vec![false; pg.items.len()];
                for iw in &pw.items {
                    let s = sig(iw);
                    let cands: Vec<usize> = (0..pg.items.len()).filter(|&k| !used[k] && sig(&pg.items[k]) == s).collect();
                    match cands.iter().find(|&&k| diff_item(iw, &pg.items[k]).is_none()) {
                        Some(&k) => used[k] = true,
                        None => errs.push(format!("{}: {s}: {}", pw.key, cands.first().map(|&k| diff_item(iw, &pg.items[k]).unwrap()).unwrap_or("missing".into()))),
                    }
                }
                for (k, u) in used.iter().enumerate() {
                    if !u {
                        errs.push(format!("{}: extra {}", pw.key, sig(&pg.items[k])));
                    }
                }
                // 凡例の並び（線・棒・読み出し）も同じか
                let lw: Vec<String> = pw.items.iter().filter(|i| matches!(i, Item::Line { .. } | Item::Readout { .. } | Item::Bars { .. })).map(sig).collect();
                let lg: Vec<String> = pg.items.iter().filter(|i| matches!(i, Item::Line { .. } | Item::Readout { .. } | Item::Bars { .. })).map(sig).collect();
                if lw != lg {
                    errs.push(format!("{}: legend order {lw:?} vs {lg:?}", pw.key));
                }
            }
            if !errs.is_empty() {
                bad += 1;
                eprintln!("✗ {name}:\n  {}", errs.iter().take(8).cloned().collect::<Vec<_>>().join("\n  "));
            }
        }
        eprintln!("{} / {} cases match", cases.len() - bad, cases.len());
        assert_eq!(bad, 0);
    }
}

#[cfg(test)]
mod bench {
    #[test]
    fn timing() {
        let Ok(path) = std::env::var("MV_IND_CASES") else { return };
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let c = &cases[0];
        let cfg: crate::IndCfg = serde_json::from_value(c["cfg"].clone()).unwrap();
        let (b, server) = crate::model::Bars::from_json(&c["data"]);
        let t = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(super::merge(&b, &cfg, &server));
        }
        eprintln!("merge {} bars, all indicators: {:.2} ms", b.len(), t.elapsed().as_secs_f64() * 1000.0 / 20.0);
    }
}
