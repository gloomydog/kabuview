//! 価格データ・ペイン構成（Python サーバーの spec.py が作る JSON）
use crate::bridge::{dec_f64, dec_i64, dec_u8};
use eframe::egui::Color32;
use serde_json::Value;

pub const TIMEFRAMES: [&str; 10] = ["5m", "15m", "30m", "1h", "4h", "1D", "1W", "1M", "1Q", "1Y"];

pub fn is_intraday(tf: &str) -> bool {
    matches!(tf, "5m" | "15m" | "30m" | "1h" | "4h")
}

/// "#rrggbb" / "#rrggbbaa"
pub fn hex(s: &str) -> Color32 {
    let s = s.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(s.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    if s.len() >= 8 {
        Color32::from_rgba_unmultiplied(p(0), p(2), p(4), p(6))
    } else {
        Color32::from_rgb(p(0), p(2), p(4))
    }
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

#[derive(Clone)]
pub enum Item {
    Candles,
    Line { y: Vec<f64>, color: Color32, width: f32, name: String, ranged: bool, dash: bool, breaks: Option<Vec<bool>> },
    Bars { y: Vec<f64>, ci: Vec<u8>, colors: Vec<Color32>, name: String, ranged: bool },
    Level { y: f64, color: Color32, label: String },
    Band { state: Vec<f64>, top: Vec<f64>, bot: Vec<f64> },
    Shade { mask: Vec<bool> },
    Fill { y1: Vec<f64>, y2: Vec<f64>, color: Color32, names: Vec<String> },
    Scatter { y: Vec<f64>, mask: Vec<bool>, color: Color32 },
    Readout { y: Vec<f64>, color: Color32, name: String },
    /// 印（shape: dot / tri_up / tri_down / text、pos: at / above / below / bottom）
    Marks { y: Vec<f64>, mask: Vec<bool>, color: Color32, shape: String, pos: String, text: String, size: f32 },
    /// ラベルつきの線分（VCP の押しなど）。x はバー位置
    Segs { x1: Vec<f64>, y1: Vec<f64>, x2: Vec<f64>, y2: Vec<f64>, labels: Vec<String>, color: Color32 },
    /// 価格ペイン右上の情報欄
    Info { lines: Vec<(String, Color32)> },
}

#[derive(Clone)]
pub struct Pane {
    pub key: String,
    pub title: String,
    pub show_key: String,
    pub items: Vec<Item>,
    pub default_weight: f32,
    pub floor0: bool,
    pub compact: bool,
    pub decimals: usize,
    pub fixed: Option<(f64, f64)>,
}

impl Pane {
    pub fn from_json(v: &Value) -> Pane {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let col = |it: &Value, k: &str| hex(it.get(k).and_then(|x| x.as_str()).unwrap_or("#ffffff"));
        let mut items = vec![];
        for it in v.get("items").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
            let name = it.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let item = match it.get("t").and_then(|x| x.as_str()).unwrap_or("") {
                "candles" => Item::Candles,
                "line" => Item::Line {
                    y: dec_f64(&it["y"]), color: col(it, "color"), width: it["width"].as_f64().unwrap_or(1.3) as f32, name,
                    ranged: it["ranged"].as_bool().unwrap_or(true), dash: it["dash"].as_bool().unwrap_or(false),
                    breaks: it.get("breaks").map(|b| dec_u8(b).into_iter().map(|x| x != 0).collect()),
                },
                "bars" => Item::Bars {
                    y: dec_f64(&it["y"]), ci: dec_u8(&it["ci"]),
                    colors: it["colors"].as_array().map(|a| a.iter().map(|c| hex(c.as_str().unwrap_or("#888888"))).collect()).unwrap_or_default(),
                    name, ranged: it["ranged"].as_bool().unwrap_or(true),
                },
                "level" => Item::Level { y: it["y"].as_f64().unwrap_or(0.0), color: col(it, "color"),
                                         label: it.get("label").and_then(|x| x.as_str()).unwrap_or("").into() },
                "band" => Item::Band { state: dec_f64(&it["state"]), top: dec_f64(&it["top"]), bot: dec_f64(&it["bot"]) },
                "shade" => Item::Shade { mask: dec_u8(&it["mask"]).into_iter().map(|x| x != 0).collect() },
                "fill" => Item::Fill {
                    y1: dec_f64(&it["y1"]), y2: dec_f64(&it["y2"]), color: col(it, "color"),
                    names: it["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
                },
                "scatter" => Item::Scatter { y: dec_f64(&it["y"]), mask: dec_u8(&it["mask"]).into_iter().map(|x| x != 0).collect(),
                                             color: col(it, "color") },
                "readout" => Item::Readout { y: dec_f64(&it["y"]), color: col(it, "color"), name },
                "marks" => Item::Marks {
                    y: dec_f64(&it["y"]), mask: dec_u8(&it["mask"]).into_iter().map(|x| x != 0).collect(), color: col(it, "color"),
                    shape: it["shape"].as_str().unwrap_or("dot").into(), pos: it["pos"].as_str().unwrap_or("at").into(),
                    text: it["text"].as_str().unwrap_or("").into(), size: it["size"].as_f64().unwrap_or(3.0) as f32,
                },
                "segs" => {
                    let fv = |k: &str| it[k].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect()).unwrap_or_default();
                    Item::Segs { x1: fv("x1"), y1: fv("y1"), x2: fv("x2"), y2: fv("y2"), color: col(it, "color"),
                                 labels: it["labels"].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default() }
                }
                "info" => Item::Info {
                    lines: it["lines"].as_array().map(|a| a.iter().map(|l| (l[0].as_str().unwrap_or("").to_string(), hex(l[1].as_str().unwrap_or("#d1d4dc")))).collect()).unwrap_or_default(),
                },
                _ => continue,
            };
            items.push(item);
        }
        let fixed = v.get("fixed").and_then(|f| f.as_array()).and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
        Pane {
            key: s("key"), title: s("title"), show_key: s("show_key"), items,
            default_weight: v["weight"].as_f64().unwrap_or(1.5) as f32, floor0: v["floor0"].as_bool().unwrap_or(false),
            compact: v["compact"].as_bool().unwrap_or(false), decimals: v["decimals"].as_u64().unwrap_or(2) as usize, fixed,
        }
    }
}

#[derive(Default, Clone)]
pub struct Bars {
    pub symbol: String,
    pub tf: String,
    pub t: Vec<i64>,
    pub o: Vec<f64>,
    pub h: Vec<f64>,
    pub l: Vec<f64>,
    pub c: Vec<f64>,
    pub v: Vec<f64>,
    pub meta: Value,
    pub atr: f64,
    pub adr: f64,
    /// 代表的なバー間隔（秒）。x2t / t2x は描画中に何度も呼ばれるので読み込み時に1回だけ計算
    pub step_s: f64,
}

impl Bars {
    pub fn from_json(d: &Value) -> (Bars, Vec<Pane>) {
        let meta = d.get("meta").cloned().unwrap_or(Value::Null);
        let mut b = Bars {
            symbol: meta.get("symbol").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            tf: meta.get("tf").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            t: dec_i64(&d["t"]), o: dec_f64(&d["o"]), h: dec_f64(&d["h"]), l: dec_f64(&d["l"]), c: dec_f64(&d["c"]),
            v: dec_f64(&d["v"]), atr: f64::NAN, adr: meta.get("adr").and_then(|x| x.as_f64()).unwrap_or(f64::NAN), meta,
            step_s: 0.0,
        };
        b.atr = atr_last(&b, 14);
        b.step_s = b.compute_step();
        let panes = d.get("panes").and_then(|p| p.as_array()).map(|a| a.iter().map(Pane::from_json).collect()).unwrap_or_default();
        (b, panes)
    }
    pub fn len(&self) -> usize {
        self.c.len()
    }
    fn step(&self) -> f64 {
        if self.step_s > 0.0 { self.step_s } else { self.compute_step() }
    }
    /// 直近 60 本の間隔の中央値
    fn compute_step(&self) -> f64 {
        let n = self.t.len();
        if n < 2 {
            return 86400.0;
        }
        let k = n.min(60);
        let mut d: Vec<i64> = (n - k + 1..n).map(|i| self.t[i] - self.t[i - 1]).collect();
        d.sort_unstable();
        d[d.len() / 2].max(1) as f64
    }
    /// 小数のバー位置 -> 時刻（epoch 秒）。範囲外は平均間隔で外挿（Python 版と同じ）
    pub fn x2t(&self, x: f64) -> f64 {
        let n = self.t.len();
        if n == 0 {
            return 0.0;
        }
        let step = self.step();
        if x <= 0.0 {
            return self.t[0] as f64 + x * step;
        }
        if x >= (n - 1) as f64 {
            return self.t[n - 1] as f64 + (x - (n - 1) as f64) * step;
        }
        let i = x.floor() as usize;
        self.t[i] as f64 + (x - i as f64) * (self.t[i + 1] - self.t[i]) as f64
    }
    pub fn t2x(&self, tt: f64) -> f64 {
        let n = self.t.len();
        if n == 0 || !tt.is_finite() {
            return 0.0;
        }
        let step = self.step();
        if tt <= self.t[0] as f64 {
            return (tt - self.t[0] as f64) / step;
        }
        if tt >= self.t[n - 1] as f64 {
            return (n - 1) as f64 + (tt - self.t[n - 1] as f64) / step;
        }
        let i = self.t.partition_point(|&v| (v as f64) <= tt) - 1;
        i as f64 + (tt - self.t[i] as f64) / (self.t[i + 1] - self.t[i]) as f64
    }
    /// アンカー時刻を含むバー（日中足で日付だけの基点は、その日の最初のバー）
    pub fn anchor_index(&self, t: f64) -> Option<usize> {
        let n = self.t.len();
        if n == 0 || t > self.t[n - 1] as f64 + 1e-6 {
            return None;
        }
        let p = self.t.partition_point(|&v| (v as f64) <= t);
        if p == 0 {
            return None;
        }
        let mut i = p - 1;
        if is_intraday(&self.tf) && (self.t[i] / 86400) != (t as i64 / 86400) && (t as i64) > self.t[i] {
            i += 1;
        }
        (i < n).then_some(i)
    }
    /// バー i0 から end の手前までの Anchored VWAP（end 以降は NaN）。画面の右端まででよい描画用
    pub fn anchored_vwap_until(&self, i0: usize, end: usize) -> Vec<f64> {
        let n = self.len();
        let mut out = vec![f64::NAN; n];
        let (mut pv, mut vv) = (0.0, 0.0);
        for i in i0..end.min(n) {
            let tp = (self.h[i] + self.l[i] + self.c[i]) / 3.0;
            if tp.is_finite() && self.v[i].is_finite() {
                pv += tp * self.v[i];
                vv += self.v[i];
            }
            out[i] = if vv > 0.0 { pv / vv } else { f64::NAN };
        }
        out
    }
}

impl Bars {
    /// バー i 時点の Anchored VWAP の値だけ（凡例用。配列を作らない）
    pub fn anchored_vwap_at(&self, i0: usize, i: usize) -> f64 {
        if i < i0 || i >= self.len() {
            return f64::NAN;
        }
        let (mut pv, mut vv) = (0.0, 0.0);
        for k in i0..=i {
            let tp = (self.h[k] + self.l[k] + self.c[k]) / 3.0;
            if tp.is_finite() && self.v[k].is_finite() {
                pv += tp * self.v[k];
                vv += self.v[k];
            }
        }
        if vv > 0.0 { pv / vv } else { f64::NAN }
    }
}

fn atr_last(b: &Bars, n: usize) -> f64 {
    let len = b.len();
    if len <= n + 1 {
        return f64::NAN;
    }
    let mut a = f64::NAN;
    for i in 1..len {
        let tr = (b.h[i] - b.l[i]).max((b.h[i] - b.c[i - 1]).abs()).max((b.l[i] - b.c[i - 1]).abs());
        if !tr.is_finite() {
            continue;
        }
        a = if a.is_nan() { tr } else { (a * (n as f64 - 1.0) + tr) / n as f64 };
    }
    a
}
