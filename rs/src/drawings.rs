//! 描画ツール（Python 版と同じ drawings.json 形式）
use crate::model::{hex, Bars};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};
use serde_json::{json, Value};

pub const DRAW: Color32 = Color32::from_rgb(0x29, 0x62, 0xff);
pub const AVWAP_COLORS: [&str; 6] = ["#ffd54f", "#4fc3f7", "#f48fb1", "#aed581", "#ffb74d", "#ce93d8"];
const FIB: [(f64, &str); 7] = [(0.0, "#787b86"), (0.236, "#f23645"), (0.382, "#ff9800"), (0.5, "#4caf50"),
                               (0.618, "#089981"), (0.786, "#00bcd4"), (1.0, "#787b86")];

/// 2点で描く種類
pub const TWO_POINT: [&str; 7] = ["trend", "arrow", "ray", "fib", "rect", "measure", "position"];

#[derive(Clone, Debug)]
pub struct Drawing {
    pub kind: String,
    /// [時刻, 価格]。水平線は時刻 NaN、垂直線・AVWAP は価格 NaN
    pub p: Vec<[f64; 2]>,
    pub text: String,
    pub color: Option<String>,
    /// 表示する時間足（None = すべて）
    pub tfs: Option<Vec<String>>,
    /// 描くペインのキー（None = 価格ペイン）
    pub pane: Option<String>,
    pub raw: Value,
}

impl Drawing {
    pub fn new(kind: &str, p: Vec<[f64; 2]>) -> Drawing {
        Drawing { kind: kind.into(), p, text: String::new(), color: None, tfs: None, pane: None, raw: Value::Null }
    }
    pub fn from_json(v: &Value) -> Drawing {
        let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string();
        let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(f64::NAN);
        let p = match kind.as_str() {
            k if TWO_POINT.contains(&k) => v["pts"].as_array().map(|a| a.iter().map(|q| [q[0].as_f64().unwrap_or(0.0), q[1].as_f64().unwrap_or(0.0)]).collect())
                .unwrap_or_default(),
            "hline" => vec![[f64::NAN, f("y")]],
            "vline" | "avwap" => vec![[f("t"), f64::NAN]],
            "text" => vec![[f("t"), f("y")]],
            _ => vec![],
        };
        Drawing { kind, p, text: v.get("text").and_then(|t| t.as_str()).unwrap_or("").into(),
                  color: v.get("color").and_then(|c| c.as_str()).map(String::from),
                  tfs: v.get("tfs").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()),
                  pane: v.get("pane").and_then(|p| p.as_str()).filter(|p| *p != "price").map(String::from),
                  raw: v.clone() }
    }
    pub fn to_json(&self) -> Value {
        let mut v = match self.kind.as_str() {
            k if TWO_POINT.contains(&k) => json!({"type": k, "pts": self.p.iter().map(|q| json!([q[0], q[1]])).collect::<Vec<_>>()}),
            "hline" => json!({"type": "hline", "y": self.p[0][1]}),
            "vline" | "avwap" => json!({"type": self.kind, "t": self.p[0][0]}),
            "text" => json!({"type": "text", "t": self.p[0][0], "y": self.p[0][1], "text": self.text}),
            _ => return self.raw.clone(),
        };
        if let Some(c) = &self.color {
            v["color"] = json!(c);
        }
        if let Some(t) = &self.tfs {
            v["tfs"] = json!(t);
        }
        if let Some(p) = &self.pane {
            v["pane"] = json!(p);
        }
        v
    }
    /// この時間足で表示するか
    pub fn visible(&self, tf: &str) -> bool {
        self.tfs.as_ref().map(|t| t.iter().any(|x| x == tf)).unwrap_or(true)
    }
    /// 描くペインのキー（価格ペインは "price"）
    pub fn pane_key(&self) -> &str {
        self.pane.as_deref().unwrap_or("price")
    }
    pub fn known(&self) -> bool {
        matches!(self.kind.as_str(), "trend" | "arrow" | "ray" | "fib" | "rect" | "measure" | "position" | "hline" | "vline" | "avwap" | "text")
    }
    pub fn color(&self, k_avwap: usize) -> Color32 {
        if let Some(c) = &self.color {
            return hex(c);
        }
        match self.kind.as_str() {
            "avwap" => hex(AVWAP_COLORS[k_avwap % AVWAP_COLORS.len()]),
            "fib" => hex("#787b86"),
            "measure" => hex("#d1d4dc"),
            _ => DRAW,
        }
    }
}

pub struct Ctx<'a> {
    pub bars: &'a Bars,
    pub r: Rect,
    pub x0: f64,
    pub ppb: f64,
    pub ya: f64,
    pub yb: f64,
    /// (口座金額, 1トレードのリスク %)
    pub risk: (f64, f64),
    /// このペインのキー（このキーの描画だけを描く・当たり判定する）
    pub pane: &'a str,
}

impl Ctx<'_> {
    pub fn xpx(&self, x: f64) -> f32 {
        self.r.left() + ((x - self.x0) * self.ppb) as f32
    }
    pub fn ypx(&self, y: f64) -> f32 {
        self.r.bottom() - ((y - self.ya) / (self.yb - self.ya)) as f32 * self.r.height()
    }
    pub fn pt(&self, q: [f64; 2]) -> Pos2 {
        Pos2::new(self.xpx(self.bars.t2x(q[0])), self.ypx(q[1]))
    }
    pub fn data(&self, p: Pos2) -> (f64, f64) {
        (self.x0 + (p.x - self.r.left()) as f64 / self.ppb,
         self.ya + (self.r.bottom() - p.y) as f64 / self.r.height() as f64 * (self.yb - self.ya))
    }
}

fn arrow_head(p: &egui::Painter, a: Pos2, b: Pos2, col: Color32) {
    let d = b - a;
    let l = d.length();
    if l < 1.0 {
        return;
    }
    let u = d / l;
    let n = Vec2::new(-u.y, u.x);
    let base = b - u * 13.0;
    p.add(Shape::convex_polygon(vec![b, base + n * 5.5, base - n * 5.5], col, Stroke::NONE));
}

fn ray_end(c: &Ctx, a: Pos2, b: Pos2) -> Pos2 {
    let d = b - a;
    if d.x.abs() < 1e-3 {
        return b;
    }
    let xe = if d.x > 0.0 { c.r.right() } else { c.r.left() };
    let k = (xe - a.x) / d.x;
    if k < 1.0 { b } else { a + d * k }
}

fn text_rect(p: &egui::Painter, pos: Pos2, text: &str) -> (Rect, std::sync::Arc<egui::Galley>) {
    let g = p.layout_no_wrap(text.to_string(), FontId::proportional(14.0), Color32::WHITE);
    let r = Rect::from_min_size(Pos2::new(pos.x, pos.y - g.size().y - 6.0), g.size() + Vec2::new(10.0, 6.0));
    (r, g)
}

pub fn span_text(secs: f64) -> String {
    if secs >= 86400.0 * 2.0 { format!("{:.0}d", secs / 86400.0) } else if secs >= 3600.0 { format!("{:.1}h", secs / 3600.0) } else { format!("{:.0}m", secs / 60.0) }
}

/// AVWAP の線（アンカー以前は NaN）
/// 基点のバーと、バー i での AVWAP の値（曲線全体は作らない）
pub fn avwap_at(bars: &Bars, d: &Drawing, i: usize) -> Option<(usize, f64)> {
    let i0 = bars.anchor_index(d.p[0][0])?;
    Some((i0, bars.anchored_vwap_at(i0, i)))
}

pub fn paint(p: &egui::Painter, c: &Ctx, ds: &[Drawing], selected: Option<usize>, hover: Option<Pos2>, dec: usize) {
    let mut k_av = 0;
    for (k, d) in ds.iter().enumerate() {
        if !d.known() || d.p.is_empty() || !d.visible(&c.bars.tf) || d.pane_key() != c.pane {
            if d.kind == "avwap" {
                k_av += 1;
            }
            continue;
        }
        let col = d.color(k_av);
        if d.kind == "avwap" {
            k_av += 1;
        }
        let sel = selected == Some(k);
        let w = if sel { 2.5 } else { 2.0 };
        let near = hover.map(|h| hit(c, d, h, p).is_some()).unwrap_or(false);
        let show_handles = (sel || near) && d.p.len() == 2;
        match d.kind.as_str() {
            "trend" | "arrow" | "ray" => {
                let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
                let e = if d.kind == "ray" { ray_end(c, a, b) } else { b };
                p.line_segment([a, e], Stroke::new(w, col));
                if d.kind == "arrow" {
                    arrow_head(p, a, b, col);
                }
            }
            "hline" => {
                let y = c.ypx(d.p[0][1]);
                p.line_segment([Pos2::new(c.r.left(), y), Pos2::new(c.r.right(), y)], Stroke::new(if sel { 2.0 } else { 1.5 }, col));
            }
            "vline" => {
                let x = c.xpx(c.bars.t2x(d.p[0][0]).round());
                p.line_segment([Pos2::new(x, c.r.top()), Pos2::new(x, c.r.bottom())], Stroke::new(if sel { 2.0 } else { 1.5 }, col));
                let i = c.bars.t2x(d.p[0][0]).round().clamp(0.0, (c.bars.len().max(1) - 1) as f64) as usize;
                let txt = chrono::DateTime::from_timestamp(c.bars.t.get(i).copied().unwrap_or(0), 0).unwrap_or_default()
                    .format(if crate::model::is_intraday(&c.bars.tf) { "%m/%d %H:%M" } else { "%a %Y-%m-%d" }).to_string();
                let g = p.layout_no_wrap(txt, FontId::proportional(11.0), Color32::WHITE);
                let br = Rect::from_min_size(Pos2::new(x - g.size().x / 2.0 - 4.0, c.r.bottom() - g.size().y - 6.0), g.size() + Vec2::new(8.0, 4.0));
                p.rect_filled(br, 2.0, col);
                p.galley(br.min + Vec2::new(4.0, 2.0), g, Color32::WHITE);
            }
            "rect" => {
                let rr = Rect::from_two_pos(c.pt(d.p[0]), c.pt(d.p[1]));
                p.rect_filled(rr, 0.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 45));
                p.rect_stroke(rr, 0.0, Stroke::new(if sel { 2.0 } else { 1.0 }, col), egui::StrokeKind::Middle);
            }
            "measure" => {
                let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
                let dy = d.p[1][1] - d.p[0][1];
                let up = dy >= 0.0;
                let fc = if up { Color32::from_rgba_unmultiplied(38, 166, 154, 45) } else { Color32::from_rgba_unmultiplied(239, 83, 80, 45) };
                p.rect_filled(Rect::from_two_pos(a, b), 0.0, fc);
                p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, Color32::from_rgb(0xd1, 0xd4, 0xdc)), 5.0, 4.0));
                let pct = if d.p[0][1] != 0.0 { dy / d.p[0][1] * 100.0 } else { f64::NAN };
                let bars_n = (c.bars.t2x(d.p[1][0]) - c.bars.t2x(d.p[0][0])).abs().round();
                let mut txt = format!("{:+.*} ({:+.2}%)\n{} bars · {}", dec, dy, pct, bars_n, span_text((d.p[1][0] - d.p[0][0]).abs()));
                if c.bars.atr.is_finite() && c.bars.atr > 0.0 {
                    txt += &format!("\n{:.1}× ATR", dy.abs() / c.bars.atr);
                }
                let tc = if up { hex("#26a69a") } else { hex("#ef5350") };
                let g = p.layout_no_wrap(txt, FontId::proportional(12.0), tc);
                let y = if up { b.y - g.size().y - 6.0 } else { b.y };
                let pos = Pos2::new((a.x.max(b.x) + 6.0).min(c.r.right() - g.size().x - 12.0), y.clamp(c.r.top() + 2.0, (c.r.bottom() - g.size().y - 8.0).max(c.r.top() + 2.0)));
                let br = Rect::from_min_size(pos, g.size() + Vec2::new(8.0, 6.0));
                p.rect_filled(br, 3.0, Color32::from_rgba_unmultiplied(19, 23, 34, 230));
                p.galley(br.min + Vec2::new(4.0, 3.0), g, tc);
            }
            "position" => paint_position(p, c, d, sel, dec),
            "fib" => {
                let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
                let (xl, xr) = (a.x.min(b.x), a.x.max(b.x));
                p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, col), 5.0, 4.0));
                let lv: Vec<(f64, Color32, f64)> = FIB.iter().map(|(l, cc)| (*l, hex(cc), d.p[1][1] + (d.p[0][1] - d.p[1][1]) * l)).collect();
                for w2 in lv.windows(2) {
                    let (_, c2, y2) = w2[1];
                    let y1 = w2[0].2;
                    p.rect_filled(Rect::from_two_pos(Pos2::new(xl, c.ypx(y1)), Pos2::new(xr, c.ypx(y2))), 0.0,
                                  Color32::from_rgba_unmultiplied(c2.r(), c2.g(), c2.b(), 28));
                }
                for (l, cc, y) in lv {
                    let yy = c.ypx(y);
                    p.line_segment([Pos2::new(xl, yy), Pos2::new(xr, yy)], Stroke::new(1.0, cc));
                    p.text(Pos2::new(xl + 3.0, yy - 2.0), Align2::LEFT_BOTTOM, format!("{l} ({:.*})", dec, y), FontId::proportional(10.0), cc);
                }
            }
            "text" => {
                let pos = c.pt(d.p[0]);
                let (rr, g) = text_rect(p, pos, &d.text);
                p.rect_filled(rr, 2.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 70));
                p.rect_stroke(rr, 2.0, Stroke::new(if sel { 2.0 } else { 1.0 }, col), egui::StrokeKind::Middle);
                p.galley(rr.min + Vec2::new(5.0, 3.0), g, Color32::WHITE);
            }
            "avwap" => {
                if let Some(i0) = c.bars.anchor_index(d.p[0][0]) {
                    // 画面の右端（+2 本）まで計算・描画すればよい
                    let end = ((c.x0 + c.r.width() as f64 / c.ppb).ceil() as i64 + 2).clamp(0, c.bars.len() as i64) as usize;
                    let y = c.bars.anchored_vwap_until(i0, end);
                    let a = ((c.x0.floor() as i64 - 1).max(i0 as i64)) as usize;
                    let pts: Vec<Pos2> = (a..end).filter(|&i| y[i].is_finite()).map(|i| Pos2::new(c.xpx(i as f64), c.ypx(y[i]))).collect();
                    if pts.len() >= 2 {
                        p.add(Shape::line(pts, Stroke::new(if sel { 2.4 } else { 1.6 }, col)));
                    }
                }
            }
            _ => {}
        }
        if show_handles {
            for q in &d.p {
                p.rect_stroke(Rect::from_center_size(c.pt(*q), Vec2::splat(7.0)), 0.0, Stroke::new(1.5, col), egui::StrokeKind::Middle);
            }
        }
    }
}

pub fn dist_seg(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    if l2 < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// 当たり判定: Some(0|1) = 端点、Some(2) = 全体
pub fn hit(c: &Ctx, d: &Drawing, h: Pos2, painter: &egui::Painter) -> Option<u8> {
    if !d.known() || d.p.is_empty() || !d.visible(&c.bars.tf) || d.pane_key() != c.pane {
        return None;
    }
    match d.kind.as_str() {
        "position" => {
            let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
            if h.distance(a) < 8.0 {
                return Some(0);
            }
            if h.distance(b) < 8.0 {
                return Some(1);
            }
            let (x0, x1) = (a.x.min(b.x), a.x.max(b.x).max(a.x.min(b.x) + 40.0));
            let (lo, hi) = position_span(c, d);
            (h.x >= x0 && h.x <= x1 && h.y >= hi.min(lo) && h.y <= hi.max(lo)).then_some(2)
        }
        "trend" | "arrow" | "ray" | "fib" | "measure" | "rect" => {
            let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
            if h.distance(a) < 8.0 {
                return Some(0);
            }
            if h.distance(b) < 8.0 {
                return Some(1);
            }
            let e = if d.kind == "ray" { ray_end(c, a, b) } else { b };
            if dist_seg(h, a, e) < 5.0 {
                return Some(2);
            }
            if d.kind == "rect" || d.kind == "fib" || d.kind == "measure" {
                let r = Rect::from_two_pos(a, b);
                let edge = (h.x - r.left()).abs() < 4.0 || (h.x - r.right()).abs() < 4.0 || (h.y - r.top()).abs() < 4.0 || (h.y - r.bottom()).abs() < 4.0;
                if r.expand(4.0).contains(h) && (edge || d.kind == "rect") {
                    return Some(2);
                }
            }
            None
        }
        "hline" => ((h.y - c.ypx(d.p[0][1])).abs() < 5.0).then_some(2),
        "vline" => ((h.x - c.xpx(c.bars.t2x(d.p[0][0]).round())).abs() < 5.0).then_some(2),
        "text" => text_rect(painter, c.pt(d.p[0]), &d.text).0.contains(h).then_some(2),
        "avwap" => {
            let x = c.data(h).0.round();
            if x < 0.0 || x >= c.bars.len() as f64 {
                return None;
            }
            let (i0, v) = avwap_at(c.bars, d, x as usize)?;
            if x < i0 as f64 {
                return None;
            }
            (v.is_finite() && (c.ypx(v) - h.y).abs() < 6.0).then_some(2)
        }
        _ => None,
    }
}

/// ドラッグで動かす（dx: バー数、dy: 価格）
pub fn drag(bars: &Bars, d: &mut Drawing, end: u8, x: f64, y: f64, dx: f64, dy: f64) {
    match (d.kind.as_str(), end) {
        (_, 0) | (_, 1) if d.p.len() == 2 => {
            d.p[end as usize] = [bars.x2t(x), y];
        }
        ("hline", _) => d.p[0][1] += dy,
        ("vline", _) | ("avwap", _) => d.p[0][0] = bars.x2t(bars.t2x(d.p[0][0]) + dx),
        _ => {
            for q in d.p.iter_mut() {
                q[0] = bars.x2t(bars.t2x(q[0]) + dx);
                if q[1].is_finite() {
                    q[1] += dy;
                }
            }
        }
    }
}

/// 垂直線・AVWAP はバーの位置にそろえる
pub fn snap(bars: &Bars, d: &mut Drawing) {
    if (d.kind == "vline" || d.kind == "avwap") && bars.len() > 0 {
        let i = bars.t2x(d.p[0][0]).round().clamp(0.0, (bars.len() - 1) as f64) as usize;
        d.p[0][0] = bars.t[i] as f64;
    }
}

/// 損切り〜3R の縦の範囲（画面座標）
fn position_span(c: &Ctx, d: &Drawing) -> (f32, f32) {
    let (entry, stop) = (d.p[0][1], d.p[1][1]);
    (c.ypx(stop), c.ypx(entry + (entry - stop) * 3.0))
}

pub struct PositionCalc {
    pub long: bool,
    pub entry: f64,
    pub stop: f64,
    pub per_share: f64,
    pub pct: f64,
    pub risk_usd: f64,
    pub shares: f64,
    pub value: f64,
    pub value_pct: f64,
    pub targets: [f64; 3],
}

pub fn position_calc(entry: f64, stop: f64, account: f64, risk_pct: f64) -> PositionCalc {
    let per = (entry - stop).abs();
    let risk_usd = account * risk_pct / 100.0;
    let shares = if per > 0.0 { (risk_usd / per).floor() } else { 0.0 };
    let value = shares * entry;
    let dir = if entry >= stop { 1.0 } else { -1.0 };
    PositionCalc {
        long: entry >= stop, entry, stop, per_share: per, pct: if entry != 0.0 { per / entry * 100.0 } else { f64::NAN },
        risk_usd, shares, value, value_pct: if account > 0.0 { value / account * 100.0 } else { f64::NAN },
        targets: [1.0, 2.0, 3.0].map(|r| entry + dir * per * r),
    }
}

fn money(v: f64) -> String {
    let s = format!("{:.0}", v.abs());
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}${out}", if v < 0.0 { "-" } else { "" })
}

/// ポジション（リスク計算）: 1点目 = エントリー、2点目 = 損切り（横幅は2点の時刻）
fn paint_position(p: &egui::Painter, c: &Ctx, d: &Drawing, sel: bool, dec: usize) {
    let (a, b) = (c.pt(d.p[0]), c.pt(d.p[1]));
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x).max(a.x.min(b.x) + 40.0));
    let k = position_calc(d.p[0][1], d.p[1][1], c.risk.0, c.risk.1);
    let ye = c.ypx(k.entry);
    let ys = c.ypx(k.stop);
    let red = Color32::from_rgba_unmultiplied(239, 83, 80, 50);
    let green = Color32::from_rgba_unmultiplied(38, 166, 154, 40);
    p.rect_filled(Rect::from_two_pos(Pos2::new(x0, ye), Pos2::new(x1, ys)), 0.0, red);
    p.rect_filled(Rect::from_two_pos(Pos2::new(x0, ye), Pos2::new(x1, c.ypx(k.targets[2]))), 0.0, green);
    let w = if sel { 2.0 } else { 1.2 };
    p.line_segment([Pos2::new(x0, ye), Pos2::new(x1, ye)], Stroke::new(w, hex("#d1d4dc")));
    p.line_segment([Pos2::new(x0, ys), Pos2::new(x1, ys)], Stroke::new(w, hex("#ef5350")));
    for (r, t) in k.targets.iter().enumerate() {
        let y = c.ypx(*t);
        p.extend(Shape::dashed_line(&[Pos2::new(x0, y), Pos2::new(x1, y)], Stroke::new(1.0, hex("#26a69a")), 4.0, 3.0));
        p.text(Pos2::new(x1 + 3.0, y), Align2::LEFT_CENTER, format!("{}R {:.*}", r + 1, dec, t), FontId::proportional(10.0), hex("#26a69a"));
    }
    let mut atr = if c.bars.atr.is_finite() && c.bars.atr > 0.0 { format!(", {:.1}× ATR", k.per_share / c.bars.atr) } else { String::new() };
    if c.bars.adr.is_finite() && c.bars.adr > 0.0 {
        atr += &format!(", {:.1}× ADR", k.pct / c.bars.adr);
    }
    let txt = format!("{} · Entry {:.*} · Stop {:.*} ({:.2}%{atr})\nRisk {} ({:.2}%) -> {} sh = {} ({:.0}% of account)",
                      if k.long { "Long" } else { "Short" }, dec, k.entry, dec, k.stop, k.pct, money(k.risk_usd), c.risk.1,
                      k.shares, money(k.value), k.value_pct);
    let g = p.layout_no_wrap(txt, FontId::proportional(12.0), Color32::WHITE);
    let below = if k.long { ys.max(ye) + 4.0 } else { ys.min(ye) - g.size().y - 10.0 };
    let lx = x0.min(c.r.right() - g.size().x - 14.0).max(c.r.left() + 2.0);
    let br = Rect::from_min_size(Pos2::new(lx, below.clamp(c.r.top() + 2.0, (c.r.bottom() - g.size().y - 8.0).max(c.r.top()))), g.size() + Vec2::new(10.0, 6.0));
    p.rect_filled(br, 3.0, Color32::from_rgba_unmultiplied(19, 23, 34, 235));
    p.galley(br.min + Vec2::new(5.0, 3.0), g, Color32::WHITE);
}
