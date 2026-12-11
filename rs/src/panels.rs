//! ツールバー・ウォッチリスト・Market・Screener・設定/NAAIM/Export ウィンドウ・描画ダイアログ
use crate::bridge::{dec_f64, dec_i64};
use crate::chart::{fmt_val, Tool, DN, MUTED, TEXT, UP};
use crate::drawings::Drawing;
use crate::model::{hex, is_intraday, to_hex, TIMEFRAMES};
use crate::{parse_t, App, IndCfg, Req, LAYOUTS};
use eframe::egui::{self, Color32, Pos2, RichText, Sense, Stroke, Vec2};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

const GOOD: Color32 = UP;
const BAD: Color32 = DN;

fn c(ok: bool) -> Color32 {
    if ok { GOOD } else { BAD }
}

pub fn current_list(wl: &Value) -> Vec<String> {
    let cur = wl.get("current").and_then(|c| c.as_str()).unwrap_or("Main");
    wl.get("lists").and_then(|l| l.get(cur)).and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_else(|| ["SPY", "QQQ", "AAPL", "MSFT", "NVDA", "AMZN", "META", "GOOGL", "TSLA"].iter().map(|s| s.to_string()).collect())
}

fn list_names(wl: &Value) -> Vec<String> {
    let mut v: Vec<String> = wl.get("lists").and_then(|l| l.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    if v.is_empty() {
        v.push("Main".into());
    }
    v
}

fn set_list(app: &mut App, name: &str, syms: Vec<String>) {
    if !app.wl.is_object() {
        app.wl = json!({});
    }
    if app.wl.get("lists").map(|l| !l.is_object()).unwrap_or(true) {
        app.wl["lists"] = json!({});
    }
    app.wl["lists"][name] = json!(syms);
    save_wl(app);
}

fn save_wl(app: &mut App) {
    let _ = crate::write_atomic(&crate::config_dir().join("watchlists.json"),
                                serde_json::to_string_pretty(&app.wl).unwrap_or_default().as_bytes());
    app.last_quotes = Instant::now() - Duration::from_secs(3600);
}

fn cur_name(app: &App) -> String {
    app.wl.get("current").and_then(|c| c.as_str()).unwrap_or("Main").to_string()
}

/// 銘柄入力欄の候補: 完全一致 → ティッカーの前方一致（人気順）→ 銘柄名に含む、の順に最大 n 件
pub fn symbol_matches(all: &[(String, String)], q: &str, n: usize) -> Vec<(String, String)> {
    let q = q.trim().to_uppercase();
    if q.is_empty() {
        return vec![];
    }
    let mut out: Vec<(String, String)> = vec![];
    if let Some(x) = all.iter().find(|(s, _)| *s == q) {
        out.push(x.clone());
    }
    for x in all.iter().filter(|(s, _)| s.starts_with(&q) && *s != q) {
        if out.len() >= n {
            return out;
        }
        out.push(x.clone());
    }
    if q.len() >= 2 {
        let ql = q.to_lowercase();
        for x in all.iter().filter(|(s, nm)| !s.starts_with(&q) && nm.to_lowercase().contains(&ql)) {
            if out.len() >= n {
                break;
            }
            out.push(x.clone());
        }
    }
    out
}

// ---------------------------------------------------------------- ツールバー
pub fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.toggle_value(&mut app.s.watchlist_visible, "Watchlist");
        for (k, n) in [("market", "Market"), ("screener", "Screener"), ("groups", "Groups")] {
            if ui.selectable_label(app.s.right == k, n).clicked() {
                app.s.right = if app.s.right == k { String::new() } else { k.into() };
                app.last_market = Instant::now() - Duration::from_secs(3600);
            }
        }
        ui.separator();
        let r = ui.add(egui::TextEdit::singleline(&mut app.sym_edit).desired_width(90.0).hint_text("Symbol"));
        if app.focus_sym {
            r.request_focus();
            app.focus_sym = false;
            app.sym_popup = true;
            app.sym_pick = None;
        }
        if r.changed() || r.gained_focus() {
            app.sym_popup = true;
            app.sym_pick = None;
        }
        let matches = if app.sym_popup { symbol_matches(&app.symbols, &app.sym_edit, 12) } else { vec![] };
        if r.has_focus() && !matches.is_empty() {
            let (dn, up, esc) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp),
                                              i.key_pressed(egui::Key::Escape)));
            if dn {
                app.sym_pick = Some(app.sym_pick.map(|k| (k + 1).min(matches.len() - 1)).unwrap_or(0));
            }
            if up {
                app.sym_pick = app.sym_pick.and_then(|k| k.checked_sub(1));
            }
            if esc {
                app.sym_popup = false;
            }
        }
        let mut chosen: Option<String> = None;
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            chosen = Some(app.sym_pick.and_then(|k| matches.get(k)).map(|m| m.0.clone()).unwrap_or_else(|| app.sym_edit.clone()));
        }
        if app.sym_popup && !matches.is_empty() && chosen.is_none() {
            let area = egui::Area::new(egui::Id::unique("sym_popup")).order(egui::Order::Foreground)
                .fixed_pos(r.rect.left_bottom() + Vec2::new(0.0, 2.0)).show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(320.0);
                        for (k, (sym, name)) in matches.iter().enumerate() {
                            let name: String = if name.chars().count() > 44 { name.chars().take(43).collect::<String>() + "…" } else { name.clone() };
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&format!("{sym:<7}"), 0.0, egui::TextFormat { font_id: egui::FontId::monospace(13.0), color: TEXT, ..Default::default() });
                            job.append(&name, 8.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: MUTED, ..Default::default() });
                            let row = ui.add(egui::Button::selectable(app.sym_pick == Some(k), job).min_size(Vec2::new(ui.available_width(), 0.0)));
                            if app.sym_pick == Some(k) {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() {
                                chosen = Some(sym.clone());
                            }
                        }
                    });
                });
            let over = ui.input(|i| i.pointer.hover_pos()).map(|p| area.response.rect.contains(p)).unwrap_or(false);
            if !r.has_focus() && !over {
                app.sym_popup = false;
            }
        }
        if let Some(s) = chosen {
            app.sym_popup = false;
            app.sym_pick = None;
            app.set_symbol(&s);
            ui.ctx().memory_mut(|m| m.surrender_focus(r.id));
        }
        ui.separator();
        let cur_tf = app.active_cfg().tf.clone();
        for tf in TIMEFRAMES {
            if ui.selectable_label(cur_tf == tf, tf).clicked() {
                app.set_tf(tf);
            }
        }
        if ui.selectable_label(app.s.ext, "Ext").on_hover_text("Extended hours (pre/after market) on intraday charts").clicked() {
            app.s.ext = !app.s.ext;
            for i in 0..app.n_layout() {
                if is_intraday(&app.panels[i].cfg.tf) {
                    app.load(i, true);
                }
            }
        }
        ui.separator();
        if ui.button("Indicators").clicked() {
            app.settings_open = true;
        }
        let lay = LAYOUTS.iter().find(|l| l.0 == app.s.layout).map(|l| l.1).unwrap_or("1 chart");
        egui::ComboBox::from_id_salt("layout").selected_text(format!("Layout: {lay}")).show_ui(ui, |ui| {
            for (k, name, _) in LAYOUTS {
                if ui.selectable_label(app.s.layout == k, name).clicked() && app.s.layout != k {
                    app.s.layout = k.into();
                    let before = app.panels.len();
                    crate_ensure(app);
                    for i in 0..app.n_layout() {
                        if i >= before || app.panels[i].chart.n() == 0 {
                            app.load(i, false);
                        }
                    }
                    app.save_settings();
                }
            }
        });
        ui.toggle_value(&mut app.s.sync, "Sync").on_hover_text("Sync time axis and crosshair across charts");
        if ui.button("Refresh").on_hover_text("F5").clicked() {
            app.refresh();
        }
        if ui.button("Export").on_hover_text("Export price data (OHLCV) to CSV / TSV").clicked() {
            app.export.open = true;
        }
        if ui.button("Screenshot").on_hover_text("Save PNG to ~/Pictures/KabuView (Ctrl+Shift+S)").clicked() {
            let ctx = ui.ctx().clone();
            app.take_screenshot(&ctx);
        }
    });
    ui.horizontal_wrapped(|ui| {
        let a = app.s.active;
        for (t, name, tip) in Tool::ALL {
            if ui.selectable_label(app.panels[a].chart.tool == t, name).on_hover_text(tip).clicked() {
                app.panels[a].chart.tool = t;
            }
        }
        if ui.toggle_value(&mut app.s.draw_tf_only, "This TF only").on_hover_text(
            "New drawings appear only on the current timeframe. Change any drawing later: right-click -> Visible on timeframes").changed() {
            app.apply_look();
            app.save_settings();
        }
        if ui.button("Clear").on_hover_text("Delete all drawings for this symbol").clicked() {
            app.panels[a].chart.drawings.retain(|d| !d.known());
            app.panels[a].chart.drawings_changed = true;
        }
        ui.label(RichText::new("  Ctrl+Z undo · right-click a drawing to edit · price axis: drag/scroll, double-click = auto · click legend items to show/hide")
            .color(Color32::from_rgb(0x5d, 0x60, 0x6b)).small());
    });
}

fn crate_ensure(app: &mut App) {
    // ensure_panels は private なので同じ処理をここで
    let n = app.n_layout();
    while app.s.panels.len() < n {
        let base = app.s.panels[0].clone();
        let tf = ["1D", "1W", "1h", "1M"][app.s.panels.len() % 4].to_string();
        app.s.panels.push(crate::PanelCfg { tf, ..base });
    }
    while app.panels.len() < app.s.panels.len() {
        let cfg = app.s.panels[app.panels.len()].clone();
        let mut chart = crate::chart::Chart::new();
        chart.weights = cfg.ind.heights.clone();
        chart.hidden = cfg.ind.hidden.iter().cloned().collect();
        app.panels.push(crate::Panel { cfg, chart, req: 0, loading: false, server_panes: vec![] });
    }
    if app.s.active >= n {
        app.s.active = 0;
    }
    app.apply_look();
}

// ---------------------------------------------------------------- ウォッチリスト
pub fn watchlist(app: &mut App, ui: &mut egui::Ui) {
    let names = list_names(&app.wl);
    let mut cur = cur_name(app);
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("wlsel").selected_text(&cur).width(120.0).show_ui(ui, |ui| {
            for n in &names {
                if ui.selectable_label(*n == cur, n).clicked() {
                    cur = n.clone();
                }
            }
        });
        ui.menu_button("…", |ui| {
            if ui.button("New list").clicked() {
                let mut k = 1;
                while names.contains(&format!("List {k}")) {
                    k += 1;
                }
                let n = format!("List {k}");
                set_list(app, &n, vec![]);
                cur = n;
                ui.close();
            }
            if ui.button("Rename list…").clicked() {
                app.rename_edit = Some(cur.clone());
                ui.close();
            }
            if names.len() > 1 && ui.button("Delete list").clicked() {
                if let Some(o) = app.wl.get_mut("lists").and_then(|l| l.as_object_mut()) {
                    o.remove(&cur);
                }
                cur = list_names(&app.wl)[0].clone();
                ui.close();
            }
            ui.separator();
            if ui.button("Sort A -> Z").clicked() {
                let mut l = current_list(&app.wl);
                l.sort();
                set_list(app, &cur, l);
                ui.close();
            }
            if ui.button("Sort by Chg% ↓").clicked() {
                let mut l = current_list(&app.wl);
                let q = |s: &String| app.quotes.get(s).and_then(|x| x.1).unwrap_or(f64::NEG_INFINITY);
                l.sort_by(|a, b| q(b).partial_cmp(&q(a)).unwrap_or(std::cmp::Ordering::Equal));
                set_list(app, &cur, l);
                ui.close();
            }
        });
        if ui.toggle_value(&mut app.s.watch_table, "Table").on_hover_text(
            "Show relative volume, RS days, market cap, closing ranges and industry for each symbol").changed() {
            app.last_quotes = Instant::now() - Duration::from_secs(3600);
            app.save_settings();
        }
    });
    if cur != cur_name(app) {
        if !app.wl.is_object() {
            app.wl = json!({});
        }
        if app.wl.get("lists").and_then(|l| l.get(&cur)).is_none() {
            let l = current_list(&app.wl);
            set_list(app, &cur, l);
        }
        app.wl["current"] = json!(cur);
        save_wl(app);
    }
    if let Some(mut name) = app.rename_edit.take() {
        let mut keep = true;
        ui.horizontal(|ui| {
            let r = ui.text_edit_singleline(&mut name);
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button("OK").clicked() {
                let old = cur_name(app);
                if !name.trim().is_empty() && name != old {
                    let l = current_list(&app.wl);
                    if let Some(o) = app.wl.get_mut("lists").and_then(|l| l.as_object_mut()) {
                        o.remove(&old);
                    }
                    set_list(app, name.trim(), l);
                    app.wl["current"] = json!(name.trim());
                    save_wl(app);
                }
                keep = false;
            }
        });
        if keep {
            app.rename_edit = Some(name);
        }
    }
    let syms = current_list(&app.wl);
    let mut action: Option<(usize, &str)> = None;
    let mut open: Option<String> = None;
    let active_sym = app.active_cfg().symbol.clone();
    let mut nav = syms.clone();
    if app.s.watch_table {
        (open, action, nav) = watch_table(app, ui, &syms, &active_sym);
    } else {
        egui::ScrollArea::vertical().max_height(ui.available_height() - 60.0).show(ui, |ui| {
            egui::Grid::new("wl").num_columns(3).spacing([10.0, 3.0]).show(ui, |ui| {
                ui.label(RichText::new("Symbol").color(MUTED).small());
                ui.label(RichText::new("Last").color(MUTED).small());
                ui.label(RichText::new("Chg%").color(MUTED).small());
                ui.end_row();
                for (k, sym) in syms.iter().enumerate() {
                    let r = ui.selectable_label(*sym == active_sym, RichText::new(sym).strong());
                    if r.clicked() {
                        open = Some(sym.clone());
                    }
                    r.context_menu(|ui| {
                        if let Some(a) = row_menu(ui, true) {
                            action = Some((k, a));
                        }
                    });
                    match app.quotes.get(sym) {
                        Some((last, chg)) => {
                            let col = c(chg.unwrap_or(0.0) >= 0.0);
                            ui.label(RichText::new(format!("{last:.2}")).color(col));
                            ui.label(RichText::new(chg.map(|c| format!("{c:+.2}%")).unwrap_or("—".into())).color(col));
                        }
                        None => {
                            ui.label("–");
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        });
    }
    if let Some(s) = open {
        app.open_from(&s, nav);
    }
    if let Some((k, a)) = action {
        let mut l = syms.clone();
        let s = l.remove(k);
        match a {
            "top" => l.insert(0, s),
            "up" => l.insert(k.saturating_sub(1), s),
            "down" => l.insert((k + 1).min(l.len()), s),
            "bottom" => l.push(s),
            _ => {}
        }
        let n = cur_name(app);
        set_list(app, &n, l);
    }
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut app.add_edit).hint_text("Add: AAPL, 7203.T").desired_width(140.0));
        if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button("+").clicked() {
            let mut l = current_list(&app.wl);
            for s in app.add_edit.split(|c: char| c == ',' || c.is_whitespace()) {
                let s = s.trim().to_uppercase();
                if !s.is_empty() && !l.contains(&s) {
                    l.push(s);
                }
            }
            app.add_edit.clear();
            let n = cur_name(app);
            set_list(app, &n, l);
        }
    });
    ui.label(RichText::new("Click to open · right-click to move/remove").color(MUTED).small());
}

/// 行の右クリックメニュー。並べ替え中は順番の移動に意味が無いので Remove だけ
fn row_menu(ui: &mut egui::Ui, movable: bool) -> Option<&'static str> {
    let mut out = None;
    for (a, lab) in [("top", "Move to top"), ("up", "Move up"), ("down", "Move down"), ("bottom", "Move to bottom"), ("del", "Remove")] {
        if (movable || a == "del") && ui.button(lab).clicked() {
            out = Some(a);
            ui.close();
        }
    }
    out
}

/// 一覧表の列: (見出し, キー, 幅, 説明)
const WATCH_COLS: [(&str, &str, f32, &str); 12] = [
    ("Symbol", "symbol", 64.0, "Click a header to sort: descending, ascending, then back to list order"),
    ("Last", "last", 64.0, "Last price"),
    ("Chg%", "chg", 60.0, "Change from the previous close"),
    ("RV 20d", "rv20", 58.0, "Relative volume: today's volume ÷ average of the prior 20 days.\nDuring the US session it is projected to a full day. A dot marks 1.5 or more"),
    ("RV 10d", "rv10", 58.0, "Relative volume against the prior 10 days"),
    ("RS Days 20d", "rsd20", 80.0, "Days out of the last 20 that beat the index (SPY; Nikkei 225 for .T)"),
    ("RS Days 5d", "rsd5", 74.0, "Days out of the last 5 that beat the index"),
    ("Mkt Cap", "mcap", 74.0, "Market cap (net assets for ETFs)"),
    ("DCR", "dcr", 58.0, "Daily closing range: where the price sits in today's range (0% = low, 100% = high)"),
    ("WCR", "wcr", 58.0, "Weekly closing range: where the price sits in this week's range"),
    ("Volume", "vol", 90.0, "Today's volume"),
    ("Industry", "industry", 146.0, "Same industry as the open symbol is shown in blue"),
];

fn fmt_cap(v: f64, cur: &str) -> String {
    let sign = match cur { "USD" => "$".to_string(), "JPY" => "¥".into(), "EUR" => "€".into(), "GBP" => "£".into(), x => format!("{x} ") };
    let (d, u) = if v >= 1e12 { (1e12, "T") } else if v >= 1e9 { (1e9, "B") } else { (1e6, "M") };
    let n = format!("{:.2}", v / d);
    format!("{sign}{}{u}", n.trim_end_matches('0').trim_end_matches('.'))
}

fn fmt_int(v: f64) -> String {
    let s = format!("{v:.0}");
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// ウォッチリストの一覧表。(開く銘柄, 右クリックの操作, 表示順の銘柄リスト) を返す
fn watch_table(app: &mut App, ui: &mut egui::Ui, syms: &[String], active: &str) -> (Option<String>, Option<(usize, &'static str)>, Vec<String>) {
    let (mut open, mut action) = (None, None);
    let (sk, desc) = app.s.watch_sort.clone();
    let rows = &app.watch_rows;
    let val = |k: usize, c: &str| rows.get(&syms[k]).map(|r| &r[c]).unwrap_or(&Value::Null);
    // 時価総額が無い銘柄（指数・為替など）は出さない。未取得・取得失敗なら出しておく
    let mut order: Vec<usize> = (0..syms.len()).filter(|&k| !val(k, "nocap").as_bool().unwrap_or(false)).collect();
    if !sk.is_empty() {
        order.sort_by(|&a, &b| {
            let (va, vb) = (val(a, &sk), val(b, &sk));
            let o = match (va.as_f64(), vb.as_f64()) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                // 値の無い銘柄は向きによらず最後
                (Some(_), None) => return std::cmp::Ordering::Less,
                (None, Some(_)) => return std::cmp::Ordering::Greater,
                _ if sk == "symbol" => syms[a].cmp(&syms[b]),
                _ => {
                    let (x, y) = (va.as_str().unwrap_or(""), vb.as_str().unwrap_or(""));
                    if x.is_empty() != y.is_empty() {
                        return x.is_empty().cmp(&y.is_empty());
                    }
                    x.cmp(y)
                }
            };
            if desc { o.reverse() } else { o }
        });
    }
    let industry = rows.get(active).and_then(|r| r["industry"].as_str()).unwrap_or("").to_string();
    let min_w: f32 = WATCH_COLS.iter().map(|c| c.2).sum();
    let font = egui::FontId::proportional(13.0);
    let (row_h, pad) = (28.0, 8.0);
    let line = Stroke::new(1.0, hex("#1e222d"));
    let mut sort = None;
    egui::ScrollArea::horizontal().id_salt("wlt_h").max_height(ui.available_height() - 78.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let w = ui.available_width().max(min_w);
        // 余った幅は業種の列に回す
        let col_w = |i: usize| WATCH_COLS[i].2 + if i == WATCH_COLS.len() - 1 { w - min_w } else { 0.0 };
        let left = |key: &str| matches!(key, "symbol" | "industry");
        ui.vertical(|ui| {
            let (head, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
            let mut x = head.left();
            for (i, (name, key, _, tip)) in WATCH_COLS.iter().enumerate() {
                let r = egui::Rect::from_min_size(Pos2::new(x, head.top()), Vec2::new(col_w(i), head.height()));
                x = r.right();
                let resp = ui.interact(r, ui.scope_id().with(("wlt_head", *key)), Sense::click()).on_hover_text(*tip);
                let on = sk == *key;
                let col = if on { PERF_POS } else if resp.hovered() { TEXT } else { MUTED };
                let txt = format!("{name}{}", if on { if desc { " v" } else { " ^" } } else { "" });
                let (pos, al) = if left(key) { (r.left_center() + Vec2::new(pad, 0.0), egui::Align2::LEFT_CENTER) }
                                else { (r.right_center() - Vec2::new(pad, 0.0), egui::Align2::RIGHT_CENTER) };
                ui.painter().text(pos, al, txt, egui::FontId::proportional(11.0), col);
                if resp.clicked() {
                    // 数値は大きい順、文字は A→Z から始め、逆順 → リスト順と回す
                    let first = !left(key);
                    sort = Some(if !on { (key.to_string(), first) } else if desc == first { (key.to_string(), !first) } else { (String::new(), true) });
                }
            }
            ui.painter().hline(head.x_range(), head.bottom(), line);
            egui::ScrollArea::vertical().id_salt("wlt_v").auto_shrink([false, true]).show_rows(ui, row_h, order.len(), |ui, range| {
                for &k in &order[range] {
                    let sym = &syms[k];
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
                    let p = ui.painter();
                    if sym == active || resp.hovered() {
                        p.rect_filled(rect, 0.0, hex(if sym == active { "#2a2e39" } else { "#1c2030" }));
                    }
                    p.hline(rect.x_range(), rect.bottom(), line);
                    let mut x = rect.left();
                    for (i, (_, key, _, _)) in WATCH_COLS.iter().enumerate() {
                        let r = egui::Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(col_w(i), row_h));
                        x = r.right();
                        let v = val(k, key);
                        if left(key) {
                            let (t, col) = if *key == "symbol" { (sym.as_str(), TEXT) } else {
                                let t = v.as_str().unwrap_or("");
                                (t, if !t.is_empty() && t == industry { PERF_POS } else { TEXT })
                            };
                            let mut job = egui::text::LayoutJob::simple_singleline(t.to_string(), font.clone(), col);
                            job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 2.0 * pad);
                            let g = p.layout_job(job);
                            p.galley(Pos2::new(r.left() + pad, r.center().y - g.size().y / 2.0), g, col);
                            continue;
                        }
                        let at = r.right_center() - Vec2::new(pad, 0.0);
                        let Some(n) = v.as_f64() else {
                            p.text(at, egui::Align2::RIGHT_CENTER, "–", font.clone(), MUTED);
                            continue;
                        };
                        let up = val(k, "chg").as_f64().unwrap_or(0.0) >= 0.0;
                        let (t, col) = match *key {
                            "last" => (format!("{n:.2}"), c(up)),
                            "chg" => (format!("{n:+.2}%"), c(up)),
                            "rv20" | "rv10" => (format!("{n:.2}"), TEXT),
                            "mcap" => (fmt_cap(n, val(k, "cur").as_str().unwrap_or("USD")), TEXT),
                            "dcr" | "wcr" => (format!("{n:.0}%"), if n >= 50.0 { PERF_POS } else { PERF_NEG }),
                            _ => (fmt_int(n), TEXT),
                        };
                        p.text(at, egui::Align2::RIGHT_CENTER, t, font.clone(), col);
                        if key.starts_with("rv") && n >= 1.5 {
                            p.circle_filled(Pos2::new(r.right() - 3.0, r.center().y), 1.8, MUTED);
                        }
                        if matches!(*key, "dcr" | "wcr") {
                            // 値幅の中の位置を縦棒の高さで
                            let h = 2.0 + (row_h - 12.0) * (n / 100.0).clamp(0.0, 1.0) as f32;
                            let b = Pos2::new(r.left() + pad, r.bottom() - 5.0);
                            p.rect_filled(egui::Rect::from_min_max(b - Vec2::new(0.0, h), b + Vec2::new(4.0, 0.0)), 1.5, PERF_POS);
                        }
                    }
                    if resp.clicked() {
                        open = Some(sym.clone());
                    }
                    resp.context_menu(|ui| {
                        if let Some(a) = row_menu(ui, sk.is_empty()) {
                            action = Some((k, a));
                        }
                    });
                }
            });
        });
    });
    if order.len() < syms.len() {
        ui.label(RichText::new(format!("{} without a market cap not shown", syms.len() - order.len())).color(MUTED).small());
    }
    let nav = order.iter().map(|&k| syms[k].clone()).collect();
    if let Some(s) = sort {
        app.s.watch_sort = s;
        app.save_settings();
    }
    (open, action, nav)
}

// ---------------------------------------------------------------- Market
pub fn market(app: &mut App, ui: &mut egui::Ui) {
    let m_arc = app.market.clone();            // Arc なので中身はコピーしない
    let m: &Value = &m_arc;
    if m.is_null() {
        ui.label(RichText::new("Loading…").color(MUTED));
        return;
    }
    let title = match (m.get("universe").and_then(|x| x.as_str()), m.get("date").and_then(|x| x.as_str())) {
        (Some(u), Some(d)) => format!("Market — {u}, {d}"),
        _ => "Market — breadth data not loaded (Indicators -> Breadth)".into(),
    };
    ui.label(RichText::new(title).strong());
    let mut open = None;
    egui::Grid::new("idx").num_columns(8).striped(true).spacing([8.0, 3.0]).show(ui, |ui| {
        for h in ["Index", "Last", "Chg%", "21E", "50S", "200S", "vs 50%", "DD"] {
            ui.label(RichText::new(h).color(MUTED).small());
        }
        ui.end_row();
        for r in m["indices"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            if ui.selectable_label(false, RichText::new(r["label"].as_str().unwrap_or("")).strong()).clicked() {
                open = r["symbol"].as_str().map(String::from);
            }
            let f = |k: &str| r[k].as_f64().unwrap_or(f64::NAN);
            ui.label(format!("{:.2}", f("close")));
            ui.label(RichText::new(format!("{:+.2}%", f("chg"))).color(c(f("chg") >= 0.0)));
            for k in ["e21", "s50", "s200"] {
                let ok = r[k].as_bool().unwrap_or(false);
                ui.label(RichText::new(if ok { "+" } else { "−" }).color(c(ok)));
            }
            ui.label(RichText::new(format!("{:+.1}%", f("d50"))).color(c(f("d50") >= 0.0)));
            let dd = r["dd"].as_f64().unwrap_or(f64::NAN);
            ui.label(RichText::new(if dd.is_finite() { format!("{dd:.0}") } else { "–".into() }).color(if dd >= 5.0 { BAD } else { TEXT }));
            ui.end_row();
        }
    });
    if let Some(s) = open {
        app.set_symbol(&s);
    }
    ui.add_space(6.0);
    let b = &m["b"];
    let f = |v: &Value, k: &str| v[k].as_f64().unwrap_or(f64::NAN);
    egui::Grid::new("brd").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
        let row = |ui: &mut egui::Ui, lab: &str, parts: Vec<(String, Color32)>| {
            ui.label(RichText::new(lab).color(MUTED));
            ui.horizontal(|ui| {
                for (t, col) in parts {
                    // Breadth 未読み込みの値（NaN）は「–」に
                    let bad = t.contains("NaN") || t.contains("inf");
                    let t = if bad { "–".to_string() } else { t };
                    ui.label(RichText::new(t).color(if bad { MUTED } else { col }));
                }
            });
            ui.end_row();
        };
        for n in ["20", "50", "200"] {
            let (last, d5) = (f(b, &format!("PCT{n}")), f(b, &format!("PCT{n}")) - f(&m["b5"], &format!("PCT{n}")));
            row(ui, &format!("% above {n} MA"), if last.is_finite() {
                vec![(format!("{last:.0}%"), c(last >= 50.0)), (format!("({:+.0} 5d)", d5), c(d5 >= 0.0))]
            } else { vec![("–".into(), MUTED)] });
        }
        row(ui, "New highs / lows (52w)", vec![(format!("{:.0}", f(b, "NH")), UP), ("/".into(), MUTED), (format!("{:.0}", f(b, "NL")), DN)]);
        let net10 = m["net10"].as_f64().unwrap_or(f64::NAN);
        row(ui, "Net NH−NL, 10d avg", vec![(format!("{net10:+.0}"), c(net10 >= 0.0))]);
        let st = f(b, "STATE");
        row(ui, "NH−NL 3-day signal", vec![(if st > 0.0 { "positive 3+ days" } else if st < 0.0 { "negative 3+ days" } else { "mixed" }.into(),
                                            if st > 0.0 { UP } else if st < 0.0 { DN } else { MUTED })]);
        let (a, d) = (f(b, "ADV"), f(b, "DEC"));
        row(ui, "Advancers / Decliners", vec![(format!("{a:.0}"), UP), ("/".into(), MUTED), (format!("{d:.0}"), DN), (format!("({:.2})", a / d.max(1.0)), MUTED)]);
        let ad10 = f(b, "AD") - f(&m["b10"], "AD");
        row(ui, "A/D line, 10-day change", vec![(format!("{ad10:+.0}"), c(ad10 >= 0.0))]);
        let (mco, mcs) = (f(b, "MCO"), f(b, "MCS"));
        row(ui, "McClellan Osc / Summation", vec![(format!("{mco:+.1}"), c(mco >= 0.0)), ("/".into(), MUTED),
                                                  (format!("{mcs:.0}"), c(mcs >= f(&m["b5"], "MCS")))]);
        let cum = f(b, "CUMNHNL") - f(&m["b10"], "CUMNHNL");
        row(ui, "Cumulative NH−NL, 10-day change", vec![(format!("{cum:+.0}"), c(cum >= 0.0))]);
        row(ui, "4% Breadth up / down today", vec![(format!("{:.0}", f(b, "B4UP")), UP), ("/".into(), MUTED), (format!("{:.0}", f(b, "B4DN")), DN)]);
        row(ui, "4% ratio 5d / 10d", vec![(format!("{:.2}", f(b, "R5")), c(f(b, "R5") >= 1.0)), ("/".into(), MUTED), (format!("{:.2}", f(b, "R10")), c(f(b, "R10") >= 1.0))]);
        if let Some(na) = m["naaim"].as_array() {
            let (l, p) = (na[0].as_f64().unwrap_or(0.0), na[1].as_f64().unwrap_or(0.0));
            row(ui, "NAAIM exposure (w/w)", vec![(format!("{l:.2}"), if l >= 100.0 { DN } else if l <= 25.0 { UP } else { TEXT }),
                                                 (format!("({:+.2}, {})", l - p, na[2].as_str().unwrap_or("")), MUTED)]);
        }
        if let Some(nf) = m["nfci"].as_array() {
            let (l, p) = (nf[0].as_f64().unwrap_or(0.0), nf[1].as_f64().unwrap_or(0.0));
            row(ui, "NFCI (4w change)", vec![(format!("{l:+.3}"), c(l < 0.0)), (format!("({:+.3})", l - p), c(l - p < 0.0))]);
        }
    });
    // % above MA（1年）
    if m.get("pct_t").is_none() {
        ui.add_space(8.0);
        ui.label(RichText::new("% above MA chart appears when breadth data has loaded (see the status bar for download progress).")
            .color(MUTED).small());
    }
    if m.get("pct_t").is_some() {
        let t = dec_i64(&m["pct_t"]);
        let series: Vec<(&str, Vec<f64>, Color32)> = [("20", "#9598a1"), ("50", "#2962ff"), ("200", "#ff9800")].iter()
            .filter_map(|(k, col)| m["pct"].get(*k).map(|v| (*k, dec_f64(v), hex(col)))).collect();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ui.available_height().max(160.0) - 4.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, hex("#131722"));
        let n = t.len().max(2);
        let xp = |i: usize| rect.left() + 4.0 + (rect.width() - 8.0) * i as f32 / (n - 1) as f32;
        let yp = |v: f64| rect.bottom() - 4.0 - (rect.height() - 24.0) * (v / 100.0) as f32;
        p.line_segment([Pos2::new(rect.left(), yp(50.0)), Pos2::new(rect.right(), yp(50.0))], Stroke::new(1.0, hex("#434651")));
        for (_, y, col) in &series {
            let pts: Vec<Pos2> = y.iter().enumerate().filter(|(_, v)| v.is_finite()).map(|(i, v)| Pos2::new(xp(i), yp(*v))).collect();
            if pts.len() > 1 {
                p.add(egui::Shape::line(pts, Stroke::new(1.5, *col)));
            }
        }
        let hi = resp.hover_pos().map(|h| (((h.x - rect.left() - 4.0) / (rect.width() - 8.0) * (n - 1) as f32).round().clamp(0.0, (n - 1) as f32)) as usize);
        let i = hi.unwrap_or(n - 1).min(t.len().saturating_sub(1));
        if let Some(h) = hi {
            p.line_segment([Pos2::new(xp(h), rect.top()), Pos2::new(xp(h), rect.bottom())], Stroke::new(1.0, MUTED));
        }
        let mut x = rect.left() + 6.0;
        let date = chrono::DateTime::from_timestamp(t.get(i).copied().unwrap_or(0), 0).unwrap_or_default().format("%Y-%m-%d").to_string();
        let g = p.layout_no_wrap(date, egui::FontId::proportional(11.0), MUTED);
        let w = g.size().x;
        p.galley(Pos2::new(x, rect.top() + 3.0), g, MUTED);
        x += w + 8.0;
        for (k, y, col) in &series {
            let v = y.get(i).copied().unwrap_or(f64::NAN);
            let g = p.layout_no_wrap(format!("{k} MA {}", if v.is_finite() { format!("{v:.0}%") } else { "–".into() }), egui::FontId::proportional(11.0), *col);
            let w = g.size().x;
            p.galley(Pos2::new(x, rect.top() + 3.0), g, *col);
            x += w + 8.0;
        }
    }
}

// ---------------------------------------------------------------- Screener
pub fn screener(app: &mut App, ui: &mut egui::Ui) {
    let cr = &mut app.s.crit;
    ui.checkbox(&mut cr.tt, "Minervini Trend Template (all 8)").on_hover_text(
        "1 Close > 150 & 200 SMA · 2 150 > 200 SMA · 3 200 SMA rising (1 month) · 4 50 SMA > 150 & 200 · 5 Close > 50 SMA · \
         6 ≥ 30% above 52w low · 7 within 25% of 52w high · 8 RS Rating ≥ 70");
    egui::Grid::new("crit").num_columns(4).show(ui, |ui| {
        ui.label("RS Rating ≥");
        ui.add(egui::DragValue::new(&mut cr.rs_min).range(0..=99));
        ui.label("Price ≥ $");
        ui.add(egui::DragValue::new(&mut cr.min_price).range(0.0..=10000.0));
        ui.end_row();
        ui.label("Avg $vol 50d ≥ $M");
        ui.add(egui::DragValue::new(&mut cr.min_dvol_m).range(0.0..=1e6));
        ui.label("Within % of 52w high");
        ui.add(egui::DragValue::new(&mut cr.max_off_high).range(0.0..=100.0));
        ui.end_row();
        ui.label("ADR% (20d) ≥");
        ui.add(egui::DragValue::new(&mut cr.min_adr).range(0.0..=50.0).speed(0.1));
        ui.end_row();
    });
    ui.horizontal(|ui| {
        if ui.button("Run").clicked() {
            let c = app.s.crit.clone();
            app.send(json!({"cmd": "screen", "crit": {"tt": c.tt, "rs_min": c.rs_min, "min_price": c.min_price,
                            "min_dvol": c.min_dvol_m * 1e6, "max_off_high": c.max_off_high, "min_adr": c.min_adr}}), Req::Screen);
            app.screen_info = "Running…".into();
        }
        ui.menu_button("+ Watchlist", |ui| {
            let all: Vec<String> = app.screen_rows.iter().filter_map(|r| r["symbol"].as_str().map(String::from)).collect();
            let sel: Vec<String> = all.iter().filter(|s| app.screen_sel.contains(*s)).cloned().collect();
            let add = |app: &mut App, syms: Vec<String>, new_list: bool| {
                let (name, mut l) = if new_list {
                    (format!("Screener {}", chrono::Local::now().format("%m-%d")), vec![])
                } else {
                    (cur_name(app), current_list(&app.wl))
                };
                for s in syms {
                    if !l.contains(&s) {
                        l.push(s);
                    }
                }
                set_list(app, &name, l);
                if new_list {
                    app.wl["current"] = json!(name);
                    save_wl(app);
                }
            };
            if ui.button("Add selected to current list").clicked() {
                add(app, sel.clone(), false);
                ui.close();
            }
            if ui.button("Add all to current list").clicked() {
                add(app, all.clone(), false);
                ui.close();
            }
            if ui.button("Save all as a new list").clicked() {
                add(app, all, true);
                ui.close();
            }
        });
    });
    ui.label(RichText::new(&app.screen_info).color(MUTED).small());
    let cols: [(&str, &str); 10] = [("Symbol", "symbol"), ("Name", "name"), ("Close", "close"), ("Chg%", "chg"), ("RS", "rs"), ("TT", "tt"),
                                    ("Off hi%", "off_high"), ("Ext50%", "ext50"), ("ADR%", "adr"), ("$Vol50", "dvol50")];
    let (sk, desc) = app.screen_sort.clone();
    let rows_arc = app.screen_rows.clone();    // Arc: 行はコピーせず、参照を並べ替える
    let mut rows: Vec<&Value> = rows_arc.iter().collect();
    rows.sort_by(|a, b| {
        let o = match (a[&sk].as_f64(), b[&sk].as_f64()) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            _ => a[&sk].as_str().unwrap_or("").cmp(b[&sk].as_str().unwrap_or("")),
        };
        if desc { o.reverse() } else { o }
    });
    let mut open = None;
    egui::ScrollArea::both().show(ui, |ui| {
        egui::Grid::new("scr").num_columns(cols.len()).striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
            for (h, k) in cols {
                let mark = if sk == k { if desc { " v" } else { " ^" } } else { "" };
                if ui.selectable_label(false, RichText::new(format!("{h}{mark}")).color(MUTED).small()).clicked() {
                    app.screen_sort = (k.into(), if sk == k { !desc } else { k != "symbol" && k != "name" });
                }
            }
            ui.end_row();
            for r in &rows {
                let sym = r["symbol"].as_str().unwrap_or("").to_string();
                let sel = app.screen_sel.contains(&sym);
                let resp = ui.selectable_label(sel, RichText::new(&sym).strong());
                if resp.clicked() {
                    if ui.input(|i| i.modifiers.command) {
                        if !app.screen_sel.remove(&sym) {
                            app.screen_sel.insert(sym.clone());
                        }
                    } else {
                        app.screen_sel = [sym.clone()].into_iter().collect();
                        open = Some(sym.clone());
                    }
                }
                ui.label(RichText::new(r["name"].as_str().unwrap_or("")).small());
                for (_, k) in &cols[2..] {
                    let v = r[*k].as_f64();
                    let txt = match (v, *k) {
                        (None, _) => "–".into(),
                        (Some(x), "dvol50") => fmt_val(x, true, 0),
                        (Some(x), "rs") | (Some(x), "tt") => format!("{x:.0}"),
                        (Some(x), "chg") => format!("{x:+.2}"),
                        (Some(x), "close") => format!("{x:.2}"),
                        (Some(x), _) => format!("{x:.1}"),
                    };
                    let col = if *k == "chg" { c(v.unwrap_or(0.0) >= 0.0) } else { TEXT };
                    ui.label(RichText::new(txt).color(col));
                }
                ui.end_row();
            }
        });
    });
    if let Some(s) = open {
        app.set_symbol(&s);
    }
}

// ---------------------------------------------------------------- 業種別 RS
pub fn groups(app: &mut App, ui: &mut egui::Ui) {
    let theme = app.group_level == "theme";
    if theme && app.themes.is_null() {
        app.themes = Arc::new(json!({"loading": true}));
        app.send(json!({"cmd": "themes"}), Req::Themes);
    } else if !theme && app.groups.is_null() {
        app.groups = Arc::new(json!({"loading": true}));
        app.send(json!({"cmd": "groups"}), Req::Groups);
    }
    // 業種・セクターの全銘柄リストを含むので大きい。毎フレームの deep copy を避けて Arc を共有する
    let g_arc = if theme { app.themes.clone() } else { app.groups.clone() };
    let g: &Value = &g_arc;
    ui.horizontal(|ui| {
        for (k, n) in [("theme", "Themes"), ("industry", "Industries"), ("sector", "Sectors")] {
            if ui.selectable_label(app.group_level == k, n).clicked() {
                app.group_level = k.into();
                app.group_sel = None;
            }
        }
        ui.separator();
        for (k, n) in [("perf", "Perf"), ("table", "Table"), ("rrg", "RRG")] {
            if ui.selectable_label(app.group_view == k, n).clicked() {
                app.group_view = k.into();
            }
        }
        if ui.button("Reload").on_hover_text("Recompute (and re-download the sector list / ETF holdings)").clicked() {
            if theme {
                app.themes = Arc::new(json!({"loading": true}));
                app.theme_members.clear();
                app.send(json!({"cmd": "themes", "force": true}), Req::Themes);
            } else {
                app.groups = Arc::new(json!({"loading": true}));
                app.send(json!({"cmd": "groups", "force": true}), Req::Groups);
            }
        }
    });
    if g.get("loading").is_some() {
        ui.label(RichText::new(if theme { "Loading ETF prices and holdings… (first time ~30 s)" } else { "Loading…" }).color(MUTED));
        return;
    }
    ui.label(RichText::new(g["info"].as_str().unwrap_or("")).color(MUTED).small());
    let lvl = app.group_level.clone();
    if app.group_view == "perf" {
        perf(app, ui, g, &lvl);
        group_members(app, ui, g);
        return;
    }
    ui.label(RichText::new("RS = median RS Rating of the group's stocks · Δ = change vs 1 / 4 weeks ago · rank 4w = rank 4 weeks ago").color(MUTED).small());
    if app.group_view == "rrg" {
        rrg(app, ui, g, &lvl);
        group_members(app, ui, g);
        return;
    }
    let mut rows: Vec<&Value> = g[&lvl].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let (sk, desc) = app.group_sort.clone();
    rows.sort_by(|a, b| {
        let o = match (a[&sk].as_f64(), b[&sk].as_f64()) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            _ => a[&sk].as_str().unwrap_or("").cmp(b[&sk].as_str().unwrap_or("")),
        };
        if desc { o.reverse() } else { o }
    });
    let cols: [(&str, &str); 9] = [("#", "rank"), ("Group", "name"), ("N", "n"), ("RS", "rs"), ("Δ1w", "d1w"), ("Δ4w", "d4w"),
                                   ("4w ago", "rank_4w"), (">50MA%", "above50"), ("Chg%", "chg")];
    let members_h = if app.group_sel.is_some() { 260.0 } else { 0.0 };
    egui::ScrollArea::vertical().id_salt("grp").max_height((ui.available_height() - members_h).max(120.0)).show(ui, |ui| {
        egui::Grid::new("grpt").num_columns(cols.len()).striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
            for (h, k) in cols {
                let mark = if sk == k { if desc { " v" } else { " ^" } } else { "" };
                if ui.selectable_label(false, RichText::new(format!("{h}{mark}")).color(MUTED).small()).clicked() {
                    app.group_sort = (k.into(), if sk == k { !desc } else { !matches!(k, "rank" | "name" | "rank_4w") });
                }
            }
            ui.end_row();
            for r in &rows {
                let name = r["name"].as_str().unwrap_or("").to_string();
                let key = format!("{lvl}:{name}");
                ui.label(format!("{}", r["rank"].as_i64().unwrap_or(0)));
                let sel = app.group_sel.as_deref() == Some(key.as_str());
                let tip = format!("{}\nTop RS: {}", r["sector"].as_str().unwrap_or(""),
                                  r["top"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default());
                if ui.selectable_label(sel, RichText::new(&name).strong()).on_hover_text(tip).clicked() {
                    app.group_sel = if sel { None } else { Some(key.clone()) };
                }
                ui.label(format!("{}", r["n"].as_i64().unwrap_or(0)));
                let f = |k: &str| r[k].as_f64();
                let rs = f("rs").unwrap_or(f64::NAN);
                ui.label(RichText::new(format!("{rs:.0}")).color(if rs >= 70.0 { UP } else if rs < 40.0 { DN } else { TEXT }).strong());
                for k in ["d1w", "d4w"] {
                    match f(k) {
                        Some(v) => ui.label(RichText::new(format!("{v:+.0}")).color(c(v >= 0.0))),
                        None => ui.label("–"),
                    };
                }
                ui.label(f("rank_4w").map(|v| format!("{v:.0}")).unwrap_or("–".into()));
                ui.label(f("above50").map(|v| format!("{v:.0}%")).unwrap_or("–".into()));
                match f("chg") {
                    Some(v) => ui.label(RichText::new(format!("{v:+.2}")).color(c(v >= 0.0))),
                    None => ui.label("–"),
                };
                ui.end_row();
            }
        });
    });
    group_members(app, ui, g);
}

fn group_members(app: &mut App, ui: &mut egui::Ui, g: &Value) {
    if let Some(key) = app.group_sel.clone() {
        let mut filled = None;
        if let Some(name) = key.strip_prefix("theme:") {
            match app.theme_members.get(&key) {
                Some(Some(v)) => filled = Some(v.clone()),
                Some(None) => {}
                None => {
                    app.theme_members.insert(key.clone(), None);
                    app.send(json!({"cmd": "theme_members", "theme": name}), Req::ThemeMembers(key.clone()));
                }
            }
        }
        let mem: &[Value] = filled.as_ref().unwrap_or(&g["members"][&key]).as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} — {} stocks", key.split_once(':').map(|x| x.1).unwrap_or(""), mem.len())).strong());
            if matches!(app.theme_members.get(&key), Some(None)) {
                ui.label(RichText::new("loading prices…").color(MUTED).small());
            }
            if ui.button("+ Watchlist (new list)").clicked() {
                let syms: Vec<String> = mem.iter().filter_map(|m| m[0].as_str().map(String::from)).collect();
                let name = key.split_once(':').map(|x| x.1).unwrap_or("Group").to_string();
                set_list(app, &name, syms);
                app.wl["current"] = json!(name);
                save_wl(app);
            }
        });
        let mut open = None;
        // Perf ビューでは選んだ期間のリターンで並べて表示
        let pi = (app.group_view == "perf").then_some(app.group_period);
        let plab = pi.and_then(|i| g["periods"][i].as_str()).unwrap_or("Chg").to_string();
        let ret = |m: &Value| match pi { Some(i) => m[5][i].as_f64(), None => m[3].as_f64() };
        let mut sorted: Vec<&Value> = mem.iter().collect();
        if pi.is_some() {
            sorted.sort_by(|a, b| ret(b).unwrap_or(f64::NEG_INFINITY).partial_cmp(&ret(a).unwrap_or(f64::NEG_INFINITY)).unwrap_or(std::cmp::Ordering::Equal));
        }
        egui::ScrollArea::vertical().id_salt("grpm").show(ui, |ui| {
            egui::Grid::new("grpmt").num_columns(5).striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
                for h in ["Symbol", "Name", "RS", "Close", &format!("{plab}%")] {
                    ui.label(RichText::new(h).color(MUTED).small());
                }
                ui.end_row();
                for m in sorted.iter().copied() {
                    let sym = m[0].as_str().unwrap_or("").to_string();
                    if ui.selectable_label(app.active_cfg().symbol == sym, RichText::new(&sym).strong()).clicked() {
                        open = Some(sym.clone());
                    }
                    ui.label(RichText::new(m[1].as_str().unwrap_or("")).small());
                    match m[2].as_f64() {
                        Some(rs) => ui.label(RichText::new(format!("{rs:.0}")).color(if rs >= 80.0 { UP } else { TEXT })),
                        None => ui.label(RichText::new("–").color(MUTED)).on_hover_text("Not in the Breadth universe"),
                    };
                    ui.label(m[4].as_f64().map(|v| format!("{v:.2}")).unwrap_or("–".into()));
                    match ret(m) {
                        Some(v) => ui.label(RichText::new(format!("{v:+.2}")).color(c(v >= 0.0))),
                        None => ui.label("–"),
                    };
                    ui.end_row();
                }
            });
        });
        if let Some(s) = open {
            let list: Vec<String> = sorted.iter().filter_map(|m| m[0].as_str().map(String::from)).collect();
            app.open_from(&s, list);
        }
    }
}

// DeepVue 風: 期間を選び、グループのリターン（構成銘柄の中央値）を高い順にゼロ中心の横棒で
const PERF_POS: Color32 = Color32::from_rgb(94, 120, 240);
const PERF_NEG: Color32 = Color32::from_rgb(240, 50, 150);

fn perf(app: &mut App, ui: &mut egui::Ui, g: &Value, lvl: &str) {
    let periods: Vec<String> = g["periods"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if periods.is_empty() {
        ui.label(RichText::new("No performance data (press Reload)").color(MUTED));
        return;
    }
    app.group_period = app.group_period.min(periods.len() - 1);
    ui.horizontal(|ui| {
        for (i, lab) in periods.iter().enumerate() {
            let sel = app.group_period == i;
            let t = RichText::new(lab).strong().color(if sel { PERF_POS } else { MUTED });
            if ui.selectable_label(sel, t).clicked() {
                app.group_period = i;
            }
        }
    });
    let pi = app.group_period;
    let mut rows: Vec<(&str, f64, i64, &str)> = g[lvl].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter()
        .filter_map(|r| Some((r["name"].as_str()?, r["perf"][pi].as_f64()?, r["n"].as_i64().unwrap_or(0), r["etf"].as_str().unwrap_or(""))))
        .collect();
    rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let vmax = rows.iter().map(|r| r.1.abs()).fold(0.0f64, f64::max).max(1e-9);
    let members_h = if app.group_sel.is_some() { 260.0 } else { 0.0 };
    let row_h = 22.0;
    let font = egui::FontId::proportional(13.0);
    let mut clicked = None;
    egui::ScrollArea::vertical().id_salt("grpperf").max_height((ui.available_height() - members_h - 18.0).max(120.0)).show(ui, |ui| {
        let w = ui.available_width();
        let name_w = (w * 0.42).max(110.0);
        let val_w = 64.0;
        let bar_w = (w - name_w - val_w - 12.0).max(40.0);
        for (name, v, n, etf) in &rows {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
            let key = format!("{lvl}:{name}");
            let sel = app.group_sel.as_deref() == Some(key.as_str());
            let p = ui.painter_at(rect);
            if sel || resp.hovered() {
                p.rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(255, 255, 255, if sel { 18 } else { 9 }));
            }
            let cy = rect.center().y;
            let nr = p.text(Pos2::new(rect.left() + 6.0, cy), egui::Align2::LEFT_CENTER, *name, font.clone(), TEXT);
            if !etf.is_empty() && nr.right() + 40.0 < rect.left() + name_w {
                p.text(Pos2::new(nr.right() + 5.0, cy + 1.0), egui::Align2::LEFT_CENTER, *etf, egui::FontId::proportional(10.0), MUTED);
            }
            // トラック（ゼロが中央）と棒
            let bx = rect.left() + name_w;
            let track = egui::Rect::from_min_max(Pos2::new(bx, cy - 6.0), Pos2::new(bx + bar_w, cy + 6.0));
            p.rect_filled(track, 2.0, hex("#22263a"));
            let mid = track.center().x;
            let len = ((v.abs() / vmax) as f32 * bar_w * 0.5).max(2.0);
            let col = if *v >= 0.0 { PERF_POS } else { PERF_NEG };
            let bar = if *v >= 0.0 {
                egui::Rect::from_min_max(Pos2::new(mid, track.top()), Pos2::new(mid + len, track.bottom()))
            } else {
                egui::Rect::from_min_max(Pos2::new(mid - len, track.top()), Pos2::new(mid, track.bottom()))
            };
            p.rect_filled(bar, 2.0, col);
            p.text(Pos2::new(rect.right() - 6.0, cy), egui::Align2::RIGHT_CENTER, format!("{v:+.2}%"), font.clone(), col);
            let tip = if etf.is_empty() { format!("{name}\n{n} stocks · median {} return", periods[pi]) }
                      else { format!("{name}\n{etf} ETF {} return · top {n} holdings", periods[pi]) };
            if resp.on_hover_text(tip).clicked() {
                clicked = Some(key);
            }
        }
    });
    let how = if lvl == "theme" { "ETF return" } else { "median return of each group's stocks" };
    ui.label(RichText::new(format!("{} results · {how}", rows.len())).color(MUTED).small());
    if let Some(key) = clicked {
        app.group_sel = if app.group_sel.as_deref() == Some(key.as_str()) { None } else { Some(key) };
    }
}

/// RRG: x = RS（強さ、50 が中央）、y = 1週間の変化（勢い）。5週分の軌跡
fn rrg(app: &mut App, ui: &mut egui::Ui, g: &Value, lvl: &str) {
    let empty = serde_json::Map::new();
    let data = g[format!("rrg_{lvl}")].as_object().unwrap_or(&empty);
    let h = (ui.available_height() - if app.group_sel.is_some() { 240.0 } else { 10.0 }).max(260.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, hex("#131722"));
    let (mut ymax, mut xmin, mut xmax) = (5.0f64, 30.0f64, 70.0f64);
    for pts in data.values() {
        for q in pts.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            ymax = ymax.max(q[1].as_f64().unwrap_or(0.0).abs());
            xmin = xmin.min(q[0].as_f64().unwrap_or(50.0));
            xmax = xmax.max(q[0].as_f64().unwrap_or(50.0));
        }
    }
    let dx = (50.0 - xmin).max(xmax - 50.0) + 3.0;
    let ym = ymax * 1.15;
    let pad = 18.0;
    let xp = |x: f64| rect.left() + pad + ((x - (50.0 - dx)) / (2.0 * dx)) as f32 * (rect.width() - 2.0 * pad);
    let yp = |y: f64| rect.bottom() - pad - ((y + ym) / (2.0 * ym)) as f32 * (rect.height() - 2.0 * pad);
    let (cx, cy) = (xp(50.0), yp(0.0));
    for (r, col, lab, al) in [
        (egui::Rect::from_min_max(Pos2::new(cx, rect.top()), Pos2::new(rect.right(), cy)), Color32::from_rgba_unmultiplied(76, 175, 80, 22), "Leading", egui::Align2::RIGHT_TOP),
        (egui::Rect::from_min_max(Pos2::new(cx, cy), rect.max), Color32::from_rgba_unmultiplied(255, 193, 7, 18), "Weakening", egui::Align2::RIGHT_BOTTOM),
        (egui::Rect::from_min_max(Pos2::new(rect.left(), cy), Pos2::new(cx, rect.bottom())), Color32::from_rgba_unmultiplied(244, 67, 54, 20), "Lagging", egui::Align2::LEFT_BOTTOM),
        (egui::Rect::from_min_max(rect.min, Pos2::new(cx, cy)), Color32::from_rgba_unmultiplied(41, 98, 255, 22), "Improving", egui::Align2::LEFT_TOP),
    ] {
        p.rect_filled(r, 0.0, col);
        let pos = match lab { "Leading" => r.right_top() + Vec2::new(-4.0, 4.0), "Weakening" => r.right_bottom() + Vec2::new(-4.0, -4.0),
                              "Lagging" => r.left_bottom() + Vec2::new(4.0, -4.0), _ => r.left_top() + Vec2::new(4.0, 4.0) };
        p.text(pos, al, lab, egui::FontId::proportional(12.0), MUTED);
    }
    p.line_segment([Pos2::new(cx, rect.top()), Pos2::new(cx, rect.bottom())], Stroke::new(1.0, MUTED));
    p.line_segment([Pos2::new(rect.left(), cy), Pos2::new(rect.right(), cy)], Stroke::new(1.0, MUTED));
    p.text(Pos2::new(rect.center().x, rect.bottom() - 2.0), egui::Align2::CENTER_BOTTOM, "RS (median rating) ->", egui::FontId::proportional(10.0), MUTED);
    p.text(Pos2::new(rect.left() + 2.0, rect.center().y), egui::Align2::LEFT_CENTER, "momentum (1w)", egui::FontId::proportional(10.0), MUTED);
    let palette = ["#2962ff", "#ff9800", "#4caf50", "#e040fb", "#00bcd4", "#f44336", "#ffeb3b", "#8bc34a", "#ff5722", "#9c27b0", "#03a9f4", "#cddc39"];
    let hover = resp.hover_pos();
    let mut best: Option<(f32, String)> = None;
    let mut names: Vec<&String> = data.keys().collect();
    names.sort();
    for (k, name) in names.iter().enumerate() {
        let pts: Vec<Pos2> = data[name.as_str()].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter()
            .map(|q| Pos2::new(xp(q[0].as_f64().unwrap_or(50.0)), yp(q[1].as_f64().unwrap_or(0.0)))).collect();
        if pts.is_empty() {
            continue;
        }
        let key = format!("{lvl}:{name}");
        let sel = app.group_sel.as_deref() == Some(key.as_str());
        let col = hex(palette[k % palette.len()]);
        let col = if app.group_sel.is_some() && !sel { Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 70) } else { col };
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts.clone(), Stroke::new(if sel { 2.5 } else { 1.3 }, col)));
        }
        for q in &pts[..pts.len() - 1] {
            p.circle_filled(*q, 2.0, col);
        }
        let head = *pts.last().unwrap();
        p.circle_filled(head, if sel { 5.5 } else { 4.0 }, col);
        if lvl == "sector" || sel || names.len() <= 25 {
            p.text(head + Vec2::new(6.0, 0.0), egui::Align2::LEFT_CENTER, name.as_str(), egui::FontId::proportional(10.5), col);
        }
        if let Some(h) = hover {
            let d = h.distance(head);
            if d < 14.0 && best.as_ref().map(|b| d < b.0).unwrap_or(true) {
                best = Some((d, (*name).clone()));
            }
        }
    }
    if let Some((_, name)) = &best {
        resp.clone().on_hover_text(name);
        if resp.clicked() {
            let key = format!("{lvl}:{name}");
            app.group_sel = if app.group_sel.as_deref() == Some(key.as_str()) { None } else { Some(key) };
        }
    }
}

// ---------------------------------------------------------------- Export
pub struct ExportState {
    pub open: bool,
    pub syms: Vec<(String, bool)>,
    pub add: String,
    pub tfs: Vec<(String, bool)>,
    pub from_on: bool,
    pub from: String,
    pub to_on: bool,
    pub to: String,
    pub tsv: bool,
    pub combined: bool,
    pub folder: String,
    pub index: String,
    pub members: Vec<[String; 3]>,
    pub members_how: String,
    pub member_checked: HashSet<String>,
    pub filter: String,
    pub busy: bool,
    pub result: String,
    pub inited: bool,
}

impl ExportState {
    pub fn new(folder: String) -> ExportState {
        let today = chrono::Local::now().date_naive();
        ExportState {
            open: false, syms: vec![], add: String::new(),
            tfs: TIMEFRAMES.iter().map(|t| (t.to_string(), *t == "1D")).collect(),
            from_on: false, from: (today - chrono::Duration::days(365 * 5)).format("%Y-%m-%d").to_string(), to_on: false,
            to: today.format("%Y-%m-%d").to_string(), tsv: false, combined: false, folder, index: "—".into(), members: vec![],
            members_how: String::new(), member_checked: HashSet::new(), filter: String::new(), busy: false, result: String::new(),
            inited: false,
        }
    }
}

fn export_window(app: &mut App, ctx: &egui::Context) {
    if !app.export.inited {
        app.export.inited = true;
        let mut seen = HashSet::new();
        let mut v = vec![];
        let charts: Vec<String> = (0..app.n_layout()).map(|i| app.panels[i].cfg.symbol.clone()).collect();
        for s in &charts {
            if seen.insert(s.clone()) {
                v.push((s.clone(), true));
            }
        }
        let mut all: Vec<String> = current_list(&app.wl);
        if let Some(o) = app.wl.get("lists").and_then(|l| l.as_object()) {
            for l in o.values() {
                all.extend(l.as_array().cloned().unwrap_or_default().iter().filter_map(|x| x.as_str().map(String::from)));
            }
        }
        for s in all {
            if seen.insert(s.clone()) {
                v.push((s, false));
            }
        }
        app.export.syms = v;
    }
    let mut open = app.export.open;
    egui::Window::new("Export price data").open(&mut open).default_size([900.0, 600.0]).default_pos([200.0, 80.0]).show(ctx, |ui| {
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label("Symbols (click an index / index ETF such as SPY, QQQ, DIA, ^IXIC to list its members ->)");
            let mut clicked = None;
            egui::ScrollArea::vertical().id_salt("exsyms").max_height(300.0).show(ui, |ui| {
                for (s, on) in app.export.syms.iter_mut() {
                    ui.horizontal(|ui| {
                        ui.checkbox(on, "");
                        if ui.selectable_label(false, s.as_str()).clicked() {
                            clicked = Some(s.clone());
                        }
                    });
                }
            });
            if let Some(s) = clicked {
                app.send(json!({"cmd": "index_for", "symbol": s}), Req::IndexFor);
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut app.export.add).hint_text("Add: QQQ, SPY, 7203.T").desired_width(160.0));
                if ui.button("Add").clicked() {
                    for s in app.export.add.split(|c: char| c == ',' || c.is_whitespace()) {
                        let s = s.trim().to_uppercase();
                        if s.is_empty() {
                            continue;
                        }
                        match app.export.syms.iter_mut().find(|x| x.0 == s) {
                            Some(x) => x.1 = true,
                            None => app.export.syms.insert(0, (s, true)),
                        }
                    }
                    app.export.add.clear();
                }
                if ui.button("All").clicked() {
                    app.export.syms.iter_mut().for_each(|x| x.1 = true);
                }
                if ui.button("None").clicked() {
                    app.export.syms.iter_mut().for_each(|x| x.1 = false);
                }
            });
            ui.label("Timeframes:");
            ui.horizontal_wrapped(|ui| {
                for (t, on) in app.export.tfs.iter_mut() {
                    ui.checkbox(on, t.as_str());
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut app.export.from_on, "From");
                ui.add(egui::TextEdit::singleline(&mut app.export.from).desired_width(90.0));
                ui.checkbox(&mut app.export.to_on, "To");
                ui.add(egui::TextEdit::singleline(&mut app.export.to).desired_width(90.0));
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut app.export.tsv, false, "CSV");
                ui.radio_value(&mut app.export.tsv, true, "TSV");
                ui.separator();
                ui.radio_value(&mut app.export.combined, false, "One file per symbol × timeframe");
                ui.radio_value(&mut app.export.combined, true, "One combined file");
            });
            ui.horizontal(|ui| {
                ui.label("Folder");
                ui.add(egui::TextEdit::singleline(&mut app.export.folder).desired_width(260.0));
            });
            ui.label(RichText::new("Prices are split/dividend-adjusted (same as the chart). Only new bars are downloaded.").color(MUTED).small());
            ui.horizontal(|ui| {
                let syms: Vec<String> = {
                    let mut v: Vec<String> = app.export.syms.iter().filter(|x| x.1).map(|x| x.0.clone()).collect();
                    let mut m: Vec<String> = app.export.member_checked.iter().filter(|s| !v.contains(s)).cloned().collect();
                    m.sort();
                    v.extend(m);
                    v
                };
                let tfs: Vec<String> = app.export.tfs.iter().filter(|x| x.1).map(|x| x.0.clone()).collect();
                if ui.add_enabled(!app.export.busy && !syms.is_empty() && !tfs.is_empty(), egui::Button::new(format!("Export {} × {}", syms.len(), tfs.len()))).clicked() {
                    app.export.busy = true;
                    app.export.result = "Exporting…".into();
                    app.s.export_folder = app.export.folder.clone();
                    let e = &app.export;
                    let v = json!({"cmd": "export", "symbols": syms, "tfs": tfs, "folder": e.folder, "combined": e.combined,
                                   "sep": if e.tsv { "tab" } else { "comma" },
                                   "start": if e.from_on { Value::from(e.from.clone()) } else { Value::Null },
                                   "end": if e.to_on { Value::from(e.to.clone()) } else { Value::Null }});
                    app.send(v, Req::Export);
                }
            });
            ui.label(RichText::new(&app.export.result).color(MUTED).small());

            // ---- 構成銘柄
            let ui = &mut cols[1];
            let mut idx = app.export.index.clone();
            ui.horizontal(|ui| {
                ui.label("Index members:");
                egui::ComboBox::from_id_salt("exidx").selected_text(&idx).show_ui(ui, |ui| {
                    for n in ["—", "S&P 500", "Nasdaq-100", "Dow 30", "NASDAQ (all listed)", "NYSE (all listed)"] {
                        ui.selectable_value(&mut idx, n.to_string(), n);
                    }
                });
                if ui.small_button("Reload").on_hover_text("Re-download the member list (cached 7 days)").clicked() {
                    app.request_members(true);
                }
            });
            if idx != app.export.index {
                app.export.index = idx;
                app.request_members(false);
            }
            ui.add(egui::TextEdit::singleline(&mut app.export.filter).hint_text("Filter: symbol / name / sector"));
            let q = app.export.filter.to_lowercase();
            let shown: Vec<usize> = (0..app.export.members.len())
                .filter(|&i| q.is_empty() || app.export.members[i].iter().any(|x| x.to_lowercase().contains(&q))).collect();
            ui.horizontal(|ui| {
                if ui.button("Check all shown").clicked() {
                    for &i in &shown {
                        app.export.member_checked.insert(app.export.members[i][0].clone());
                    }
                }
                if ui.button("Uncheck shown").clicked() {
                    for &i in &shown {
                        app.export.member_checked.remove(&app.export.members[i][0]);
                    }
                }
                ui.label(RichText::new(format!("{} members ({} shown) · {} checked {}", app.export.members.len(), shown.len(),
                                               app.export.member_checked.len(), app.export.members_how)).color(MUTED).small());
            });
            egui::ScrollArea::vertical().id_salt("exmem").show_rows(ui, 20.0, shown.len(), |ui, range| {
                for &i in &shown[range] {
                    let m = app.export.members[i].clone();
                    ui.horizontal(|ui| {
                        let mut on = app.export.member_checked.contains(&m[0]);
                        if ui.checkbox(&mut on, RichText::new(&m[0]).strong()).changed() {
                            if on { app.export.member_checked.insert(m[0].clone()); } else { app.export.member_checked.remove(&m[0]); }
                        }
                        ui.label(RichText::new(&m[1]).small());
                        ui.label(RichText::new(&m[2]).color(MUTED).small());
                    });
                }
            });
        });
    });
    app.export.open = open;
}

// ---------------------------------------------------------------- 設定ウィンドウ
fn settings_window(app: &mut App, ctx: &egui::Context) {
    let mut open = app.settings_open;
    let a = app.s.active;
    let title = format!("Indicators — chart {}: {} · {}", a + 1, app.panels[a].cfg.symbol, app.panels[a].cfg.tf);
    egui::Window::new("Settings").id(egui::Id::unique("settings_win")).open(&mut open).default_size([520.0, 560.0]).default_pos([260.0, 90.0]).show(ctx, |ui| {
        ui.label(RichText::new(title).color(Color32::from_rgb(0x29, 0x62, 0xff)));
        ui.horizontal(|ui| {
            for t in ["Overlays", "Panes", "Breadth", "NAAIM", "Risk", "Appearance"] {
                if ui.selectable_label(app.settings_tab == t, t).clicked() {
                    app.settings_tab = t.into();
                    if t == "Breadth" {
                        app.send(json!({"cmd": "get_config"}), Req::Config);
                    }
                }
            }
        });
        ui.separator();
        let before = serde_json::to_value(&app.panels[a].cfg.ind).unwrap_or(Value::Null);
        let before_srv = crate::ind::server_part(&app.panels[a].cfg.ind);
        match app.settings_tab.as_str() {
            "Overlays" => overlays_tab(&mut app.panels[a].cfg.ind, ui),
            "Panes" => panes_tab(&mut app.panels[a].cfg.ind, ui),
            "Breadth" => breadth_tab(app, ui),
            "NAAIM" => naaim_tab(app, ui),
            "Risk" => risk_tab(app, ui),
            _ => appearance_tab(app, ui),
        }
        let after = serde_json::to_value(&app.panels[a].cfg.ind).unwrap_or(Value::Null);
        if before != after {
            // 自前で計算する指標だけの変更なら、サーバーに問い合わせずにその場で作り直す
            if crate::ind::server_part(&app.panels[a].cfg.ind) != before_srv {
                app.load(a, true);
            } else {
                app.rebuild_local(a);
            }
            app.save_settings();
        }
        if matches!(app.settings_tab.as_str(), "Overlays" | "Panes") && app.n_layout() > 1 {
            ui.separator();
            if ui.button("Copy Overlays/Panes to all charts").clicked() {
                let ind = app.panels[a].cfg.ind.clone();
                for i in 0..app.n_layout() {
                    if i != a {
                        let (h, hid) = (app.panels[i].cfg.ind.heights.clone(), app.panels[i].cfg.ind.hidden.clone());
                        app.panels[i].cfg.ind = IndCfg { heights: h, hidden: hid, ..ind.clone() };
                        app.load(i, true);
                    }
                }
                app.save_settings();
            }
        }
    });
    app.settings_open = open;
}

fn overlays_tab(ind: &mut IndCfg, ui: &mut egui::Ui) {
    egui::Grid::new("ov").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.checkbox(&mut ind.ema_on, "EMA");
        ui.add(egui::TextEdit::singleline(&mut ind.ema).hint_text("e.g. 10,21").desired_width(120.0));
        ui.end_row();
        ui.checkbox(&mut ind.sma_on, "SMA");
        ui.add(egui::TextEdit::singleline(&mut ind.sma).hint_text("e.g. 50,200").desired_width(120.0));
        ui.end_row();
        ui.checkbox(&mut ind.bb, "Bollinger Bands");
        ui.add(egui::TextEdit::singleline(&mut ind.bb_params).hint_text("length, k").desired_width(120.0));
        ui.end_row();
        ui.checkbox(&mut ind.kc, "Keltner Channels");
        ui.add(egui::TextEdit::singleline(&mut ind.kc_params).hint_text("length, k, ATR length").desired_width(120.0))
            .on_hover_text("EMA(length) ± k × ATR(ATR length). TradingView default: 20, 2, 10");
        ui.end_row();
        ui.checkbox(&mut ind.vwap, "VWAP");
        egui::ComboBox::from_id_salt("vwapa").selected_text(&ind.vwap_anchor).show_ui(ui, |ui| {
            for x in ["Session", "Week", "Month", "Quarter", "Year"] {
                ui.selectable_value(&mut ind.vwap_anchor, x.to_string(), x);
            }
        });
        ui.end_row();
    });
    ui.label(RichText::new("Anchored VWAP: use the AVWAP drawing tool. Click legend items on the chart to show/hide lines.").color(MUTED).small());
}

fn chk(ind: &mut IndCfg, ui: &mut egui::Ui, k: &str, name: &str, def: bool) {
    let mut v = *ind.show.get(k).unwrap_or(&def);
    if ui.checkbox(&mut v, name).changed() {
        ind.show.insert(k.into(), v);
    }
}

fn panes_tab(ind: &mut IndCfg, ui: &mut egui::Ui) {
    egui::Grid::new("pn").num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
        chk(ind, ui, "volume", "Volume", true);
        ui.end_row();
        chk(ind, ui, "dvol", "Dollar Volume (Close × Volume)", false);
        ui.end_row();
        chk(ind, ui, "rsi", "RSI", false);
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut ind.rsi_len).range(1..=500).prefix("len "));
            ui.add(egui::DragValue::new(&mut ind.rsi_ob).range(50.0..=100.0).speed(1.0).prefix("OB "));
            ui.add(egui::DragValue::new(&mut ind.rsi_os).range(0.0..=50.0).speed(1.0).prefix("OS "));
        });
        ui.end_row();
        chk(ind, ui, "vpmacd", "VP-MACD (buy: λ × Signal cross)", false);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("vpmf").selected_text(&ind.vpm_formula).width(90.0).show_ui(ui, |ui| {
                for f in ["Optimized", "Paper"] {
                    ui.selectable_value(&mut ind.vpm_formula, f.to_string(), f);
                }
            });
            if ind.vpm_formula == "Paper" {
                ui.add(egui::DragValue::new(&mut ind.vpm_n).range(1..=250).prefix("N "));
                ui.add(egui::DragValue::new(&mut ind.vpm_std).range(2..=250).prefix("σ "));
            }
            ui.add(egui::DragValue::new(&mut ind.vpm_lambda).range(0.5..=1.0).speed(0.01).fixed_decimals(2).prefix("λ "));
        });
        ui.end_row();
        chk(ind, ui, "rs", "Relative Strength", true);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("rsm").selected_text(&ind.rs_mode).show_ui(ui, |ui| {
                for x in ["RS Rating", "RS Line", "Mansfield"] {
                    ui.selectable_value(&mut ind.rs_mode, x.to_string(), x);
                }
            });
            if ind.rs_mode != "RS Rating" {
                ui.label("vs");
                ui.add(egui::TextEdit::singleline(&mut ind.bench).desired_width(60.0));
            }
        });
        ui.end_row();
        chk(ind, ui, "atr", "ATR", false);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("atrm").selected_text(&ind.atr_mode).show_ui(ui, |ui| {
                for x in ["ATR% multiple", "ATR"] {
                    ui.selectable_value(&mut ind.atr_mode, x.to_string(), x);
                }
            });
            ui.add(egui::DragValue::new(&mut ind.atr_len).range(1..=500).prefix("len "));
        });
        ui.end_row();
        chk(ind, ui, "dev", "MA Deviation (%)", false);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("devt").selected_text(&ind.dev_type).show_ui(ui, |ui| {
                for x in ["SMA", "EMA"] {
                    ui.selectable_value(&mut ind.dev_type, x.to_string(), x);
                }
            });
            ui.add(egui::DragValue::new(&mut ind.dev_len).range(2..=500).prefix("len "));
            ui.add(egui::DragValue::new(&mut ind.dev_std).range(1..=5).prefix("σ ")).on_hover_text(
                "Number of standard deviations. The band uses the mean / stdev of the deviation over len × σ bars");
        });
        ui.end_row();
        chk(ind, ui, "ad", "A/D Line", true);
        ui.end_row();
        chk(ind, ui, "nhnl", "Net New Highs/Lows", true);
        ui.horizontal(|ui| {
            ui.checkbox(&mut ind.nhnl_split, "highs/lows split");
            ui.checkbox(&mut ind.nhnl_bg, "3-day color band");
        });
        ui.end_row();
        chk(ind, ui, "nfci", "NFCI", true);
        ui.end_row();
    });
    ui.label(RichText::new("Price chart extras").color(MUTED));
    egui::Grid::new("px").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        chk(ind, ui, "stats", "ADR% · distance from 52w high / low (legend)", true);
        chk(ind, ui, "vmarks", "Pocket pivots (blue triangle) · volume dry-up (orange dot)", true);
        ui.end_row();
        chk(ind, ui, "patterns", "VCP pullbacks · 3 Weeks Tight · inside bars (1D / 1W)", true);
        chk(ind, ui, "earn", "Earnings dates (E) · EPS / sales growth", true);
        ui.end_row();
        chk(ind, ui, "er_avwap", "AVWAP from the last earnings date", false);
        chk(ind, ui, "udvr", "Up/Down Volume ratio (50) pane", false);
        ui.end_row();
        chk(ind, ui, "pe", "P/E pane (TTM · hindsight forward · forward, saved daily)", false);
        ui.end_row();
    });
    ui.label(RichText::new("More breadth").color(MUTED));
    for (k, n) in [("pctma", "% of stocks above 20 / 40 / 50 / 200 MA"), ("udv", "Up / Down volume (whole market)"),
                   ("zbt", "Zweig Breadth Thrust"), ("vix", "VIX (and VIX3M)"), ("pcr", "Put/Call ratio (SPY, QQQ — saved daily)"),("mco", "McClellan Oscillator"), ("mcs", "McClellan Summation Index"), ("cumnhnl", "Cumulative Net New Highs−Lows"),
                   ("b4", "4% Breadth (up / down)"), ("b4r", "4% Breadth ratio (5 & 10 days)"), ("dd", "Distribution Days (NASDAQ, SPY, QQQ)"),
                   ("naaim", "NAAIM Exposure Index"), ("lh", "Leader Health (RS top 20% vs whole market)"),
                   ("fd", "Fear × Damage (VIX percentile vs % above 50MA)"), ("cap", "Capitulation → Thrust (VIX term · breadth · volume)")] {
        chk(ind, ui, k, n, false);
    }
}

fn breadth_tab(app: &mut App, ui: &mut egui::Ui) {
    if app.bcfg.is_null() {
        ui.label("Loading…");
        return;
    }
    let mut b = app.bcfg.clone();
    let before = b.clone();
    ui.label(RichText::new("Shared with the Python version (~/.config/kabuview/settings.json)").color(MUTED).small());
    ui.horizontal(|ui| {
        ui.label("Exchanges:");
        let mut ex: Vec<String> = b["exchanges"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        for e in ["NASDAQ", "NYSE", "AMEX", "CUSTOM"] {
            let mut on = ex.iter().any(|x| x == e);
            if ui.checkbox(&mut on, e).changed() {
                if on { ex.push(e.into()) } else { ex.retain(|x| x != e) }
            }
        }
        b["exchanges"] = json!(ex);
    });
    egui::Grid::new("bf").num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
        let mut stall = b["dd_stall"].as_bool().unwrap_or(true);
        let f = &mut b["nh_filters"];
        if !f.is_object() {
            *f = json!({});
        }
        let mut mp = f["min_price"].as_f64().unwrap_or(2.0);
        let mut dv = f["min_dollar_vol"].as_f64().unwrap_or(10000.0);
        let mut spac = f["excl_spac"].as_bool().unwrap_or(true);
        let mut ties = f["ties"].as_bool().unwrap_or(true);
        let mut adf = f["ad_filter"].as_bool().unwrap_or(true);
        ui.label("Min price ($)");
        ui.add(egui::DragValue::new(&mut mp).range(0.0..=1000.0).speed(0.1));
        ui.end_row();
        ui.label("Min $ volume");
        ui.add(egui::DragValue::new(&mut dv).range(0.0..=1e9).speed(1000.0));
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut spac, "Exclude SPACs");
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut ties, "Count ties as new highs/lows");
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut adf, "Apply price / $ volume filters to A/D line");
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut stall, "Count stalling days as distribution days").on_hover_text(
            "Up < 0.4% on higher volume, closing in the lower half of the range, within 3% of the 25-day high");
        ui.end_row();
        *f = json!({"min_price": mp, "min_dollar_vol": dv, "excl_spac": spac, "ties": ties, "ad_filter": adf});
        b["dd_stall"] = json!(stall);
        let mut per = b["nhnl_period"].as_str().unwrap_or("52 WEEKS").to_string();
        ui.label("NH−NL period");
        egui::ComboBox::from_id_salt("per").selected_text(&per).show_ui(ui, |ui| {
            for x in ["1 MONTH", "3 MONTHS", "6 MONTHS", "52 WEEKS"] {
                ui.selectable_value(&mut per, x.to_string(), x);
            }
        });
        b["nhnl_period"] = json!(per);
        ui.end_row();
        let mut st = b["nhnl_streak"].as_u64().unwrap_or(3);
        ui.label("Color band streak (days)");
        ui.add(egui::DragValue::new(&mut st).range(1..=20));
        b["nhnl_streak"] = json!(st);
        ui.end_row();
        let mut yrs = b["breadth_years"].as_u64().unwrap_or(3);
        ui.label("Years of history");
        egui::ComboBox::from_id_salt("yrs").selected_text(yrs.to_string()).show_ui(ui, |ui| {
            for y in [3u64, 5, 10, 15, 20] {
                ui.selectable_value(&mut yrs, y, y.to_string());
            }
        });
        b["breadth_years"] = json!(yrs);
        ui.end_row();
        let mut key = b["fred_api_key"].as_str().unwrap_or("").to_string();
        ui.label("FRED API key (optional)");
        ui.add(egui::TextEdit::singleline(&mut key).password(true).desired_width(180.0));
        b["fred_api_key"] = json!(key);
        ui.end_row();
        let mut mail = b["sec_email"].as_str().unwrap_or("").to_string();
        ui.label("SEC contact e-mail").on_hover_text("SEC EDGAR asks API users to identify themselves in the User-Agent. \
            Used only in requests to sec.gov for earnings / sales data.");
        ui.add(egui::TextEdit::singleline(&mut mail).hint_text("you@example.com").desired_width(180.0));
        b["sec_email"] = json!(mail);
        ui.end_row();
    });
    if b != before {
        app.bcfg = b.clone();
    }
    ui.horizontal(|ui| {
        if ui.button("Apply").clicked() {
            app.send(json!({"cmd": "set_config", "values": app.bcfg}), Req::Other);
            app.load_all(true);
            app.last_market = Instant::now() - Duration::from_secs(3600);
            app.set_status("Breadth settings applied (re-loading if exchanges / years changed)".into(), false);
        }
        if ui.button("Update now").on_hover_text("Breadth updates automatically once per day after the US close. This fetches new bars right now.").clicked() {
            app.send(json!({"cmd": "breadth", "mode": "update"}), Req::Other);
        }
        if ui.button("Re-download all").on_hover_text("Download the full history again (slow)").clicked() {
            app.send(json!({"cmd": "breadth", "mode": "full"}), Req::Other);
        }
    });
}

fn naaim_tab(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new("NAAIM publishes on Thursdays (exposure at Wednesday's close). Re-entering a date overwrites it.").color(MUTED).small());
    ui.horizontal(|ui| {
        ui.label("Week (Wed)");
        ui.add(egui::TextEdit::singleline(&mut app.naaim_date).desired_width(90.0));
        ui.add(egui::DragValue::new(&mut app.naaim_val).range(-200.0..=200.0).speed(0.1));
        if ui.button("Save week").clicked() && parse_t(&app.naaim_date).is_some() {
            let v = json!({"cmd": "naaim_upsert", "date": app.naaim_date, "value": app.naaim_val});
            app.send(v, Req::Naaim);
            app.naaim_date.clear();
        }
    });
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut app.naaim_search).hint_text("Search: 2020 / 2020-03 / 2020-03-18").desired_width(220.0));
        ui.checkbox(&mut app.naaim_all, "Show all");
    });
    let d = &app.naaim;
    let dates: Vec<String> = d["dates"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let vals: Vec<f64> = d["values"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect()).unwrap_or_default();
    let chg: Vec<Option<f64>> = d["chg"].as_array().map(|a| a.iter().map(|x| x.as_f64()).collect()).unwrap_or_default();
    let n = dates.len();
    let q = app.naaim_search.trim().replace('/', "-");
    let mut target = None;
    let idx: Vec<usize> = if !q.is_empty() {
        if let Some(t) = parse_t(&q) {
            let k = (0..n).min_by_key(|&i| (parse_t(&dates[i]).unwrap_or(0.0) - t).abs() as i64).unwrap_or(0);
            target = Some(k);
            (k.saturating_sub(8)..(k + 9).min(n)).rev().collect()
        } else {
            (0..n).rev().filter(|&i| dates[i].starts_with(&q)).collect()
        }
    } else if app.naaim_all {
        (0..n).rev().collect()
    } else {
        (0..n).rev().take(60).collect()
    };
    ui.label(RichText::new(format!("{} / {}", idx.len(), n)).color(MUTED).small());
    let mut pick = None;
    egui::ScrollArea::vertical().id_salt("naaimtbl").max_height(300.0).show_rows(ui, 20.0, idx.len(), |ui, range| {
        for &i in &idx[range] {
            ui.horizontal(|ui| {
                let sel = app.naaim_sel.contains(&dates[i]) || target == Some(i);
                let wd = chrono::NaiveDate::parse_from_str(&dates[i], "%Y-%m-%d").map(|d| d.format("%a").to_string()).unwrap_or_default();
                let r = ui.selectable_label(sel, format!("{} {}", dates[i], wd));
                if r.clicked() {
                    if !app.naaim_sel.remove(&dates[i]) {
                        app.naaim_sel.insert(dates[i].clone());
                    }
                }
                if r.double_clicked() {
                    pick = Some(i);
                }
                ui.label(format!("{:>8.2}", vals[i]));
                if let Some(Some(cv)) = chg.get(i) {
                    ui.label(RichText::new(format!("{cv:+.2}")).color(c(*cv >= 0.0)));
                }
            });
        }
    });
    if let Some(i) = pick {
        app.naaim_date = dates[i].clone();
        app.naaim_val = vals[i];
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(!app.naaim_sel.is_empty(), egui::Button::new(format!("Delete selected ({})", app.naaim_sel.len()))).clicked() {
            let ds: Vec<String> = app.naaim_sel.drain().collect();
            app.send(json!({"cmd": "naaim_delete", "dates": ds}), Req::Naaim);
        }
    });
    ui.collapsing("Import / paste", |ui| {
        ui.label(RichText::new("Rows like “July 29, 2026  79.70” or “2026-07-29,79.70”").color(MUTED).small());
        ui.add(egui::TextEdit::multiline(&mut app.naaim_import).desired_rows(4));
        if ui.button("Import").clicked() {
            let v = json!({"cmd": "naaim_import", "text": app.naaim_import});
            app.send(v, Req::Naaim);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Export CSV");
        ui.add(egui::TextEdit::singleline(&mut app.naaim_export).desired_width(260.0));
        if ui.button("Export").on_hover_text("All weeks with S&P 500, NASDAQ, Dow, QQQ closes (.tsv/.txt = tab-separated)").clicked() {
            let v = json!({"cmd": "naaim_export", "path": app.naaim_export});
            app.send(v, Req::Info);
            app.set_status("Exporting NAAIM…".into(), false);
        }
    });
}

fn risk_tab(app: &mut App, ui: &mut egui::Ui) {
    let (a0, r0) = (app.s.account, app.s.risk_pct);
    egui::Grid::new("risk").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("Account size ($)");
        ui.add(egui::DragValue::new(&mut app.s.account).range(0.0..=1e10).speed(1000.0));
        ui.end_row();
        ui.label("Risk per trade (%)");
        ui.add(egui::DragValue::new(&mut app.s.risk_pct).range(0.01..=100.0).speed(0.05).max_decimals(2));
        ui.end_row();
        ui.label("= $ at risk");
        ui.label(format!("{:.0}", app.s.account * app.s.risk_pct / 100.0));
        ui.end_row();
    });
    ui.label(RichText::new("Risk tool (drawing bar): click the entry price, then the stop. Shows shares = $ risk ÷ (entry − stop), \
        position size, % of account, stop distance in % and ATR, and 1R / 2R / 3R targets. Drag the handles to adjust.").color(MUTED).small());
    if (a0, r0) != (app.s.account, app.s.risk_pct) {
        app.apply_look();
        app.save_settings();
    }
}

fn appearance_tab(app: &mut App, ui: &mut egui::Ui) {
    let mut bg = hex(&app.s.bg);
    let mut grid = hex(&app.s.grid);
    let mut changed = false;
    egui::Grid::new("ap").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("Background");
        changed |= ui.color_edit_button_srgba(&mut bg).changed();
        ui.end_row();
        ui.label("Grid");
        changed |= ui.color_edit_button_srgba(&mut grid).changed();
        ui.end_row();
        ui.label("Presets");
        ui.horizontal(|ui| {
            for (n, b, g) in [("Dark", "#131722", "#1c2030"), ("Black", "#000000", "#151515"), ("Navy", "#0b1a33", "#16294a"), ("Dark gray", "#1e1e1e", "#2a2a2a")] {
                if ui.button(n).clicked() {
                    bg = hex(b);
                    grid = hex(g);
                    changed = true;
                }
            }
        });
        ui.end_row();
        ui.label("Watermark");
        changed |= ui.checkbox(&mut app.s.watermark, "Show symbol watermark behind the chart").changed();
        ui.end_row();
    });
    if changed {
        app.s.bg = to_hex(bg);
        app.s.grid = to_hex(grid);
        app.apply_look();
        app.save_settings();
    }
}

// ---------------------------------------------------------------- 描画ダイアログ・ウィンドウ一式
pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if app.settings_open {
        settings_window(app, ctx);
    }
    if app.export.open {
        export_window(app, ctx);
    }
    if let Some((pi, d, pos, mut text)) = app.text_dialog.take() {
        let mut keep = true;
        egui::Window::new(if d.is_some() { "Edit text" } else { "Add text" }).collapsible(false).anchor(egui::Align2::CENTER_CENTER, [0.0, -100.0]).min_width(320.0).show(ctx, |ui| {
            let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(3));
            r.request_focus();
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    let ch = &mut app.panels[pi].chart;
                    match d {
                        Some(k) if text.trim().is_empty() => {
                            if k < ch.drawings.len() {
                                ch.drawings.remove(k);
                            }
                        }
                        Some(k) => {
                            if let Some(x) = ch.drawings.get_mut(k) {
                                x.text = text.clone();
                            }
                        }
                        None if !text.trim().is_empty() => {
                            let mut dr = Drawing::new("text", vec![[pos.0, pos.1]]);
                            dr.text = text.clone();
                            dr.pane = ch.text_pane.clone();
                            ch.drawings.push(dr);
                        }
                        None => {}
                    }
                    ch.drawings_changed = true;
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
        if keep {
            app.text_dialog = Some((pi, d, pos, text));
        }
    }
    if let Some((pi, d, mut fields, mut text)) = app.edit_dialog.take() {
        let mut keep = true;
        let kind = app.panels[pi].chart.drawings.get(d).map(|x| x.kind.clone()).unwrap_or_default();
        egui::Window::new(format!("Edit {kind}")).collapsible(false).anchor(egui::Align2::CENTER_CENTER, [0.0, -100.0]).min_width(380.0).show(ctx, |ui| {
            egui::Grid::new("edc").num_columns(3).show(ui, |ui| {
                for (k, (t, y)) in fields.iter_mut().enumerate() {
                    ui.label(format!("Point {}", k + 1));
                    if !t.is_empty() {
                        ui.add(egui::TextEdit::singleline(t).desired_width(130.0));
                    } else {
                        ui.label("");
                    }
                    if y.is_finite() {
                        ui.add(egui::DragValue::new(y).speed(0.01).max_decimals(4));
                    }
                    ui.end_row();
                }
            });
            if kind == "text" {
                ui.add(egui::TextEdit::multiline(&mut text).desired_rows(2));
            }
            ui.label(RichText::new("Date: YYYY-MM-DD (intraday: YYYY-MM-DD HH:MM)").color(MUTED).small());
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    let ch = &mut app.panels[pi].chart;
                    let bars = ch.bars.clone();
                    if let Some(x) = ch.drawings.get_mut(d) {
                        for (q, (t, y)) in x.p.iter_mut().zip(fields.iter()) {
                            if let Some(tt) = parse_t(t) {
                                q[0] = tt;
                            }
                            if q[1].is_finite() {
                                q[1] = *y;
                            }
                        }
                        if kind == "text" {
                            x.text = text.clone();
                        }
                        crate::drawings::snap(&bars, x);
                    }
                    ch.drawings_changed = true;
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
        if keep {
            app.edit_dialog = Some((pi, d, fields, text));
        }
    }
}
