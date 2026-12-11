//! チャート本体: ペイン・ローソク足・線・棒・軸・クロスヘア・パン/ズーム・描画ツール
use crate::drawings::{self as dw, Ctx, Drawing};
use crate::model::{hex, is_intraday, Bars, Item, Pane};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const UP: Color32 = Color32::from_rgb(0x26, 0xa6, 0x9a);
pub const DN: Color32 = Color32::from_rgb(0xef, 0x53, 0x50);
pub const TEXT: Color32 = Color32::from_rgb(0xd1, 0xd4, 0xdc);
pub const MUTED: Color32 = Color32::from_rgb(0x78, 0x7b, 0x86);
const AXIS_W: f32 = 70.0;
const TIME_H: f32 = 22.0;
const DIV_H: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Cursor,
    Trend,
    Arrow,
    Ray,
    HLine,
    VLine,
    Fib,
    Rect,
    Measure,
    Position,
    Text,
    Avwap,
}

impl Tool {
    pub const ALL: [(Tool, &'static str, &'static str); 12] = [
        (Tool::Cursor, "Cursor", "Normal mode (Esc)"),
        (Tool::Trend, "Trend", "Click two points"),
        (Tool::Arrow, "Arrow", "Click start and end"),
        (Tool::Ray, "Ray", "Click two points; extends to the right edge"),
        (Tool::HLine, "H-Line", "Click a price"),
        (Tool::VLine, "V-Line", "Click a bar"),
        (Tool::Fib, "Fib", "Fib retracement: click start (level 1) then end (level 0)"),
        (Tool::Rect, "Zone", "Click two corners"),
        (Tool::Measure, "Range", "Click start and end: change, %, bars, time, ATR multiple"),
        (Tool::Position, "Risk", "Position size: click the entry, then the stop (shares, $ risk, 1R–3R targets). Account / risk % in Settings -> Risk"),
        (Tool::Text, "Text", "Click to place text (double-click a note to edit)"),
        (Tool::Avwap, "AVWAP", "Click a bar to anchor a VWAP there"),
    ];
    fn kind(self) -> &'static str {
        match self {
            Tool::Trend => "trend",
            Tool::Arrow => "arrow",
            Tool::Ray => "ray",
            Tool::Fib => "fib",
            Tool::Rect => "rect",
            Tool::Measure => "measure",
            Tool::Position => "position",
            _ => "",
        }
    }
}

#[derive(Clone, Copy)]
enum Drag {
    None,
    Pan,
    YScale { pane: usize, y0: f64, y1: f64, start_y: f32 },
    YPan { pane: usize, y0: f64, y1: f64, start_y: f32 },
    Divider { k: usize },
    Handle { d: usize, end: u8, pane: usize },
}

/// カーソルが触れている線
struct HotLine<'a> {
    y: Cow<'a, [f64]>,
    breaks: Option<&'a [bool]>,
    color: Color32,
    width: f32,
    dash: bool,
    title: String,
    desc: String,
}

/// チャートから App への要望
#[derive(Default)]
pub struct Requests {
    pub close_pane: Option<String>,
    pub text_new: Option<(f64, f64)>,
    pub text_edit: Option<usize>,
    pub edit: Option<usize>,
    pub activated: bool,
}

pub struct Chart {
    pub bars: Arc<Bars>,
    pub panes: Vec<Pane>,
    pub x0: f64,
    pub x1: f64,
    pub weights: HashMap<String, f32>,
    pub y_manual: HashMap<String, (f64, f64)>,
    pub hidden: HashSet<String>,
    pub drawings: Vec<Drawing>,
    pub tool: Tool,
    pub selected: Option<usize>,
    pub watermark: bool,
    pub bg: Color32,
    pub grid: Color32,
    pub active: bool,
    pub risk: (f64, f64),
    /// 新しい描画を今の時間足だけに表示する
    pub new_tf_only: bool,
    pub hover_t: Option<f64>,
    pub ext_cross: Option<f64>,
    pub drawings_changed: bool,
    /// Text ツールでクリックしたペイン（None = 価格ペイン）
    pub text_pane: Option<String>,
    pub heights_changed: bool,
    pub hidden_changed: bool,
    pub req: Requests,
    /// 2点で描く描画の1点目（バー位置, 値, ペイン番号）
    pending: Option<(f64, f64, usize)>,
    drag: Drag,
    menu: Option<(usize, Pos2)>,
    legend_hits: Vec<(Rect, String)>,
}

impl Chart {
    pub fn new() -> Chart {
        Chart {
            bars: Arc::new(Bars::default()), panes: vec![], x0: 0.0, x1: 100.0, weights: HashMap::new(),
            y_manual: HashMap::new(), hidden: HashSet::new(), drawings: vec![], tool: Tool::Cursor, selected: None,
            watermark: true, bg: hex("#131722"), grid: hex("#1c2030"), active: false, risk: (100000.0, 1.0), new_tf_only: false, hover_t: None, ext_cross: None,
            drawings_changed: false, text_pane: None, heights_changed: false, hidden_changed: false, req: Requests::default(),
            pending: None, drag: Drag::None, menu: None, legend_hits: vec![],
        }
    }

    pub fn n(&self) -> usize {
        self.bars.len()
    }

    pub fn set_data(&mut self, bars: Arc<Bars>, panes: Vec<Pane>, keep_time: Option<(f64, f64)>) {
        // 銘柄・時間足が変わったら手動の縦軸範囲を捨てて自動に戻す（価格帯・出来高の桁が合わなくなるため）
        if self.bars.symbol != bars.symbol || self.bars.tf != bars.tf {
            self.y_manual.clear();
        }
        self.bars = bars;
        self.panes = panes;
        let n = self.n() as f64;
        match keep_time {
            Some((ta, tb)) if n > 0.0 => {
                let (a, b) = (self.bars.t2x(ta), self.bars.t2x(tb));
                if b - a > 2.0 && b > 0.0 && a < n {
                    self.x0 = a;
                    self.x1 = b;
                    self.clamp_view();
                } else {
                    self.reset_view();
                }
            }
            _ => self.reset_view(),
        }
        self.pending = None;
        self.selected = None;
    }

    pub fn reset_view(&mut self) {
        let n = self.n() as f64;
        let w = 150.0f64.min(n.max(10.0));
        self.x1 = n + 4.0;
        self.x0 = self.x1 - w - 4.0;
    }

    pub fn time_range(&self) -> (f64, f64) {
        (self.bars.x2t(self.x0), self.bars.x2t(self.x1))
    }

    pub fn set_time_range(&mut self, ta: f64, tb: f64) {
        if self.n() == 0 {
            return;
        }
        let (a, b) = (self.bars.t2x(ta), self.bars.t2x(tb));
        if b - a > 1.0 {
            self.x0 = a;
            self.x1 = b;
            self.clamp_view();
        }
    }

    /// 時間足が違うチャート: 右端の時刻だけ合わせる（幅はそのまま）
    pub fn set_right_time(&mut self, t: f64) {
        if self.n() == 0 {
            return;
        }
        let w = self.x1 - self.x0;
        self.x1 = self.bars.t2x(t);
        self.x0 = self.x1 - w;
        self.clamp_view();
    }

    fn clamp_view(&mut self) {
        let n = self.n() as f64;
        let mut w = (self.x1 - self.x0).clamp(8.0, (n * 1.1 + 50.0).max(20.0));
        if !w.is_finite() {
            w = 100.0;
        }
        let c = (self.x0 + self.x1) / 2.0;
        self.x0 = c - w / 2.0;
        self.x1 = c + w / 2.0;
        let (max_right, min_left) = (n + w * 0.6, -w * 0.6);
        if self.x1 > max_right {
            self.x1 = max_right;
            self.x0 = max_right - w;
        }
        if self.x0 < min_left {
            self.x0 = min_left;
            self.x1 = min_left + w;
        }
    }

    fn vis(&self) -> (usize, usize) {
        let n = self.n();
        ((self.x0.floor() as i64 - 1).max(0) as usize, ((self.x1.ceil() as i64 + 2).max(0) as usize).min(n))
    }

    fn is_hidden(&self, pane: &Pane, name: &str) -> bool {
        // 毎フレーム・系列ごとに呼ばれるので、何も隠していなければ文字列を作らない
        !self.hidden.is_empty() && !name.is_empty() && self.hidden.contains(&format!("{}:{}", pane.key, name))
    }

    // ------------------------------------------------------------ 描画
    pub fn ui(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let resp = ui.interact(rect, ui.scope_id().with("chart"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, self.bg);
        let n = self.n();
        if n == 0 || self.panes.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Loading…", FontId::proportional(16.0), MUTED);
            return;
        }
        if resp.is_pointer_button_down_on() || resp.clicked() || resp.secondary_clicked() {
            self.req.activated = true;
        }
        let plot = Rect::from_min_max(rect.min, Pos2::new(rect.max.x - AXIS_W, rect.max.y - TIME_H));
        let rects = self.pane_rects(plot);
        let hover = resp.hover_pos();
        self.handle_input(ui, &resp, plot, &rects, &painter);

        let ppb = plot.width() as f64 / (self.x1 - self.x0);
        let x0 = self.x0;
        let xpx = |x: f64| plot.left() + ((x - x0) * ppb) as f32;
        let (i0, i1) = self.vis();
        let own_i = hover.filter(|p| plot.contains(*p))
            .map(|p| ((x0 + (p.x - plot.left()) as f64 / ppb).round().clamp(0.0, (n - 1) as f64)) as usize);
        self.hover_t = own_i.map(|i| self.bars.t[i] as f64);
        let cross_i = own_i.or_else(|| self.ext_cross.map(|t| {
            let p = self.bars.t.partition_point(|&v| (v as f64) <= t);
            p.saturating_sub(1).min(n - 1)
        }));
        let show_i = cross_i.unwrap_or(n - 1);
        let ticks = self.time_ticks(i0, i1, ppb);
        let ranges: Vec<(f64, f64)> = (0..self.panes.len()).map(|k| self.y_range(k, i0, i1)).collect();
        // 線に触れているか調べるのは、選択ツールで何もドラッグしていないときだけ（凡例の上も除く）
        let probe = hover.filter(|h| self.tool == Tool::Cursor && plot.contains(*h) && !ui.input(|i| i.pointer.any_down())
                                     && !self.legend_hits.iter().any(|(r, _)| r.contains(*h)));
        let mut tip = None;
        self.legend_hits.clear();

        for k in 0..self.panes.len() {
            let r = rects[k];
            let (ya, yb) = ranges[k];
            let ypx = |y: f64| r.bottom() - ((y - ya) / (yb - ya)) as f32 * r.height();
            let p = painter.with_clip_rect(r);
            let pane = &self.panes[k];
            for &i in &ticks {
                let x = xpx(i as f64);
                p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], Stroke::new(1.0, self.grid));
            }
            let yt = nice_ticks(ya, yb, (r.height() / 40.0).max(2.0) as usize);
            for &y in &yt {
                p.line_segment([Pos2::new(r.left(), ypx(y)), Pos2::new(r.right(), ypx(y))], Stroke::new(1.0, self.grid));
            }
            if k == 0 && self.watermark {
                self.paint_watermark(&p, r);
            }
            for it in &pane.items {
                match it {
                    Item::Band { state, top, bot } => paint_band(&p, r, state, top, bot, i0, i1, &xpx),
                    Item::Shade { mask } => paint_shade(&p, r, mask, i0, i1, &xpx),
                    Item::Fill { y1, y2, color, names } if !names.iter().any(|nm| self.is_hidden(pane, nm)) => {
                        paint_fill(&p, y1, y2, i0, i1, &xpx, &ypx, *color)
                    }
                    _ => {}
                }
            }
            for it in &pane.items {
                match it {
                    Item::Candles => self.paint_candles(&p, i0, i1, ppb, &xpx, &ypx),
                    Item::Line { y, color, width, name, dash, breaks, .. } if !self.is_hidden(pane, name) => {
                        paint_line(&p, y, breaks.as_deref(), i0, i1, ppb, &xpx, &ypx, *color, *width, *dash)
                    }
                    Item::Bars { y, ci, colors, name, .. } if !self.is_hidden(pane, name) => {
                        paint_bars(&p, y, ci, colors, i0, i1, ppb, &xpx, &ypx)
                    }
                    Item::Level { y, color, .. } => {
                        let yy = ypx(*y);
                        p.extend(Shape::dashed_line(&[Pos2::new(r.left(), yy), Pos2::new(r.right(), yy)], Stroke::new(1.0, *color), 4.0, 4.0));
                    }
                    Item::Marks { y, mask, color, shape, pos, text, size } => {
                        paint_marks(&p, r, y, mask, *color, shape, pos, text, *size, i0, i1, &xpx, &ypx)
                    }
                    Item::Segs { x1, y1, x2, y2, labels, color } => {
                        for k in 0..x1.len() {
                            let (a, b) = (Pos2::new(xpx(x1[k]), ypx(y1[k])), Pos2::new(xpx(x2[k]), ypx(y2[k])));
                            p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.3, *color), 5.0, 3.0));
                            p.circle_filled(a, 2.5, *color);
                            p.circle_filled(b, 2.5, *color);
                            if let Some(lab) = labels.get(k) {
                                p.text(Pos2::new((a.x + b.x) / 2.0 + 4.0, (a.y + b.y) / 2.0), Align2::LEFT_CENTER, lab, FontId::proportional(11.0), *color);
                            }
                        }
                    }
                    Item::Info { lines } => {
                        let font = FontId::proportional(11.5);
                        let gs: Vec<_> = lines.iter().map(|(t, c)| p.layout_no_wrap(t.clone(), font.clone(), *c)).collect();
                        let w = gs.iter().map(|g| g.size().x).fold(0.0, f32::max);
                        let h: f32 = gs.iter().map(|g| g.size().y + 1.0).sum();
                        let br = Rect::from_min_size(Pos2::new(r.right() - w - 18.0, r.top() + 24.0), Vec2::new(w + 12.0, h + 6.0));
                        p.rect_filled(br, 3.0, Color32::from_rgba_unmultiplied(19, 23, 34, 200));
                        let mut yy = br.top() + 3.0;
                        for (g, (_, c)) in gs.into_iter().zip(lines) {
                            let gh = g.size().y;
                            p.galley(Pos2::new(br.left() + 6.0, yy), g, *c);
                            yy += gh + 1.0;
                        }
                    }
                    Item::Scatter { y, mask, color } => {
                        for i in i0..i1.min(y.len()) {
                            if mask.get(i).copied().unwrap_or(false) && y[i].is_finite() {
                                p.circle_filled(Pos2::new(xpx(i as f64), ypx(y[i])), 2.5, *color);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let pa_rect = Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(rect.right(), r.bottom()));
            let pa = painter.with_clip_rect(pa_rect);
            for &y in &yt {
                pa.text(Pos2::new(pa_rect.left() + 6.0, ypx(y)), Align2::LEFT_CENTER, fmt_val(y, pane.compact, pane.decimals),
                        FontId::proportional(11.0), MUTED);
            }
            if k == 0 {
                let last = self.bars.c[n - 1];
                let col = if last >= self.bars.o[n - 1] { UP } else { DN };
                p.extend(Shape::dashed_line(&[Pos2::new(r.left(), ypx(last)), Pos2::new(r.right(), ypx(last))], Stroke::new(1.0, col), 1.5, 3.0));
                label_box(&pa, Pos2::new(pa_rect.left() + 2.0, ypx(last)), &fmt_val(last, false, pane.decimals), col);
            }
            // 描画（各ペインに属するものだけ）
            let c = Ctx { bars: &self.bars, r, x0, ppb, ya, yb, risk: self.risk, pane: &pane.key };
            dw::paint(&p, &c, &self.drawings, self.selected, hover, pane.decimals);
            if let Some(h) = probe.filter(|h| r.contains(*h)) {
                if let Some(l) = self.line_at(pane, &c, h, i1) {
                    paint_glow(&p, &l, i0, i1, ppb, &xpx, &ypx);
                    let v = l.y.get(show_i).copied().filter(|v| v.is_finite()).map(|v| fmt_val(v, pane.compact, pane.decimals));
                    tip = Some((h, l.color, l.title, v, l.desc));
                }
            }
            for d in self.drawings.iter().filter(|d| d.kind == "hline" && !d.p.is_empty() && d.visible(&self.bars.tf) && d.pane_key() == pane.key) {
                label_box(&pa, Pos2::new(pa_rect.left() + 2.0, ypx(d.p[0][1])), &fmt_val(d.p[0][1], pane.compact, pane.decimals), d.color(0));
            }
            if let (Some((ax, ay, pk)), Some(h)) = (self.pending, hover) {
                if pk == k {
                    p.line_segment([Pos2::new(xpx(ax), ypx(ay)), h], Stroke::new(1.5, dw::DRAW));
                }
            }
            let dy = r.top() - DIV_H / 2.0;
            painter.line_segment([Pos2::new(rect.left(), dy), Pos2::new(rect.right(), dy)], Stroke::new(1.0, Color32::from_rgb(0x2a, 0x2e, 0x39)));
            let (pc, pd) = (pane.compact, pane.decimals);
            self.paint_legend(&painter, k, r, show_i);
            if let Some(h) = hover {
                if r.contains(h) && plot.contains(h) {
                    p.extend(Shape::dashed_line(&[Pos2::new(r.left(), h.y), Pos2::new(r.right(), h.y)], Stroke::new(1.0, MUTED), 3.0, 3.0));
                    let yv = ya + (r.bottom() - h.y) as f64 / r.height() as f64 * (yb - ya);
                    label_box(&pa, Pos2::new(pa_rect.left() + 2.0, h.y), &fmt_val(yv, pc, pd), Color32::from_rgb(0x36, 0x3a, 0x45));
                }
            }
        }
        let ta = Rect::from_min_max(Pos2::new(rect.left(), plot.bottom()), Pos2::new(plot.right(), rect.bottom()));
        let pt = painter.with_clip_rect(ta);
        for &i in &ticks {
            pt.text(Pos2::new(xpx(i as f64), ta.center().y), Align2::CENTER_CENTER, self.tick_label(i, ppb), FontId::proportional(11.0), MUTED);
        }
        if let Some(i) = cross_i {
            let x = xpx(i as f64);
            painter.with_clip_rect(plot).extend(Shape::dashed_line(&[Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0, MUTED), 3.0, 3.0));
            let g = painter.layout_no_wrap(self.date_text(i), FontId::proportional(11.0), Color32::WHITE);
            let br = Rect::from_center_size(Pos2::new(x, ta.center().y), g.size() + Vec2::new(10.0, 4.0));
            painter.rect_filled(br, 2.0, Color32::from_rgb(0x36, 0x3a, 0x45));
            painter.galley(br.min + Vec2::new(5.0, 2.0), g, Color32::WHITE);
        }
        if let Some((h, color, title, val, desc)) = tip {
            paint_tip(&painter, plot, h, color, title, val, desc);
        }
        if self.active {
            painter.rect_stroke(rect.shrink(1.0), 0.0, Stroke::new(1.5, dw::DRAW), egui::StrokeKind::Inside);
        }
        self.context_menu(ui);
    }

    fn context_menu(&mut self, ui: &egui::Ui) {
        let Some((d, pos)) = self.menu else { return };
        let mut close = false;
        egui::Area::new(egui::Id::unique(("dmenu", ui.scope_id()))).fixed_pos(pos).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                if ui.button("Edit coordinates…").clicked() {
                    self.req.edit = Some(d);
                    close = true;
                }
                if self.drawings.get(d).map(|x| x.kind == "text").unwrap_or(false) && ui.button("Edit text…").clicked() {
                    self.req.text_edit = Some(d);
                    close = true;
                }
                ui.horizontal(|ui| {
                    for c in ["#2962ff", "#f7c948", "#ef5350", "#26a69a", "#e040fb", "#ff9800", "#ffffff"] {
                        let (rr, rsp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                        ui.painter().rect_filled(rr, 3.0, hex(c));
                        if rsp.clicked() {
                            if let Some(dr) = self.drawings.get_mut(d) {
                                dr.color = Some(c.into());
                                self.drawings_changed = true;
                            }
                            close = true;
                        }
                    }
                });
                let tf = self.bars.tf.clone();
                ui.separator();
                ui.label(egui::RichText::new("Visible on timeframes").small().color(MUTED));
                if let Some(dr) = self.drawings.get_mut(d) {
                    let mut ch = false;
                    ui.horizontal(|ui| {
                        if ui.selectable_label(dr.tfs.is_none(), "All").clicked() {
                            dr.tfs = None;
                            ch = true;
                        }
                        if ui.selectable_label(dr.tfs.as_ref().map(|t| t.len() == 1 && t[0] == tf).unwrap_or(false), format!("Only {tf}")).clicked() {
                            dr.tfs = Some(vec![tf.clone()]);
                            ch = true;
                        }
                        let intr = ["5m", "15m", "30m", "1h", "4h"];
                        if ui.selectable_label(false, "Intraday").on_hover_text("5m – 4h").clicked() {
                            dr.tfs = Some(intr.iter().map(|x| x.to_string()).collect());
                            ch = true;
                        }
                        if ui.selectable_label(false, "Daily+").on_hover_text("1D – 1Y").clicked() {
                            dr.tfs = Some(["1D", "1W", "1M", "1Q", "1Y"].iter().map(|x| x.to_string()).collect());
                            ch = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for t in crate::model::TIMEFRAMES {
                            let mut on = dr.visible(t);
                            if ui.checkbox(&mut on, t).changed() {
                                let mut v: Vec<String> = crate::model::TIMEFRAMES.iter().filter(|x| dr.visible(x)).map(|x| x.to_string()).collect();
                                if on { v.push(t.to_string()) } else { v.retain(|x| x != t) }
                                v.sort_by_key(|x| crate::model::TIMEFRAMES.iter().position(|y| y == x));
                                dr.tfs = if v.len() == crate::model::TIMEFRAMES.len() { None } else { Some(v) };
                                ch = true;
                            }
                        }
                    });
                    if ch {
                        self.drawings_changed = true;
                        if !dr.visible(&tf) {
                            close = true;
                        }
                    }
                }
                ui.separator();
                if ui.button("Delete").clicked() {
                    if d < self.drawings.len() {
                        self.drawings.remove(d);
                        self.drawings_changed = true;
                    }
                    self.selected = None;
                    close = true;
                }
            });
        });
        if close || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
        }
    }

    fn pane_rects(&self, plot: Rect) -> Vec<Rect> {
        let np = self.panes.len();
        let avail = plot.height() - DIV_H * (np as f32 - 1.0);
        let ws: Vec<f32> = self.panes.iter().map(|p| *self.weights.get(&p.key).unwrap_or(&p.default_weight)).collect();
        let tot: f32 = ws.iter().sum::<f32>().max(1e-6);
        let mut hs: Vec<f32> = ws.iter().map(|w| (avail * w / tot).max(30.0)).collect();
        let rest: f32 = hs[1..].iter().sum();
        hs[0] = (avail - rest).max(30.0);
        let mut y = plot.top();
        hs.into_iter().map(|h| {
            let r = Rect::from_min_size(Pos2::new(plot.left(), y), Vec2::new(plot.width(), h));
            y += h + DIV_H;
            r
        }).collect()
    }

    fn y_range(&self, k: usize, i0: usize, i1: usize) -> (f64, f64) {
        let pane = &self.panes[k];
        if let Some(&r) = self.y_manual.get(&pane.key) {
            return r;
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut upd = |v: f64| {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        };
        let mut has_bars = false;
        for it in &pane.items {
            match it {
                Item::Candles => (i0..i1).for_each(|i| {
                    upd(self.bars.l[i]);
                    upd(self.bars.h[i]);
                }),
                Item::Line { y, ranged: true, name, .. } if !self.is_hidden(pane, name) => (i0..i1.min(y.len())).for_each(|i| upd(y[i])),
                Item::Bars { y, ranged: true, name, .. } if !self.is_hidden(pane, name) => {
                    has_bars = true;
                    (i0..i1.min(y.len())).for_each(|i| upd(y[i]))
                }
                _ => {}
            }
        }
        if pane.floor0 || has_bars {
            upd(0.0);
        }
        if let Some((a, b)) = pane.fixed {
            upd(a);
            upd(b);
        }
        drop(upd);
        if !lo.is_finite() {
            return (0.0, 1.0);
        }
        if hi - lo < 1e-12 {
            hi += 1.0;
            lo -= 1.0;
        }
        let pad = (hi - lo) * 0.08;
        (if pane.floor0 && lo >= 0.0 { lo } else { lo - pad }, hi + pad)
    }

    fn time_ticks(&self, i0: usize, i1: usize, ppb: f64) -> Vec<usize> {
        let target = 110.0 / ppb;
        let st = *[1usize, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000].iter().find(|&&s| s as f64 >= target).unwrap_or(&10000);
        (i0..i1).filter(|i| i % st == 0).collect()
    }

    fn tick_label(&self, i: usize, ppb: f64) -> String {
        let dt = chrono::DateTime::from_timestamp(self.bars.t[i], 0).unwrap_or_default().naive_utc();
        if is_intraday(&self.bars.tf) {
            if ppb * 78.0 < 110.0 { dt.format("%m/%d").to_string() } else { dt.format("%m/%d %H:%M").to_string() }
        } else if matches!(self.bars.tf.as_str(), "1M" | "1Q" | "1Y") {
            dt.format("%Y-%m").to_string()
        } else {
            dt.format("%Y-%m-%d").to_string()
        }
    }

    pub fn date_text(&self, i: usize) -> String {
        let dt = chrono::DateTime::from_timestamp(self.bars.t[i], 0).unwrap_or_default().naive_utc();
        if is_intraday(&self.bars.tf) {
            dt.format("%a %Y-%m-%d %H:%M").to_string()
        } else if matches!(self.bars.tf.as_str(), "1M" | "1Q" | "1Y") {
            dt.format("%Y-%m").to_string()
        } else {
            dt.format("%a %Y-%m-%d").to_string()
        }
    }

    fn paint_watermark(&self, p: &egui::Painter, r: Rect) {
        let sym = &self.bars.symbol;
        let size = (r.height() * 0.26).min(r.width() / (0.68 * sym.len().max(4) as f32)).max(12.0);
        let dark = (self.bg.r() as u32 + self.bg.g() as u32 + self.bg.b() as u32) < 384;
        let col = if dark { Color32::from_rgba_unmultiplied(255, 255, 255, 14) } else { Color32::from_rgba_unmultiplied(0, 0, 0, 18) };
        p.text(r.center() - Vec2::new(0.0, size * 0.15), Align2::CENTER_CENTER, sym, FontId::proportional(size), col);
        p.text(r.center() + Vec2::new(0.0, size * 0.55), Align2::CENTER_CENTER, &self.bars.tf, FontId::proportional(size * 0.32), col);
    }

    fn paint_candles(&self, p: &egui::Painter, i0: usize, i1: usize, ppb: f64, xpx: &dyn Fn(f64) -> f32, ypx: &dyn Fn(f64) -> f32) {
        let b = &self.bars;
        let k = if ppb >= 0.75 { 1 } else { (1.0 / ppb).round().max(1.0) as usize };
        let mut shapes = Vec::with_capacity((i1 - i0) / k * 2 + 4);
        let bw = (ppb * 0.68) as f32;
        let mut i = i0 - i0 % k;
        while i < i1 {
            let j = (i + k).min(i1);
            let (mut hi, mut lo) = (f64::NEG_INFINITY, f64::INFINITY);
            for m in i..j {
                if b.h[m].is_finite() { hi = hi.max(b.h[m]); }
                if b.l[m].is_finite() { lo = lo.min(b.l[m]); }
            }
            let (o, c) = (b.o[i], b.c[j - 1]);
            if hi.is_finite() && lo.is_finite() {
                let col = if c >= o { UP } else { DN };
                let x = xpx((i + j - 1) as f64 / 2.0);
                shapes.push(Shape::line_segment([Pos2::new(x, ypx(hi)), Pos2::new(x, ypx(lo))], Stroke::new(1.0, col)));
                if ppb >= 3.0 {
                    let (ya, yb) = (ypx(o), ypx(c));
                    shapes.push(Shape::rect_filled(Rect::from_min_size(Pos2::new(x - bw / 2.0, ya.min(yb)), Vec2::new(bw, (ya - yb).abs().max(1.0))), 0.0, col));
                }
            }
            i = j;
        }
        p.extend(shapes);
    }

    /// カーソル h に触れている線（いちばん近いもの。同じ距離なら上に描かれている方）
    fn line_at<'a>(&'a self, pane: &'a Pane, c: &Ctx, h: Pos2, i1: usize) -> Option<HotLine<'a>> {
        let mut best: Option<(f32, HotLine<'a>)> = None;
        for it in &pane.items {
            let Item::Line { y, color, width, name, dash, breaks, .. } = it else { continue };
            if name.is_empty() || self.is_hidden(pane, name) {
                continue;
            }
            let dist = line_dist(c, y, breaks.as_deref(), h);
            if dist <= HOT_PX && best.as_ref().is_none_or(|b| dist <= b.0) {
                let (title, desc) = describe(pane, name);
                best = Some((dist, HotLine { y: Cow::Borrowed(y), breaks: breaks.as_deref(), color: opaque(*color), width: *width, dash: *dash, title, desc }));
            }
        }
        // 描画ツールの AVWAP
        for (k_av, d) in self.drawings.iter().filter(|d| d.kind == "avwap").enumerate() {
            if d.p.is_empty() || !d.visible(&self.bars.tf) || d.pane_key() != pane.key {
                continue;
            }
            let Some(a) = self.bars.anchor_index(d.p[0][0]) else { continue };
            let y = self.bars.anchored_vwap_until(a, i1);
            let dist = line_dist(c, &y, None, h);
            if dist <= HOT_PX && best.as_ref().is_none_or(|b| dist <= b.0) {
                best = Some((dist, HotLine { y: Cow::Owned(y), breaks: None, color: opaque(d.color(k_av)), width: 1.6, dash: false,
                                             title: "Anchored VWAP".into(),
                                             desc: format!("Volume-weighted average price since {}", self.date_text(a)) }));
            }
        }
        best.map(|b| b.1)
    }

    fn paint_legend(&mut self, painter: &egui::Painter, k: usize, r: Rect, i: usize) {
        let font = FontId::proportional(12.0);
        let mut x = r.left() + 8.0;
        let mut y = r.top() + 4.0;
        let mut hits = vec![];
        let bg = Color32::from_rgba_unmultiplied(self.bg.r(), self.bg.g(), self.bg.b(), 190);
        let mut put = |txt: String, col: Color32, x: &mut f32, key: Option<String>, strike: bool| {
            let g = painter.layout_no_wrap(txt, font.clone(), col);
            if *x + g.size().x > r.right() - 8.0 && *x > r.left() + 60.0 {
                *x = r.left() + 8.0;          // 入りきらない凡例は次の行へ
                y += g.size().y + 2.0;
            }
            let rr = Rect::from_min_size(Pos2::new(*x, y), g.size());
            painter.rect_filled(rr.expand2(Vec2::new(4.0, 1.0)), 2.0, bg);
            painter.galley(rr.min, g, col);
            if strike {
                painter.line_segment([Pos2::new(rr.left(), rr.center().y), Pos2::new(rr.right(), rr.center().y)], Stroke::new(1.0, col));
            }
            if let Some(kk) = key {
                hits.push((rr, kk));
            }
            *x += rr.width() + 8.0;
        };
        let pane = &self.panes[k];
        let b = &self.bars;
        if k == 0 {
            put(format!("{} · {}", b.symbol, b.tf), Color32::WHITE, &mut x, None, false);
            put(self.date_text(i), MUTED, &mut x, None, false);
            let prev = if i > 0 { b.c[i - 1] } else { b.o[i] };
            let col = if b.c[i] >= b.o[i] { UP } else { DN };
            let chg = if prev != 0.0 { (b.c[i] / prev - 1.0) * 100.0 } else { 0.0 };
            let d = pane.decimals;
            put(format!("O {:.d$} H {:.d$} L {:.d$} C {:.d$} ({:+.2}%)", b.o[i], b.h[i], b.l[i], b.c[i], chg), col, &mut x, None, false);
        } else {
            put("×".into(), MUTED, &mut x, Some(format!("\u{0}close:{}", pane.show_key)), false);
            put(pane.title.clone(), TEXT, &mut x, None, false);
        }
        for it in &pane.items {
            let (name, yv, col, toggle) = match it {
                Item::Line { y, color, name, .. } => (name, y.get(i).copied(), *color, true),
                Item::Bars { y, ci, colors, name, .. } => {
                    let c = colors.get(ci.get(i).copied().unwrap_or(0) as usize).copied().unwrap_or(TEXT);
                    (name, y.get(i).copied(), Color32::from_rgb(c.r(), c.g(), c.b()), true)
                }
                Item::Readout { y, color, name } => (name, y.get(i).copied(), *color, false),
                Item::Level { label, color, .. } if !label.is_empty() => (label, None, *color, false),
                _ => continue,
            };
            if name.is_empty() {
                continue;
            }
            let hid = self.is_hidden(pane, name);
            let txt = match yv {
                Some(v) if v.is_finite() && !hid => format!("{name} {}", fmt_val(v, pane.compact, pane.decimals)),
                Some(_) if !hid => format!("{name} —"),
                None if matches!(it, Item::Level { .. }) => format!("—{name}"),
                _ => name.clone(),
            };
            let c = if hid { MUTED } else { col };
            put(txt, c, &mut x, toggle.then(|| format!("{}:{}", pane.key, name)), hid);
        }
        if k == 0 {
            let mut k_av = 0;
            for d in self.drawings.iter().filter(|d| d.kind == "avwap") {
                if !d.visible(&b.tf) {
                    k_av += 1;
                    continue;
                }
                if let Some((_, v)) = dw::avwap_at(b, d, i) {
                    let lab = chrono::DateTime::from_timestamp(d.p[0][0] as i64, 0).unwrap_or_default().format("%Y-%m-%d");
                    let s = if v.is_finite() { format!("AVWAP {lab} {:.*}", pane.decimals, v) } else { format!("AVWAP {lab} —") };
                    put(s, d.color(k_av), &mut x, None, false);
                }
                k_av += 1;
            }
        }
        self.legend_hits.extend(hits);
    }

    // ------------------------------------------------------------ 入力
    fn handle_input(&mut self, ui: &egui::Ui, resp: &egui::Response, plot: Rect, rects: &[Rect], painter: &egui::Painter) {
        let ppb = plot.width() as f64 / (self.x1 - self.x0);
        let hover = resp.hover_pos();
        let (i0, i1) = self.vis();
        let ranges: Vec<(f64, f64)> = (0..self.panes.len()).map(|k| self.y_range(k, i0, i1)).collect();
        let pane_at = |p: Pos2| rects.iter().position(|r| p.y >= r.top() && p.y <= r.bottom());
        let div_at = |p: Pos2| (1..rects.len()).find(|&k| (p.y - (rects[k].top() - DIV_H / 2.0)).abs() <= DIV_H / 2.0 + 1.0);
        let bars = self.bars.clone();
        let keys: Vec<String> = self.panes.iter().map(|p| p.key.clone()).collect();
        let ctxs: Vec<Ctx> = (0..self.panes.len()).map(|k| Ctx { bars: &bars, r: rects[k], x0: self.x0, ppb, ya: ranges[k].0,
                                                                     yb: ranges[k].1, risk: self.risk, pane: &keys[k] }).collect();
        // 当たり判定: (描画の番号, 端点 0|1 / 全体 2, ペイン番号)
        let hit_any = |ds: &[Drawing], h: Pos2| -> Option<(usize, u8, usize)> {
            let k = rects.iter().position(|r| r.contains(h))?;
            ds.iter().enumerate().rev().find_map(|(d, dr)| dw::hit(&ctxs[k], dr, h, painter).map(|e| (d, e, k)))
        };

        if let Some(h) = hover {
            if div_at(h).is_some() || (h.x > plot.right() && h.y < plot.bottom()) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            } else if self.tool != Tool::Cursor && plot.contains(h) {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            } else if self.legend_hits.iter().any(|(r, _)| r.contains(h)) {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
        }

        // ホイール
        if let Some(h) = hover {
            let (scroll, zoom, shift) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift));
            if plot.contains(h) || h.y > plot.bottom() {
                let mx = self.x0 + (h.x - plot.left()) as f64 / ppb;
                if shift && scroll.y != 0.0 {
                    let d = -(scroll.y as f64) / ppb;
                    self.x0 += d;
                    self.x1 += d;
                } else {
                    let dy = (scroll.y + scroll.x) as f64;
                    if dy != 0.0 || zoom != 1.0 {
                        let f = (-dy * 0.0025).exp() / zoom as f64;
                        self.x0 = mx - (mx - self.x0) * f;
                        self.x1 = mx + (self.x1 - mx) * f;
                    }
                }
                self.clamp_view();
            } else if h.x > plot.right() && scroll.y != 0.0 {
                if let Some(k) = pane_at(h) {
                    let (ya, yb) = ranges[k];
                    let c = (ya + yb) / 2.0;
                    let f = (-(scroll.y as f64) * 0.003).exp();
                    self.y_manual.insert(self.panes[k].key.clone(), (c - (c - ya) * f, c + (yb - c) * f));
                }
            }
        }

        if resp.double_clicked() {
            if let Some(h) = hover {
                if h.x > plot.right() {
                    if let Some(k) = pane_at(h) {
                        self.y_manual.remove(&self.panes[k].key);
                    }
                } else if let Some(k) = div_at(h) {
                    self.weights.remove(&self.panes[k].key);
                    self.weights.remove(&self.panes[k - 1].key);
                    self.heights_changed = true;
                } else if let Some((d, _, _)) = hit_any(&self.drawings, h) {
                    if self.drawings[d].kind == "text" {
                        self.req.text_edit = Some(d);
                    }
                } else if self.tool == Tool::Cursor {
                    self.y_manual.clear();
                    self.reset_view();
                }
            }
        }

        if resp.clicked() {
            if let Some(h) = hover {
                self.menu = None;
                if let Some((_, key)) = self.legend_hits.iter().find(|(r, _)| r.contains(h)).cloned() {
                    if let Some(sk) = key.strip_prefix("\u{0}close:") {
                        self.req.close_pane = Some(sk.to_string());
                    } else if !self.hidden.remove(&key) {
                        self.hidden.insert(key);
                    }
                    self.hidden_changed = true;
                } else if let Some(k) = pane_at(h).filter(|_| plot.contains(h)) {
                    // 2点目は1点目と同じペインの目盛りで読む（別のペインをクリックしても同じペインに描く）
                    let k = self.pending.map(|p| p.2).filter(|&pk| pk < ctxs.len()).unwrap_or(k);
                    let (x, y) = ctxs[k].data(h);
                    let t = bars.x2t(x);
                    let snap_t = || bars.t[x.round().clamp(0.0, (bars.len() - 1) as f64) as usize] as f64;
                    let pane = (k > 0).then(|| keys[k].clone());
                    let price_only = matches!(self.tool, Tool::Avwap | Tool::Position);
                    match self.tool {
                        Tool::Cursor => self.selected = hit_any(&self.drawings, h).map(|(d, _, _)| d),
                        // AVWAP とポジションサイズは価格に対するものなので価格ペインだけ
                        _ if price_only && k != 0 => {}
                        Tool::HLine => self.add(Drawing::new("hline", vec![[f64::NAN, y]]), pane),
                        Tool::VLine => self.add(Drawing::new("vline", vec![[snap_t(), f64::NAN]]), pane),
                        Tool::Avwap => self.add(Drawing::new("avwap", vec![[snap_t(), f64::NAN]]), pane),
                        Tool::Text => {
                            self.req.text_new = Some((t, y));
                            self.text_pane = pane;
                            self.tool = Tool::Cursor;
                        }
                        tool => {
                            if let Some((ax, ay, _)) = self.pending.take() {
                                self.add(Drawing::new(tool.kind(), vec![[bars.x2t(ax), ay], [t, y]]), pane);
                            } else {
                                self.pending = Some((x, y, k));
                            }
                        }
                    }
                }
            }
        }
        if resp.secondary_clicked() {
            if let Some(h) = hover {
                if let Some((d, _, _)) = hit_any(&self.drawings, h) {
                    self.selected = Some(d);
                    self.menu = Some((d, h));
                }
            }
        }
        if resp.has_focus() || resp.hovered() || self.active {
            if ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) && !ui.ctx().text_edit_focused() {
                if let Some(d) = self.selected.take() {
                    if d < self.drawings.len() {
                        self.drawings.remove(d);
                        self.drawings_changed = true;
                    }
                }
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ui.ctx().text_edit_focused() {
            self.pending = None;
            self.tool = Tool::Cursor;
            self.selected = None;
        }

        if resp.drag_started() {
            let p = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or_default();
            self.drag = if let Some(k) = div_at(p) {
                Drag::Divider { k }
            } else if p.x > plot.right() && p.y < plot.bottom() {
                pane_at(p).map(|k| Drag::YScale { pane: k, y0: ranges[k].0, y1: ranges[k].1, start_y: p.y }).unwrap_or(Drag::None)
            } else if let Some((d, end, pane)) = (self.tool == Tool::Cursor).then(|| hit_any(&self.drawings, p)).flatten() {
                self.selected = Some(d);
                Drag::Handle { d, end, pane }
            } else if let Some(k) = pane_at(p).filter(|k| self.y_manual.contains_key(&self.panes[*k].key)) {
                Drag::YPan { pane: k, y0: ranges[k].0, y1: ranges[k].1, start_y: p.y }
            } else {
                Drag::Pan
            };
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            let p = resp.interact_pointer_pos().unwrap_or_default();
            match self.drag {
                Drag::Pan | Drag::YPan { .. } => {
                    let dx = -(d.x as f64) / ppb;
                    self.x0 += dx;
                    self.x1 += dx;
                    self.clamp_view();
                    if let Drag::YPan { pane, y0, y1, start_y } = self.drag {
                        let dy = (p.y - start_y) as f64 / rects[pane].height() as f64 * (y1 - y0);
                        self.y_manual.insert(self.panes[pane].key.clone(), (y0 + dy, y1 + dy));
                    }
                }
                Drag::YScale { pane, y0, y1, start_y } => {
                    let f = ((p.y - start_y) as f64 * 0.005).exp();
                    let c = (y0 + y1) / 2.0;
                    self.y_manual.insert(self.panes[pane].key.clone(), (c - (c - y0) * f, c + (y1 - c) * f));
                }
                Drag::Divider { k } => {
                    let tot_h: f32 = rects.iter().map(|r| r.height()).sum();
                    let tot_w: f32 = self.panes.iter().map(|p| *self.weights.get(&p.key).unwrap_or(&p.default_weight)).sum();
                    let per = tot_w / tot_h.max(1.0);
                    let (ka, kb) = (self.panes[k - 1].key.clone(), self.panes[k].key.clone());
                    let wa = *self.weights.get(&ka).unwrap_or(&self.panes[k - 1].default_weight);
                    let wb = *self.weights.get(&kb).unwrap_or(&self.panes[k].default_weight);
                    let (na, nb) = (wa + d.y * per, wb - d.y * per);
                    if na >= 30.0 * per && nb >= 30.0 * per {
                        self.weights.insert(ka, na);
                        self.weights.insert(kb, nb);
                    }
                }
                Drag::Handle { d: di, end, pane } => {
                    if let (Some(c), Some(dr)) = (ctxs.get(pane), self.drawings.get_mut(di)) {
                        let (x, y) = c.data(p);
                        let (px, py) = c.data(p - d);
                        dw::drag(&bars, dr, end, x, y, x - px, y - py);
                    }
                }
                Drag::None => {}
            }
        }
        if resp.drag_stopped() {
            match self.drag {
                Drag::Handle { d, .. } => {
                    if let Some(dr) = self.drawings.get_mut(d) {
                        dw::snap(&bars, dr);
                    }
                    self.drawings_changed = true;
                }
                Drag::Divider { .. } => self.heights_changed = true,
                _ => {}
            }
            self.drag = Drag::None;
        }
    }

    fn add(&mut self, mut d: Drawing, pane: Option<String>) {
        d.pane = pane;
        if self.new_tf_only {
            d.tfs = Some(vec![self.bars.tf.clone()]);
        }
        self.drawings.push(d);
        self.drawings_changed = true;
        self.tool = Tool::Cursor;
    }
}

/// 線に触れたとみなす距離（px）
const HOT_PX: f32 = 5.0;

fn opaque(c: Color32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

/// カーソルと線の距離（px）。カーソルの左右 HOT_PX にかかる区間だけ調べる
fn line_dist(c: &Ctx, y: &[f64], breaks: Option<&[bool]>, h: Pos2) -> f32 {
    let x = c.data(h).0;
    let half = HOT_PX as f64 / c.ppb;
    let a = (x - half).floor().max(0.0) as usize;
    let b = ((x + half).ceil().max(0.0) as usize).min(y.len().saturating_sub(1));
    let pt = |i: usize| Pos2::new(c.xpx(i as f64), c.ypx(y[i]));
    (a..b).filter(|&i| y[i].is_finite() && y[i + 1].is_finite() && !breaks.is_some_and(|bk| bk.get(i + 1) == Some(&true)))
        .map(|i| dw::dist_seg(h, pt(i), pt(i + 1)))
        .fold(f32::INFINITY, f32::min)
}

/// 線の名前と説明。凡例の短い名前だけでは分からないもの（upper など）は補う
fn describe(pane: &Pane, name: &str) -> (String, String) {
    // 上限・下限の線の設定値は、同じペインの中心線の名前「BB(20,2) mid」「KC(20,2,10)」から取る
    let params = |pre: &str| pane.items.iter().find_map(|it| match it {
        Item::Line { name, .. } => name.strip_prefix(pre)?.split(')').next().map(String::from),
        _ => None,
    }).unwrap_or_default();
    let period = |pre: &str| name.strip_prefix(pre).and_then(|s| s.parse::<u32>().ok());
    if let Some(n) = period("EMA") {
        return (name.into(), format!("Exponential moving average of the close, {n} bars"));
    }
    if let Some(n) = period("SMA") {
        let of = match pane.key.as_str() {
            "price" => "the close",
            "volume" => "volume",
            "dvol" => "dollar volume",
            _ => "this pane's series",
        };
        return (name.into(), format!("Simple moving average of {of}, {n} bars"));
    }
    if pane.key == "price" {
        let (bb, kc) = (params("BB("), params("KC("));
        let bb_k = bb.split(',').nth(1).unwrap_or("").to_string();
        let bb_n = bb.split(',').next().unwrap_or("").to_string();
        let kv: Vec<&str> = kc.split(',').collect();
        let kp = |i: usize| kv.get(i).copied().unwrap_or("");
        match name {
            "upper" => return (format!("Bollinger upper ({bb})"), format!("{bb_n}-bar SMA + {bb_k} standard deviations")),
            "lower" => return (format!("Bollinger lower ({bb})"), format!("{bb_n}-bar SMA − {bb_k} standard deviations")),
            "KC upper" => return (format!("Keltner upper ({kc})"), format!("{}-bar EMA + {} × ATR({})", kp(0), kp(1), kp(2))),
            "KC lower" => return (format!("Keltner lower ({kc})"), format!("{}-bar EMA − {} × ATR({})", kp(0), kp(1), kp(2))),
            _ if name.starts_with("BB(") => return (format!("Bollinger middle ({bb})"), format!("{bb_n}-bar SMA of the close")),
            _ if name.starts_with("KC(") => return (format!("Keltner middle ({kc})"), format!("{}-bar EMA of the close", kp(0))),
            _ if name.starts_with("AVWAP ER") => return (name.into(), "Volume-weighted average price since the last earnings".into()),
            _ if name.starts_with("VWAP(") => {
                let anc = name.trim_start_matches("VWAP(").trim_end_matches(')');
                return (name.into(), format!("Volume-weighted average price, anchor: {anc}"));
            }
            _ => {}
        }
    }
    (name.into(), pane.title.clone())
}

/// 触れている線を光らせる（太い半透明の線を重ねた上に、明るくした線）
fn paint_glow(p: &egui::Painter, l: &HotLine, i0: usize, i1: usize, ppb: f64, xpx: &dyn Fn(f64) -> f32, ypx: &dyn Fn(f64) -> f32) {
    let c = l.color;
    for (w, a) in [(12.0, 28), (8.0, 45), (4.5, 80)] {
        paint_line(p, &l.y, l.breaks, i0, i1, ppb, xpx, ypx, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a), l.width + w, false);
    }
    let up = |v: u8| v + ((255 - v) as f32 * 0.45) as u8;
    paint_line(p, &l.y, l.breaks, i0, i1, ppb, xpx, ypx, Color32::from_rgb(up(c.r()), up(c.g()), up(c.b())), l.width + 0.8, l.dash);
}

/// 触れている線の名前・値・説明。カーソルの右下（はみ出すなら反対側）に出す
fn paint_tip(p: &egui::Painter, area: Rect, h: Pos2, color: Color32, title: String, val: Option<String>, desc: String) {
    let g1 = p.layout_no_wrap(title, FontId::proportional(14.0), color);
    let g2 = p.layout_no_wrap(val.unwrap_or_default(), FontId::proportional(14.0), Color32::WHITE);
    let g3 = p.layout_no_wrap(desc, FontId::proportional(11.5), TEXT);
    let top_h = g1.size().y.max(g2.size().y);
    let size = Vec2::new((g1.size().x + 10.0 + g2.size().x).max(g3.size().x) + 16.0, top_h + g3.size().y + 13.0);
    let x = if h.x + 14.0 + size.x > area.right() { h.x - 14.0 - size.x } else { h.x + 14.0 };
    let y = if h.y + 14.0 + size.y > area.bottom() { h.y - 14.0 - size.y } else { h.y + 14.0 };
    let r = Rect::from_min_size(Pos2::new(x.max(area.left()), y.max(area.top())), size);
    p.rect(r, 4.0, Color32::from_rgba_unmultiplied(0x1e, 0x22, 0x2d, 240), Stroke::new(1.0, color), egui::StrokeKind::Inside);
    let o = r.min + Vec2::new(8.0, 5.0);
    let x2 = o.x + g1.size().x + 10.0;
    p.galley(o, g1, color);
    p.galley(Pos2::new(x2, o.y), g2, Color32::WHITE);
    p.galley(Pos2::new(o.x, o.y + top_h + 3.0), g3, TEXT);
}

fn paint_line(p: &egui::Painter, y: &[f64], breaks: Option<&[bool]>, i0: usize, i1: usize, ppb: f64, xpx: &dyn Fn(f64) -> f32,
              ypx: &dyn Fn(f64) -> f32, color: Color32, width: f32, dash: bool) {
    let stroke = Stroke::new(width, color);
    let a = i0.saturating_sub(1);
    let b = (i1 + 1).min(y.len());
    let mut pts: Vec<Pos2> = Vec::with_capacity(512);
    let flush = |pts: &mut Vec<Pos2>| {
        if pts.len() >= 2 {
            if dash {
                p.extend(Shape::dashed_line(pts, stroke, 5.0, 4.0));
                pts.clear();
            } else {
                p.add(Shape::line(std::mem::take(pts), stroke));
            }
        } else {
            pts.clear();
        }
    };
    if ppb >= 1.0 {
        for i in a..b {
            if breaks.map(|bk| bk.get(i).copied().unwrap_or(false)).unwrap_or(false) {
                flush(&mut pts);
            }
            if y[i].is_finite() {
                pts.push(Pos2::new(xpx(i as f64), ypx(y[i])));
            } else {
                flush(&mut pts);
            }
        }
    } else {
        let k = (1.0 / ppb).ceil() as usize;
        let mut i = a - a % k;
        while i < b {
            let j = (i + k).min(b);
            let (mut lo, mut hi, mut first, mut last) = (f64::INFINITY, f64::NEG_INFINITY, f64::NAN, f64::NAN);
            for m in i..j {
                let v = y[m];
                if v.is_finite() {
                    if first.is_nan() { first = v; }
                    last = v;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if first.is_finite() {
                let x = xpx((i + j) as f64 / 2.0);
                let (s, e) = if last >= first { (lo, hi) } else { (hi, lo) };
                pts.push(Pos2::new(x, ypx(s)));
                pts.push(Pos2::new(x, ypx(e)));
            } else {
                flush(&mut pts);
            }
            i = j;
        }
    }
    flush(&mut pts);
}

fn paint_fill(p: &egui::Painter, y1: &[f64], y2: &[f64], i0: usize, i1: usize, xpx: &dyn Fn(f64) -> f32, ypx: &dyn Fn(f64) -> f32, color: Color32) {
    let b = (i1 + 1).min(y1.len()).min(y2.len());
    let mut mesh = egui::Mesh::default();
    for i in i0.saturating_sub(1)..b.saturating_sub(1) {
        let (a1, a2, b1, b2) = (y1[i], y2[i], y1[i + 1], y2[i + 1]);
        if !(a1.is_finite() && a2.is_finite() && b1.is_finite() && b2.is_finite()) {
            continue;
        }
        let (xa, xb) = (xpx(i as f64), xpx(i as f64 + 1.0));
        let base = mesh.vertices.len() as u32;
        for q in [Pos2::new(xa, ypx(a1)), Pos2::new(xa, ypx(a2)), Pos2::new(xb, ypx(b1)), Pos2::new(xb, ypx(b2))] {
            mesh.colored_vertex(q, color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 2, base + 3);
    }
    if !mesh.vertices.is_empty() {
        p.add(Shape::mesh(mesh));
    }
}

fn paint_bars(p: &egui::Painter, y: &[f64], ci: &[u8], colors: &[Color32], i0: usize, i1: usize, ppb: f64,
              xpx: &dyn Fn(f64) -> f32, ypx: &dyn Fn(f64) -> f32) {
    let k = if ppb >= 0.75 { 1 } else { (1.0 / ppb).round().max(1.0) as usize };
    let y0 = ypx(0.0);
    let bw = ((ppb * 0.7) as f32).max(1.0);
    let mut shapes = vec![];
    let i1 = i1.min(y.len());
    let mut i = i0 - i0 % k;
    while i < i1 {
        let j = (i + k).min(i1);
        let mut best: Option<usize> = None;
        for m in i..j {
            if y[m].is_finite() && best.map(|b| y[m].abs() > y[b].abs()).unwrap_or(true) {
                best = Some(m);
            }
        }
        if let Some(m) = best {
            let col = colors.get(ci.get(m).copied().unwrap_or(0) as usize).copied().unwrap_or(MUTED);
            let x = xpx((i + j - 1) as f64 / 2.0);
            let yy = ypx(y[m]);
            if ppb >= 3.0 {
                shapes.push(Shape::rect_filled(Rect::from_two_pos(Pos2::new(x - bw / 2.0, y0), Pos2::new(x + bw / 2.0, yy)), 0.0, col));
            } else {
                shapes.push(Shape::line_segment([Pos2::new(x, y0), Pos2::new(x, yy)], Stroke::new(1.0, col)));
            }
        }
        i = j;
    }
    p.extend(shapes);
}

fn paint_band(p: &egui::Painter, r: Rect, state: &[f64], top: &[f64], bot: &[f64], i0: usize, i1: usize, xpx: &dyn Fn(f64) -> f32) {
    let i1s = i1.min(state.len());
    let mut s = i0;
    while s < i1s {
        let v = state[s];
        let mut e = s + 1;
        while e < i1s && state[e] == v {
            e += 1;
        }
        let col = if v == 1.0 {
            Some(Color32::from_rgba_unmultiplied(76, 175, 80, 40))
        } else if v == -1.0 {
            Some(Color32::from_rgba_unmultiplied(244, 67, 54, 40))
        } else if v == 2.0 {
            Some(Color32::from_rgba_unmultiplied(120, 123, 134, 28))
        } else {
            None
        };
        if let Some(c) = col {
            p.rect_filled(Rect::from_min_max(Pos2::new(xpx(s as f64 - 0.5), r.top()), Pos2::new(xpx(e as f64 - 0.5), r.bottom())), 0.0, c);
        }
        s = e;
    }
    for (arr, y, col) in [(top, r.top() + 24.0, Color32::from_rgb(0x29, 0x62, 0xff)), (bot, r.bottom() - 7.0, Color32::from_rgb(0xab, 0x47, 0xbc))] {
        for i in i0..i1.min(arr.len()) {
            if arr[i].is_finite() && arr[i] > 0.0 {
                p.circle_filled(Pos2::new(xpx(i as f64), y), 2.2, col);
            }
        }
    }
}

/// 時間外の背景（連続した区間ごとに 1 つの四角形）
fn paint_shade(p: &egui::Painter, r: Rect, mask: &[bool], i0: usize, i1: usize, xpx: &dyn Fn(f64) -> f32) {
    let col = Color32::from_rgba_unmultiplied(120, 123, 134, 28);
    let i1s = i1.min(mask.len());
    let mut s = i0;
    while s < i1s {
        let v = mask[s];
        let mut e = s + 1;
        while e < i1s && mask[e] == v {
            e += 1;
        }
        if v {
            p.rect_filled(Rect::from_min_max(Pos2::new(xpx(s as f64 - 0.5), r.top()), Pos2::new(xpx(e as f64 - 0.5), r.bottom())), 0.0, col);
        }
        s = e;
    }
}

fn paint_marks(p: &egui::Painter, r: Rect, y: &[f64], mask: &[bool], color: Color32, shape: &str, pos: &str, text: &str, size: f32,
               i0: usize, i1: usize, xpx: &dyn Fn(f64) -> f32, ypx: &dyn Fn(f64) -> f32) {
    for i in i0..i1.min(mask.len()) {
        if !mask[i] {
            continue;
        }
        let x = xpx(i as f64);
        let yy = match pos {
            "bottom" => r.bottom() - 9.0,
            _ => {
                let v = y.get(i).copied().unwrap_or(f64::NAN);
                if !v.is_finite() {
                    continue;
                }
                match pos {
                    "above" => ypx(v) - 6.0 - size,
                    "below" => ypx(v) + 6.0 + size,
                    _ => ypx(v),
                }
            }
        };
        let c = Pos2::new(x, yy);
        match shape {
            "tri_up" => {
                p.add(Shape::convex_polygon(vec![c + Vec2::new(0.0, -size), c + Vec2::new(size, size), c + Vec2::new(-size, size)], color, Stroke::NONE));
            }
            "tri_down" => {
                p.add(Shape::convex_polygon(vec![c + Vec2::new(0.0, size), c + Vec2::new(-size, -size), c + Vec2::new(size, -size)], color, Stroke::NONE));
            }
            "text" => {
                p.text(c, Align2::CENTER_CENTER, text, FontId::proportional(10.0), color);
            }
            _ => {
                p.circle_filled(c, size, color);
            }
        }
    }
}

fn label_box(p: &egui::Painter, left_center: Pos2, txt: &str, bg: Color32) {
    let g = p.layout_no_wrap(txt.to_string(), FontId::proportional(11.0), Color32::WHITE);
    let r = Rect::from_min_size(Pos2::new(left_center.x, left_center.y - g.size().y / 2.0 - 2.0), g.size() + Vec2::new(8.0, 4.0));
    p.rect_filled(r, 2.0, bg);
    p.galley(r.min + Vec2::new(4.0, 2.0), g, Color32::WHITE);
}

pub fn fmt_val(v: f64, compact: bool, dec: usize) -> String {
    if compact {
        let a = v.abs();
        return if a >= 1e9 { format!("{:.2}B", v / 1e9) } else if a >= 1e6 { format!("{:.2}M", v / 1e6) }
               else if a >= 1e3 { format!("{:.1}K", v / 1e3) } else { format!("{:.0}", v) };
    }
    format!("{:.*}", dec, v)
}

fn nice_ticks(lo: f64, hi: f64, target: usize) -> Vec<f64> {
    let span = hi - lo;
    if !(span > 0.0) || !span.is_finite() {
        return vec![];
    }
    let raw = span / target.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag);
    let mut v = (lo / step).ceil() * step;
    let mut out = vec![];
    while v <= hi && out.len() < 50 {
        out.push(v);
        v += step;
    }
    out
}
