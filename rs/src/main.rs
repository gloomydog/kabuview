//! KabuView (Rust 版)。画面・描画・操作は Rust（egui）、データ取得と Breadth 計算は Python サーバー。
mod bridge;
mod chart;
mod drawings;
mod ind;
mod model;
mod panels;

use bridge::{Bridge, Msg};
use chart::{Chart, MUTED};
use drawings::Drawing;
use eframe::egui::{self, Color32, Pos2, Rect, RichText};
use model::{hex, is_intraday, Bars, Pane};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn config_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config").join("kabuview")
}

/// 一時ファイルに書いて rename（途中で落ちても元のファイルは壊れない）。権限は 600
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Python 側と共通の `<file>.lock` を flock して「読む → 変更 → 書く」を排他にする
pub fn update_json_locked(path: &std::path::Path, f: impl FnOnce(&mut Value)) {
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(config_dir());
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600)
        .open(path.with_file_name(format!("{name}.lock")));
    if let Ok(l) = &lock {
        let _ = l.lock();
    }
    let mut all = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.is_object()).unwrap_or(json!({}));
    f(&mut all);
    let _ = write_atomic(path, serde_json::to_string_pretty(&all).unwrap_or_default().as_bytes());
    if let Ok(l) = &lock {
        let _ = l.unlock();
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct IndCfg {
    pub ema_on: bool,
    pub ema: String,
    pub sma_on: bool,
    pub sma: String,
    pub bb: bool,
    pub bb_params: String,
    pub kc: bool,
    pub kc_params: String,
    pub rsi_len: u32,
    pub rsi_ob: f64,
    pub rsi_os: f64,
    pub vpm_n: u32,
    pub vpm_std: u32,
    pub vpm_lambda: f64,
    pub vpm_formula: String,
    pub vwap: bool,
    pub vwap_anchor: String,
    pub rs_mode: String,
    pub bench: String,
    pub atr_len: u32,
    pub atr_mode: String,
    pub dev_type: String,
    pub dev_len: u32,
    pub dev_std: u32,
    pub nhnl_split: bool,
    pub nhnl_bg: bool,
    pub show: HashMap<String, bool>,
    pub hidden: Vec<String>,
    pub heights: HashMap<String, f32>,
}

impl IndCfg {
    /// 市場全体の Breadth（RS Rating・NFCI を含む）を使うペインを表示しているか。
    /// 既定値はサーバー（server.py の show / BREADTH_PANES）と同じ
    pub fn uses_breadth(&self) -> bool {
        let on = |k: &str, d: bool| self.show.get(k).copied().unwrap_or(d);
        ["ad", "nhnl", "mco", "mcs", "cumnhnl", "b4", "b4r", "pctma", "udv", "zbt", "lh", "fd", "cap"].iter()
            .any(|k| on(k, matches!(*k, "ad" | "nhnl")))
            || on("nfci", true)
            || (on("rs", true) && self.rs_mode == "RS Rating")
    }
}

impl Default for IndCfg {
    fn default() -> Self {
        let show = [("volume", true), ("rs", true), ("ad", true), ("nhnl", true), ("nfci", true)]
            .iter().map(|(k, v)| (k.to_string(), *v)).collect();
        IndCfg { ema_on: true, ema: "21".into(), sma_on: true, sma: "50,200".into(), bb: false, bb_params: "20,2".into(),
                 kc: false, kc_params: "20,2,10".into(), rsi_len: 14, rsi_ob: 70.0, rsi_os: 30.0,
                 vpm_n: 20, vpm_std: 20, vpm_lambda: 0.82, vpm_formula: "Optimized".into(),
                 vwap: false, vwap_anchor: "Session".into(), rs_mode: "RS Rating".into(), bench: "SPY".into(), atr_len: 14,
                 atr_mode: "ATR% multiple".into(), dev_type: "SMA".into(), dev_len: 25, dev_std: 2, nhnl_split: false, nhnl_bg: true,
                 show, hidden: vec![], heights: HashMap::new() }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct PanelCfg {
    pub symbol: String,
    pub tf: String,
    pub ind: IndCfg,
}

impl Default for PanelCfg {
    fn default() -> Self {
        PanelCfg { symbol: "AAPL".into(), tf: "1D".into(), ind: IndCfg::default() }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Crit {
    pub tt: bool,
    pub rs_min: u32,
    pub min_price: f64,
    pub min_dvol_m: f64,
    pub max_off_high: f64,
    pub min_adr: f64,
}

impl Default for Crit {
    fn default() -> Self {
        Crit { tt: true, rs_min: 70, min_price: 10.0, min_dvol_m: 20.0, max_off_high: 25.0, min_adr: 0.0 }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub panels: Vec<PanelCfg>,
    pub layout: String,
    pub active: usize,
    pub ext: bool,
    pub sync: bool,
    pub watermark: bool,
    pub bg: String,
    pub grid: String,
    pub watchlist_visible: bool,
    /// ウォッチリストを一覧表（RV・RS Days・時価総額など）で表示するか、その並べ替え（列, 降順。空 = リスト順）
    pub watch_table: bool,
    pub watch_sort: (String, bool),
    pub right: String,
    pub crit: Crit,
    pub export_folder: String,
    pub account: f64,
    pub risk_pct: f64,
    pub draw_tf_only: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { panels: vec![PanelCfg::default()], layout: "1".into(), active: 0, ext: false, sync: true, watermark: true,
                   bg: "#131722".into(), grid: "#1c2030".into(), watchlist_visible: true, watch_table: false,
                   watch_sort: (String::new(), true), right: String::new(),
                   crit: Crit::default(), export_folder: String::new(), account: 100000.0, risk_pct: 1.0, draw_tf_only: false }
    }
}

pub const LAYOUTS: [(&str, &str, usize); 5] = [("1", "1 chart", 1), ("2H", "2 side by side", 2), ("2V", "2 stacked", 2),
                                                ("3", "3 (1 + 2)", 3), ("4", "4 (2×2)", 4)];
const DEFAULT_TFS: [&str; 4] = ["1D", "1W", "1h", "1M"];

pub struct Panel {
    pub cfg: PanelCfg,
    pub chart: Chart,
    pub req: u64,
    pub loading: bool,
    /// サーバーが作ったペイン（Breadth・RS・決算など）。自前の指標と合わせて chart.panes にする
    pub server_panes: Vec<Pane>,
}

pub enum Req {
    Chart { panel: usize, keep: Option<(f64, f64)> },
    Quotes,
    WatchTable,
    Market,
    Screen,
    Groups,
    Themes,
    ThemeMembers(String),
    Config,
    Naaim,
    Members(String),
    IndexFor,
    Symbols,
    Export,
    Info,
    Other,
}

pub struct App {
    pub s: Settings,
    pub bridge: Bridge,
    pub panels: Vec<Panel>,
    pub pending: HashMap<u64, Req>,
    pub status: String,
    pub status_sticky: bool,
    pub core: String,
    pub sym_edit: String,
    pub focus_sym: bool,
    /// 銘柄入力欄の候補（人気順の [ティッカー, 銘柄名]）・候補の表示中か・矢印キーで選んだ位置
    pub symbols: Arc<Vec<(String, String)>>,
    pub sym_popup: bool,
    pub sym_pick: Option<usize>,
    // ウォッチリスト
    pub wl: Value,
    pub quotes: HashMap<String, (f64, Option<f64>)>,
    pub last_quotes: Instant,
    /// 一覧表の行（銘柄 → 列の値）
    pub watch_rows: HashMap<String, Value>,
    pub add_edit: String,
    pub rename_edit: Option<String>,
    // 描画（銘柄ごと、Python 版と共有）
    pub drawings_all: serde_json::Map<String, Value>,
    pub undo: HashMap<String, Vec<Vec<Value>>>,
    pub redo: HashMap<String, Vec<Vec<Value>>>,
    pub text_dialog: Option<(usize, Option<usize>, (f64, f64), String)>,
    pub edit_dialog: Option<(usize, usize, Vec<(String, f64)>, String)>,
    // ドック・ウィンドウ
    // 右パネルのデータは毎フレーム読むので Arc で持つ（clone しても中身はコピーしない）
    pub market: Arc<Value>,
    pub last_market: Instant,
    pub screen_rows: Arc<Vec<Value>>,
    pub screen_info: String,
    pub screen_sort: (String, bool),
    pub screen_sel: HashSet<String>,
    pub nav: Vec<String>,
    pub group_view: String,
    pub group_period: usize,
    pub groups: Arc<Value>,
    pub themes: Arc<Value>,
    /// テーマ → 構成銘柄（母集団外の銘柄の価格を埋めたもの）。None = 取得中
    pub theme_members: std::collections::HashMap<String, Option<Value>>,
    pub group_level: String,
    pub group_sel: Option<String>,
    pub group_sort: (String, bool),
    pub settings_open: bool,
    pub settings_tab: String,
    pub bcfg: Value,
    pub naaim: Value,
    pub naaim_search: String,
    pub naaim_all: bool,
    pub naaim_date: String,
    pub naaim_val: f64,
    pub naaim_sel: HashSet<String>,
    pub naaim_import: String,
    pub naaim_export: String,
    pub export: panels::ExportState,
    pub last_view: Option<(f64, f64, usize)>,
    /// 価格の裏での最新化が届いたら、少し待ってまとめて読み直す（通知が続けて来るので）
    pub reload_at: Option<Instant>,
    pub screenshot: Option<(String, Instant)>,
    pub shot_status: Arc<Mutex<Option<String>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext, demo: bool, screenshot: Option<String>) -> App {
        let mut vis = egui::Visuals::dark();
        vis.panel_fill = hex("#131722");
        vis.window_fill = hex("#1e222d");
        vis.extreme_bg_color = hex("#1e222d");
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.set_visuals_of(egui::Theme::Dark, vis);
        let mut s: Settings = load_settings();
        if s.panels.is_empty() {
            s.panels.push(PanelCfg::default());
        }
        let bridge = Bridge::start(demo, cc.egui_ctx.clone());
        let wl: Value = std::fs::read_to_string(config_dir().join("watchlists.json")).ok()
            .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let drawings_all = std::fs::read_to_string(config_dir().join("drawings.json")).ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let export_folder = if s.export_folder.is_empty() {
            format!("{}/kabuview_export", std::env::var("HOME").unwrap_or_default())
        } else {
            s.export_folder.clone()
        };
        let mut app = App {
            sym_edit: String::new(), s, bridge, panels: vec![], pending: HashMap::new(), status: "Starting data server…".into(),
            status_sticky: false, core: String::new(), focus_sym: false,
            symbols: Arc::new(vec![]), sym_popup: false, sym_pick: None, wl, quotes: HashMap::new(), watch_rows: HashMap::new(),
            last_quotes: Instant::now() - Duration::from_secs(3600), add_edit: String::new(), rename_edit: None, drawings_all,
            undo: HashMap::new(), redo: HashMap::new(), text_dialog: None, edit_dialog: None, market: Arc::new(Value::Null),
            last_market: Instant::now() - Duration::from_secs(3600), screen_rows: Arc::new(vec![]), screen_info: String::new(),
            screen_sort: ("rs".into(), true), screen_sel: HashSet::new(), nav: vec![], group_view: "perf".into(), group_period: 0, groups: Arc::new(Value::Null), themes: Arc::new(Value::Null), theme_members: Default::default(), group_level: "industry".into(), group_sel: None, group_sort: ("rank".into(), false), settings_open: false, settings_tab: "Overlays".into(),
            bcfg: Value::Null, naaim: Value::Null, naaim_search: String::new(), naaim_all: false, naaim_date: String::new(),
            naaim_val: 0.0, naaim_sel: HashSet::new(), naaim_import: String::new(),
            naaim_export: format!("{}/naaim_with_indices.csv", std::env::var("HOME").unwrap_or_default()),
            export: panels::ExportState::new(export_folder), last_view: None, reload_at: None,
            screenshot: screenshot.map(|p| (p, Instant::now())), shot_status: Arc::new(Mutex::new(None)),
        };
        app.ensure_panels();
        app.sym_edit = app.active_cfg().symbol.clone();
        for (cmd, r) in [("ping", Req::Info), ("breadth", Req::Other), ("get_config", Req::Config), ("naaim_list", Req::Naaim),
                          ("symbols", Req::Symbols)] {
            let id = app.bridge.send(json!({"cmd": cmd}));
            app.pending.insert(id, r);
        }
        for i in 0..app.panels.len() {
            app.load(i, false);
        }
        app
    }

    pub fn n_layout(&self) -> usize {
        LAYOUTS.iter().find(|l| l.0 == self.s.layout).map(|l| l.2).unwrap_or(1)
    }

    fn ensure_panels(&mut self) {
        let n = self.n_layout();
        while self.s.panels.len() < n {
            let base = self.s.panels[0].clone();
            let tf = DEFAULT_TFS[self.s.panels.len() % 4].to_string();
            self.s.panels.push(PanelCfg { tf, ..base });
        }
        while self.panels.len() < self.s.panels.len() {
            let cfg = self.s.panels[self.panels.len()].clone();
            let mut chart = Chart::new();
            chart.weights = cfg.ind.heights.clone();
            chart.hidden = cfg.ind.hidden.iter().cloned().collect();
            self.panels.push(Panel { cfg, chart, req: 0, loading: false, server_panes: vec![] });
        }
        if self.s.active >= n {
            self.s.active = 0;
        }
        self.apply_look();
    }

    pub fn apply_look(&mut self) {
        for p in &mut self.panels {
            p.chart.watermark = self.s.watermark;
            p.chart.bg = hex(&self.s.bg);
            p.chart.grid = hex(&self.s.grid);
            p.chart.risk = (self.s.account, self.s.risk_pct);
            p.chart.new_tf_only = self.s.draw_tf_only;
        }
    }

    pub fn active_cfg(&self) -> &PanelCfg {
        &self.panels[self.s.active].cfg
    }

    pub fn load(&mut self, i: usize, keep: bool) {
        self.save_panel_cfg(i);
        let p = &mut self.panels[i];
        let keep = if keep && p.chart.n() > 0 && p.chart.bars.symbol == p.cfg.symbol { Some(p.chart.time_range()) } else { None };
        let ext = self.s.ext && is_intraday(&p.cfg.tf);
        let mut cfg = serde_json::to_value(&p.cfg.ind).unwrap_or(Value::Null);
        cfg["local_ind"] = json!(true);           // OHLCV だけで計算できる指標は画面側（ind.rs）で作る
        let id = self.bridge.send(json!({"cmd": "chart", "slot": i, "symbol": p.cfg.symbol, "tf": p.cfg.tf, "ext": ext, "cfg": cfg}));
        p.req = id;
        p.loading = true;
        self.pending.insert(id, Req::Chart { panel: i, keep });
        let msg = format!("Loading {} {}…", p.cfg.symbol, p.cfg.tf);
        self.set_status(msg, false);
    }

    /// 自前の指標だけ作り直す（表示位置・縦軸はそのまま）
    pub fn rebuild_local(&mut self, i: usize) {
        self.save_panel_cfg(i);
        let p = &mut self.panels[i];
        if p.chart.n() == 0 {
            return;
        }
        p.chart.panes = ind::merge(&p.chart.bars, &p.cfg.ind, &p.server_panes);
    }

    pub fn load_all(&mut self, keep: bool) {
        for i in 0..self.panels.len().min(self.n_layout()) {
            self.load(i, keep);
        }
    }

    pub fn set_status(&mut self, s: String, sticky: bool) {
        self.status = s;
        self.status_sticky = sticky;
    }

    pub fn set_symbol(&mut self, sym: &str) {
        let sym = sym.trim().to_uppercase();
        if sym.is_empty() {
            return;
        }
        let a = self.s.active;
        self.panels[a].cfg.symbol = sym.clone();
        self.sym_edit = sym;
        self.load(a, false);
    }

    /// リストから銘柄を開く（↑↓ / Space で同じリストを順に送れるようにする）
    pub fn open_from(&mut self, sym: &str, list: Vec<String>) {
        self.nav = list;
        self.set_symbol(sym);
    }

    /// ↓ / Space = 次、↑ / Shift+Space = 前（最後に開いたリスト。無ければウォッチリスト）
    fn nav_step(&mut self, d: i32) {
        if self.nav.is_empty() {
            self.nav = panels::current_list(&self.wl);
        }
        if self.nav.is_empty() {
            return;
        }
        let cur = self.active_cfg().symbol.clone();
        let n = self.nav.len() as i32;
        let i = self.nav.iter().position(|s| *s == cur).map(|i| i as i32).unwrap_or(if d > 0 { -1 } else { 0 });
        let j = (i + d).rem_euclid(n) as usize;
        let s = self.nav[j].clone();
        self.set_symbol(&s);
        self.set_status(format!("{s}  ({}/{})", j + 1, n), false);
    }

    pub fn set_tf(&mut self, tf: &str) {
        let a = self.s.active;
        if self.panels[a].cfg.tf != tf {
            self.panels[a].cfg.tf = tf.into();
            self.load(a, false);
        }
    }

    fn save_panel_cfg(&mut self, i: usize) {
        let p = &mut self.panels[i];
        p.cfg.ind.heights = p.chart.weights.clone();
        let mut h: Vec<String> = p.chart.hidden.iter().cloned().collect();
        h.sort();
        p.cfg.ind.hidden = h;
        if i < self.s.panels.len() {
            self.s.panels[i] = p.cfg.clone();
        }
    }

    pub fn save_settings(&mut self) {
        for i in 0..self.panels.len() {
            self.save_panel_cfg(i);
        }
        // Python 側と共通の settings.json の "rs" キーに保存（他のキーは読み直してそのまま残す）
        let rs = serde_json::to_value(&self.s).unwrap_or(Value::Null);
        update_json_locked(&config_dir().join("settings.json"), |all| all["rs"] = rs);
    }

    // ------------------------------------------------------------ 描画の保存・Undo
    fn drawings_for(&self, sym: &str) -> Vec<Drawing> {
        self.drawings_all.get(sym).and_then(|v| v.as_array()).map(|a| a.iter().map(Drawing::from_json).collect()).unwrap_or_default()
    }

    fn json_for(&self, sym: &str) -> Vec<Value> {
        self.drawings_all.get(sym).and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }

    /// パネル i の描画が変わった: 保存・Undo 記録・同じ銘柄の他チャートに反映
    fn commit_drawings(&mut self, i: usize) {
        let sym = self.panels[i].chart.bars.symbol.clone();
        if sym.is_empty() {
            return;
        }
        let new: Vec<Value> = self.panels[i].chart.drawings.iter().map(|d| d.to_json()).collect();
        let old = self.json_for(&sym);
        if new == old {
            return;
        }
        let u = self.undo.entry(sym.clone()).or_default();
        u.push(old);
        if u.len() > 100 {
            u.remove(0);
        }
        self.redo.remove(&sym);
        self.store_drawings(&sym, new);
    }

    fn store_drawings(&mut self, sym: &str, arr: Vec<Value>) {
        let path = config_dir().join("drawings.json");
        let mut all = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned()).unwrap_or_default();
        if arr.is_empty() {
            all.remove(sym);
        } else {
            all.insert(sym.to_string(), Value::Array(arr));
        }
        let _ = write_atomic(&path, serde_json::to_string_pretty(&Value::Object(all.clone())).unwrap_or_default().as_bytes());
        self.drawings_all = all;
        let ds = self.drawings_for(sym);
        for p in &mut self.panels {
            if p.chart.bars.symbol == sym {
                p.chart.drawings = ds.clone();
                p.chart.selected = None;
            }
        }
    }

    fn undo_redo(&mut self, redo: bool) {
        let sym = self.panels[self.s.active].chart.bars.symbol.clone();
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(prev) = from.get_mut(&sym).and_then(|v| v.pop()) else { return };
        let cur = self.drawings_all.get(&sym).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        to.entry(sym.clone()).or_default().push(cur);
        self.store_drawings(&sym, prev);
    }

    // ------------------------------------------------------------ サーバー応答
    fn poll(&mut self) {
        while let Ok(m) = self.bridge.rx.try_recv() {
            match m {
                Msg::Reply { id, ok, data, error } => {
                    let Some(r) = self.pending.remove(&id) else { continue };
                    if !ok {
                        match r {
                            Req::Chart { panel, .. } => {
                                if self.panels.get(panel).map(|p| p.req == id).unwrap_or(false) {
                                    self.panels[panel].loading = false;
                                    let c = &self.panels[panel].cfg;
                                    self.status = format!("{} {}: download failed ({})", c.symbol, c.tf, error);
                                }
                            }
                            Req::Themes => {
                                self.themes = Arc::new(json!({"info": format!("Themes failed: {error}"), "theme": []}));
                                self.set_status(format!("Error: {error}"), true);
                            }
                            Req::ThemeMembers(k) => {
                                self.theme_members.remove(&k);
                                self.set_status(format!("Error: {error}"), true);
                            }
                            _ => self.set_status(format!("Error: {error}"), true),
                        }
                        continue;
                    }
                    self.on_reply(r, id, data);
                }
                Msg::Event(v) => match v.get("event").and_then(|e| e.as_str()) {
                    Some("status") => self.set_status(v["msg"].as_str().unwrap_or("").to_string(), false),
                    Some("fund_ready") => {
                        let sym = v["symbol"].as_str().unwrap_or("").to_string();
                        for i in 0..self.n_layout() {
                            if self.panels[i].cfg.symbol == sym {
                                self.load(i, true);
                            }
                        }
                    }
                    Some("watch_info") => self.last_quotes = Instant::now() - Duration::from_secs(3600),
                    Some("prices_updated") => {
                        self.reload_at = Some(Instant::now() + Duration::from_millis(300));
                    }
                    Some("breadth_ready") => {
                        // Breadth を使うペインがあるチャートだけ読み直す
                        for i in 0..self.panels.len().min(self.n_layout()) {
                            if self.panels[i].cfg.ind.uses_breadth() {
                                self.load(i, true);
                            }
                        }
                        self.last_market = Instant::now() - Duration::from_secs(3600);
                        self.groups = Arc::new(Value::Null);
                        self.themes = Arc::new(Value::Null);
                        self.theme_members.clear();
                    }
                    _ => {}
                },
                Msg::Exited(e) => self.set_status(format!("⚠ {e} (python: {})", self.bridge.python.display()), true),
            }
        }
        if self.reload_at.is_some_and(|t| Instant::now() >= t) {
            self.reload_at = None;
            self.load_all(true);
        }
        if self.last_quotes.elapsed() > Duration::from_secs(60) {
            self.last_quotes = Instant::now();
            let syms = panels::current_list(&self.wl);
            if !syms.is_empty() {
                // 一覧表の応答には最新値・前日比も入っているので、どちらか片方だけ送る
                let (cmd, r) = if self.s.watchlist_visible && self.s.watch_table { ("watch_table", Req::WatchTable) } else { ("quotes", Req::Quotes) };
                self.send(json!({"cmd": cmd, "symbols": syms}), r);
            }
        }
        let wait = if self.market.get("pct_t").is_none() { 15 } else { 120 };
        if self.s.right == "market" && self.last_market.elapsed() > Duration::from_secs(wait) {
            self.last_market = Instant::now();
            let id = self.bridge.send(json!({"cmd": "market"}));
            self.pending.insert(id, Req::Market);
        }
    }

    fn on_reply(&mut self, r: Req, id: u64, mut data: Value) {
        match r {
            Req::Chart { panel, keep } => {
                if self.panels.get(panel).map(|p| p.req != id).unwrap_or(true) {
                    return;
                }
                let (mut b, server) = Bars::from_json(&data);
                b.adr = ind::adr_last(&b);
                let n = b.len();
                let p = &mut self.panels[panel];
                let panes = if n > 0 { ind::merge(&b, &p.cfg.ind, &server) } else { vec![] };
                p.server_panes = server;
                p.loading = false;
                if n == 0 {
                    self.status = format!("{}: no data", p.cfg.symbol);
                    return;
                }
                let stale = b.meta.get("stale").and_then(|x| x.as_str()).map(String::from);
                let f = |t: i64, fmt: &str| chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().format(fmt).to_string();
                let msg = format!("{} {}: {} bars ({} – {})", b.symbol, b.tf, n, f(b.t[0], "%Y-%m-%d"), f(b.t[n - 1], "%Y-%m-%d %H:%M"));
                let sym = b.symbol.clone();
                let keep = keep.or_else(|| (p.chart.n() > 0 && p.chart.bars.symbol == b.symbol && p.chart.bars.tf == b.tf).then(|| p.chart.time_range()));
                p.chart.set_data(Arc::new(b), panes, keep);
                let ds = self.drawings_for(&sym);
                let p = &mut self.panels[panel];
                p.chart.drawings = ds;
                // 新しく読み込んだチャートを他のチャートの位置に合わせる
                if self.s.sync && keep.is_none() {
                    if let Some(j) = (0..self.n_layout()).find(|&j| j != panel && self.panels[j].chart.n() > 0) {
                        let (ta, tb) = self.panels[j].chart.time_range();
                        let same = self.panels[j].cfg.tf == self.panels[panel].cfg.tf;
                        let c = &mut self.panels[panel].chart;
                        if same { c.set_time_range(ta, tb) } else { c.set_right_time(tb) }
                    }
                }
                match stale {
                    Some(s) => self.set_status(format!("⚠ {msg} — not up to date: {s}. Press F5 to retry."), true),
                    None => self.set_status(msg, false),
                }
            }
            Req::Quotes => {
                if let Some(o) = data.as_object() {
                    for (k, v) in o {
                        self.quotes.insert(k.clone(), (v[0].as_f64().unwrap_or(f64::NAN), v[1].as_f64()));
                    }
                }
            }
            Req::WatchTable => {
                if let Value::Object(o) = data {
                    for (k, v) in o {
                        if let Some(last) = v["last"].as_f64() {
                            self.quotes.insert(k.clone(), (last, v["chg"].as_f64()));
                        } else if self.watch_rows.contains_key(&k) {
                            continue;          // 今回だけ取れなかった銘柄は前の値を残す
                        }
                        self.watch_rows.insert(k, v);
                    }
                }
            }
            Req::Market => self.market = Arc::new(data),
            Req::Screen => {
                self.screen_rows = Arc::new(match data.get_mut("rows").map(Value::take) {
                    Some(Value::Array(a)) => a,
                    _ => vec![],
                });
                self.screen_info = data["info"].as_str().unwrap_or("").into();
                self.screen_sel.clear();
            }
            Req::Config => self.bcfg = data,
            Req::Symbols => {
                self.symbols = Arc::new(data["rows"].as_array().map(|a| a.iter().filter_map(|r| {
                    Some((r[0].as_str()?.to_string(), r[1].as_str().unwrap_or("").to_string()))
                }).collect()).unwrap_or_default());
            }
            Req::Groups => self.groups = Arc::new(data),
            Req::Themes => self.themes = Arc::new(data),
            Req::ThemeMembers(k) => {
                self.theme_members.insert(k, Some(data["rows"].clone()));
            }
            Req::Naaim => {
                if self.naaim_date.is_empty() || data.get("imported").is_some() || self.naaim.is_null() {
                    self.naaim_date = data["next"].as_str().unwrap_or("").into();
                }
                if let Some(n) = data.get("imported") {
                    self.set_status(format!("Imported {n} NAAIM rows"), false);
                    self.naaim_import.clear();
                }
                self.naaim = data;
                self.load_all(true);
            }
            Req::Members(name) => {
                if self.export.index == name {
                    self.export.members = data["rows"].as_array().cloned().unwrap_or_default().iter()
                        .map(|r| [0, 1, 2].map(|k| r[k].as_str().unwrap_or("").to_string())).collect();
                    self.export.members_how = data["how"].as_str().unwrap_or("").into();
                }
            }
            Req::IndexFor => {
                if let Some(ix) = data["index"].as_str() {
                    if self.export.index != ix {
                        self.export.index = ix.into();
                        self.request_members(false);
                    }
                }
            }
            Req::Export => {
                self.export.busy = false;
                let files = data["files"].as_array().map(|a| a.len()).unwrap_or(0);
                let failed: Vec<String> = data["failed"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                self.export.result = format!("Exported {files} file(s) to {}{}", self.export.folder,
                                             if failed.is_empty() { String::new() } else { format!("\nFailed:\n{}", failed.join("\n")) });
            }
            Req::Info => {
                if let Some(c) = data.get("core").and_then(|c| c.as_str()) {
                    self.core = format!("core: {c}{}", if data["demo"].as_bool() == Some(true) { " · demo" } else { "" });
                }
                if let Some(p) = data.get("path").and_then(|c| c.as_str()) {
                    self.set_status(format!("Exported {} weeks -> {p}", data["rows"]), false);
                }
            }
            Req::Other => {}
        }
    }

    pub fn request_members(&mut self, force: bool) {
        if self.export.index.is_empty() || self.export.index == "—" {
            self.export.members.clear();
            return;
        }
        self.export.members.clear();
        self.export.members_how = "loading…".into();
        let id = self.bridge.send(json!({"cmd": "constituents", "name": self.export.index, "force": force}));
        self.pending.insert(id, Req::Members(self.export.index.clone()));
    }

    pub fn refresh(&mut self) {
        let id = self.bridge.send(json!({"cmd": "refresh"}));
        self.pending.insert(id, Req::Other);
        self.load_all(true);
        self.last_quotes = Instant::now() - Duration::from_secs(3600);
        self.last_market = Instant::now() - Duration::from_secs(3600);
        let id = self.bridge.send(json!({"cmd": "breadth"}));
        self.pending.insert(id, Req::Other);
    }

    pub fn send(&mut self, v: Value, r: Req) {
        let id = self.bridge.send(v);
        self.pending.insert(id, r);
    }

    pub fn take_screenshot(&mut self, ctx: &egui::Context) {
        let dir = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Pictures").join("KabuView");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("kabuview_{}.png", chrono::Local::now().format("%Y%m%d_%H%M%S")));
        let st = self.shot_status.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let r = save_png(&path, &img);
            *st.lock().unwrap() = Some(match r {
                Ok(_) => format!("Screenshot saved: {}", path.display()),
                Err(e) => format!("Screenshot failed: {e}"),
            });
        })));
    }

    // ------------------------------------------------------------ チャート領域
    fn charts(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let n = self.n_layout();
        let g = 3.0;
        let (l, t, r, b) = (full.left(), full.top(), full.right(), full.bottom());
        let (mx, my) = ((l + r) / 2.0, (t + b) / 2.0);
        let rect = |a: f32, bb: f32, c: f32, d: f32| Rect::from_min_max(Pos2::new(a, bb), Pos2::new(c, d));
        let rects: Vec<Rect> = match self.s.layout.as_str() {
            "2H" => vec![rect(l, t, mx - g, b), rect(mx + g, t, r, b)],
            "2V" => vec![rect(l, t, r, my - g), rect(l, my + g, r, b)],
            "3" => vec![rect(l, t, mx - g, b), rect(mx + g, t, r, my - g), rect(mx + g, my + g, r, b)],
            "4" => vec![rect(l, t, mx - g, my - g), rect(mx + g, t, r, my - g), rect(l, my + g, mx - g, b), rect(mx + g, my + g, r, b)],
            _ => vec![full],
        };
        // クロスヘア連動
        let hover_t = (0..n).find_map(|i| self.panels[i].chart.hover_t);
        for i in 0..n {
            let c = &mut self.panels[i].chart;
            c.ext_cross = if self.s.sync && c.hover_t.is_none() { hover_t } else { None };
            c.active = n > 1 && i == self.s.active;
            ui.push_id(("chart", i), |ui| c.ui(ui, rects[i]));
        }
        ui.allocate_rect(full, egui::Sense::hover());
        let mut close = None;
        for i in 0..n {
            let req = std::mem::take(&mut self.panels[i].chart.req);
            if req.activated && i != self.s.active {
                self.s.active = i;
                self.sym_edit = self.panels[i].cfg.symbol.clone();
            }
            if let Some(k) = req.close_pane {
                close = Some((i, k));
            }
            if let Some(pos) = req.text_new {
                self.text_dialog = Some((i, None, pos, String::new()));
            }
            if let Some(d) = req.text_edit {
                let t = self.panels[i].chart.drawings.get(d).map(|x| x.text.clone()).unwrap_or_default();
                self.text_dialog = Some((i, Some(d), (0.0, 0.0), t));
            }
            if let Some(d) = req.edit {
                if let Some(dr) = self.panels[i].chart.drawings.get(d) {
                    let intr = is_intraday(&self.panels[i].cfg.tf);
                    let fields = dr.p.iter().map(|q| (if q[0].is_finite() { fmt_t(q[0], intr) } else { String::new() }, q[1])).collect();
                    self.edit_dialog = Some((i, d, fields, dr.text.clone()));
                }
            }
            if self.panels[i].chart.drawings_changed {
                self.panels[i].chart.drawings_changed = false;
                self.commit_drawings(i);
            }
            if self.panels[i].chart.heights_changed || self.panels[i].chart.hidden_changed {
                self.panels[i].chart.heights_changed = false;
                self.panels[i].chart.hidden_changed = false;
                self.save_settings();
            }
        }
        if let Some((i, k)) = close {
            let local = ind::LOCAL_SHOW.contains(&k.as_str());
            self.panels[i].cfg.ind.show.insert(k, false);
            if local { self.rebuild_local(i) } else { self.load(i, true) }
            self.save_settings();
        }
        // 表示位置の連動（同じ時間足 = 期間を一致、違う時間足 = 右端の時刻）
        let a = self.s.active.min(n - 1);
        if self.s.sync && n > 1 && self.panels[a].chart.n() > 0 {
            let (x0, x1) = (self.panels[a].chart.x0, self.panels[a].chart.x1);
            if self.last_view.map(|(p0, p1, pa)| pa != a || (p0 - x0).abs() > 1e-9 || (p1 - x1).abs() > 1e-9).unwrap_or(true) {
                if self.last_view.map(|v| v.2 == a).unwrap_or(false) {
                    let (ta, tb) = self.panels[a].chart.time_range();
                    let tf = self.panels[a].cfg.tf.clone();
                    for j in 0..n {
                        if j != a {
                            let same = self.panels[j].cfg.tf == tf;
                            let c = &mut self.panels[j].chart;
                            if same { c.set_time_range(ta, tb) } else { c.set_right_time(tb) }
                        }
                    }
                }
                self.last_view = Some((x0, x1, a));
            }
        }
    }
}

/// settings.json の "rs" キー。無ければ旧 rs_settings.json から移行
fn load_settings() -> Settings {
    let main = std::fs::read_to_string(config_dir().join("settings.json")).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if let Some(rs) = main.as_ref().and_then(|v| v.get("rs")) {
        if let Ok(s) = serde_json::from_value::<Settings>(rs.clone()) {
            return s;
        }
    }
    let old = config_dir().join("rs_settings.json");
    let s = std::fs::read_to_string(&old).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if old.exists() {
        let _ = std::fs::rename(&old, config_dir().join("rs_settings.json.migrated"));
    }
    s
}

pub fn fmt_t(t: f64, intraday: bool) -> String {
    chrono::DateTime::from_timestamp(t as i64, 0).unwrap_or_default().format(if intraday { "%Y-%m-%d %H:%M" } else { "%Y-%m-%d" }).to_string()
}

pub fn parse_t(s: &str) -> Option<f64> {
    let s = s.trim();
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").ok()
        .or_else(|| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)))
        .map(|dt| dt.and_utc().timestamp() as f64)
}

fn save_png(path: &PathBuf, img: &egui::ColorImage) -> Result<(), String> {
    let [w, h] = img.size;
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = img.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b(), 255]).collect();
    wr.write_image_data(&data).map_err(|e| e.to_string())
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.poll();
        // egui は入力かサーバーの応答が無いと再描画しない → 操作していなくてもウォッチリストの気配（60秒ごと）や
        // Market（15/120秒ごと）の定期更新が止まらないよう、ときどき起こす（poll するだけなので負荷はほぼ無い）
        ctx.request_repaint_after(Duration::from_secs(5));
        if let Some(t) = self.reload_at {
            ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
        let shot_msg = self.shot_status.lock().unwrap().take();
        if let Some(m) = shot_msg {
            self.set_status(m, false);
        }
        // キー入力
        if !ctx.text_edit_focused() {
            let typed: Option<String> = ctx.input(|i| if i.modifiers.ctrl || i.modifiers.command { None } else {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Text(t) if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '^' || c == '.') => Some(t.clone()),
                    _ => None,
                })
            });
            if let Some(t) = typed {
                self.sym_edit = t.to_uppercase();
                self.focus_sym = true;
            }
            let (z, y, shot) = ctx.input(|i| (
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                i.modifiers.command && (i.key_pressed(egui::Key::Y) || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S)));
            if z {
                self.undo_redo(false);
            }
            // 銘柄送り
            let step = ctx.input(|i| {
                if i.modifiers.command || i.modifiers.alt {
                    0
                } else if i.key_pressed(egui::Key::ArrowDown) || (i.key_pressed(egui::Key::Space) && !i.modifiers.shift) {
                    1
                } else if i.key_pressed(egui::Key::ArrowUp) || (i.key_pressed(egui::Key::Space) && i.modifiers.shift) {
                    -1
                } else {
                    0
                }
            });
            if step != 0 {
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                self.nav_step(step);
            }
            if y {
                self.undo_redo(true);
            }
            if shot {
                self.take_screenshot(ctx);
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh();
        }
        egui::Panel::top("tb").show(ui, |ui| panels::toolbar(self, ui));
        egui::Panel::bottom("st").show(ui, |ui| {
            ui.horizontal(|ui| {
                let col = if self.status.starts_with('⚠') { Color32::from_rgb(0xff, 0xb7, 0x4d) } else { MUTED };
                ui.label(RichText::new(&self.status).color(col).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(&self.core).color(MUTED).small());
                });
            });
        });
        if self.s.watchlist_visible {
            // 幅は通常表示と一覧表で別々に覚える
            let (id, w) = if self.s.watch_table { ("wl_table", 900.0) } else { ("wl", 215.0) };
            egui::Panel::left(id).default_size(w).show(ui, |ui| panels::watchlist(self, ui));
        }
        if !self.s.right.is_empty() {
            egui::Panel::right("right").default_size(430.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (k, n) in [("market", "Market"), ("screener", "Screener"), ("groups", "Groups")] {
                        if ui.selectable_label(self.s.right == k, n).clicked() {
                            self.s.right = k.into();
                            self.last_market = Instant::now() - Duration::from_secs(3600);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("x").clicked() {
                            self.s.right.clear();
                        }
                    });
                });
                ui.separator();
                match self.s.right.as_str() {
                    "market" => panels::market(self, ui),
                    "groups" => panels::groups(self, ui),
                    _ => panels::screener(self, ui),
                }
            });
        }
        let bg = hex(&self.s.bg);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| self.charts(ui));
        panels::dialogs(self, ctx);
        if let Some((path, t0)) = self.screenshot.clone() {
            if t0.elapsed() > Duration::from_secs(7) && !self.panels.iter().any(|p| p.loading) {
                self.screenshot = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = save_png(&PathBuf::from(&path), &img);
                    std::process::exit(0);
                })));
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo");
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1).cloned());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1500.0, 950.0]).with_title("KabuView (Rust)"),
        ..Default::default()
    };
    eframe::run_native("KabuView", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, demo, shot)))))
}

