//! KabuView の重い計算（C ABI。Python からは ctypes で呼ぶ）
//! 2次元配列は (行 = 日付, 列 = 銘柄)。ストライド（要素単位）を受け取るので C 順・F 順どちらもコピー不要。
//! NaN は欠損として pandas の rolling(window, min_periods) と同じ扱い。
use rayon::prelude::*;

#[derive(Clone, Copy)]
struct Ptr<T>(*mut T);
unsafe impl<T> Send for Ptr<T> {}
unsafe impl<T> Sync for Ptr<T> {}

/// ローリング平均（Kahan 加算）
#[no_mangle]
pub unsafe extern "C" fn mv_rolling_mean(src: *const f64, rows: usize, cols: usize, rs: isize, cs: isize,
                                         window: usize, min_periods: usize,
                                         out: *mut f64, ors: isize, ocs: isize) {
    let s = Ptr(src as *mut f64);
    let o = Ptr(out);
    let w = window.max(1);
    let mp = min_periods.max(1);
    (0..cols).into_par_iter().for_each(move |c| {
        let (s, o) = (s, o);
        let at = |r: usize| *s.0.offset(r as isize * rs + c as isize * cs);
        let (mut sum, mut comp, mut cnt) = (0.0f64, 0.0f64, 0usize);
        for r in 0..rows {
            let v = at(r);
            if !v.is_nan() {
                let y = v - comp; let t = sum + y; comp = (t - sum) - y; sum = t; cnt += 1;
            }
            if r >= w {
                let u = at(r - w);
                if !u.is_nan() {
                    let y = -u - comp; let t = sum + y; comp = (t - sum) - y; sum = t; cnt -= 1;
                }
            }
            *o.0.offset(r as isize * ors + c as isize * ocs) =
                if cnt >= mp { sum / cnt as f64 } else { f64::NAN };
        }
    });
}

/// ローリング最大（is_max=1）/ 最小（0）。単調キュー（固定配列）で O(rows)
#[no_mangle]
pub unsafe extern "C" fn mv_rolling_extreme(src: *const f64, rows: usize, cols: usize, rs: isize, cs: isize,
                                            window: usize, min_periods: usize, is_max: i32,
                                            out: *mut f64, ors: isize, ocs: isize) {
    let s = Ptr(src as *mut f64);
    let o = Ptr(out);
    let w = window.max(1);
    let mp = min_periods.max(1);
    let sign = if is_max != 0 { 1.0f64 } else { -1.0f64 };   // 最小は符号反転して最大として扱う
    (0..cols).into_par_iter().for_each_init(
        || (vec![0f64; rows], vec![0usize; rows]),
        move |(col, q), c| {
            let (s, o) = (s, o);
            for r in 0..rows {
                col[r] = *s.0.offset(r as isize * rs + c as isize * cs) * sign;
            }
            let (mut head, mut tail) = (0usize, 0usize);
            let mut cnt = 0usize;
            for r in 0..rows {
                if r >= w && !col[r - w].is_nan() { cnt -= 1; }
                if head < tail && q[head] + w <= r { head += 1; }
                let v = col[r];
                if !v.is_nan() {
                    cnt += 1;
                    while tail > head && col[q[tail - 1]] <= v { tail -= 1; }
                    q[tail] = r;
                    tail += 1;
                }
                *o.0.offset(r as isize * ors + c as isize * ocs) =
                    if cnt >= mp && head < tail { col[q[head]] * sign } else { f64::NAN };
            }
        });
}

/// 行ごとに (a & b) の個数（bool = u8、C 順）。b が null なら a だけ
#[no_mangle]
pub unsafe extern "C" fn mv_and_count(a: *const u8, b: *const u8, rows: usize, cols: usize, out: *mut i64) {
    let a = std::slice::from_raw_parts(a, rows * cols);
    let bb = if b.is_null() { None } else { Some(std::slice::from_raw_parts(b, rows * cols)) };
    let o = std::slice::from_raw_parts_mut(out, rows);
    o.par_iter_mut().enumerate().for_each(|(r, dst)| {
        let ra = &a[r * cols..(r + 1) * cols];
        *dst = match bb {
            Some(bb) => ra.iter().zip(&bb[r * cols..(r + 1) * cols]).map(|(x, y)| (x & y) as i64).sum(),
            None => ra.iter().map(|x| (*x != 0) as i64).sum(),
        };
    });
}

/// ビットを詰めた真偽値（行ごとに nbytes バイト、np.packbits(axis=1) の形）で、行ごとに popcount(a & b)。b が null なら a だけ
#[no_mangle]
pub unsafe extern "C" fn mv_and_count_bits(a: *const u8, b: *const u8, rows: usize, nbytes: usize, out: *mut i64) {
    let a = std::slice::from_raw_parts(a, rows * nbytes);
    let bb = if b.is_null() { None } else { Some(std::slice::from_raw_parts(b, rows * nbytes)) };
    let o = std::slice::from_raw_parts_mut(out, rows);
    o.par_iter_mut().enumerate().for_each(|(r, dst)| {
        let ra = &a[r * nbytes..(r + 1) * nbytes];
        *dst = match bb {
            Some(bb) => ra.iter().zip(&bb[r * nbytes..(r + 1) * nbytes]).map(|(x, y)| (x & y).count_ones() as i64).sum(),
            None => ra.iter().map(|x| x.count_ones() as i64).sum(),
        };
    });
}

/// 新高値・新安値の判定: 各行 r の値と「前の行までの window 本（r−window … r−1）の最高値（is_max=1）/ 最安値（0）」を比較。
/// 窓の中に NaN があれば比較しない（pandas の rolling(window, min_periods=window) を shift(1) したものと同じ）。
/// 結果は np.packbits(axis=1) と同じ形（行ごとに ceil(cols/8) バイト、先頭の列が最上位ビット）で
/// out_ge（≥ / ≤）と out_gt（> / <）に、行ごとに比較できた列があるかを valid（0/1）に書く。出力は 0 で初期化しておくこと。
/// 8 列ずつ（= 出力 1 バイトの列）を 1 タスクにするので、スレッド間で同じバイトに書かない。
#[no_mangle]
pub unsafe extern "C" fn mv_prev_extreme_bits(src: *const f64, rows: usize, cols: usize, rs: isize, cs: isize,
                                              window: usize, is_max: i32,
                                              out_ge: *mut u8, out_gt: *mut u8, valid: *mut u8) {
    use std::sync::atomic::{AtomicBool, Ordering};
    if rows == 0 || cols == 0 {
        return;
    }
    let s = Ptr(src as *mut f64);
    let (ge, gt) = (Ptr(out_ge), Ptr(out_gt));
    let nbytes = (cols + 7) / 8;
    let w = window.max(1);
    let sign = if is_max != 0 { 1.0f64 } else { -1.0f64 };   // 最小は符号反転して最大として扱う
    let vflag: Vec<AtomicBool> = (0..rows).map(|_| AtomicBool::new(false)).collect();
    (0..nbytes).into_par_iter().for_each_init(
        || (vec![0f64; rows], vec![0usize; rows]),
        |(col, q), b| {
            let (s, ge, gt) = (s, ge, gt);
            for c in b * 8..(b * 8 + 8).min(cols) {
                let bit = 0x80u8 >> (c - b * 8);
                for r in 0..rows {
                    col[r] = *s.0.offset(r as isize * rs + c as isize * cs) * sign;
                }
                let (mut head, mut tail, mut nan) = (0usize, 0usize, 0usize);
                for r in 1..rows {
                    let j = r - 1;                       // 窓 [j+1−w, j] に入る値
                    let v = col[j];
                    if v.is_nan() {
                        nan += 1;
                    } else {
                        while tail > head && col[q[tail - 1]] <= v {
                            tail -= 1;
                        }
                        q[tail] = j;
                        tail += 1;
                    }
                    if j >= w && col[j - w].is_nan() {   // 窓から出る値
                        nan -= 1;
                    }
                    while head < tail && q[head] + w <= j {
                        head += 1;
                    }
                    if j + 1 >= w && nan == 0 && head < tail {
                        vflag[r].store(true, Ordering::Relaxed);
                        let (x, m) = (col[r], col[q[head]]);
                        if x >= m {
                            *ge.0.add(r * nbytes + b) |= bit;
                        }
                        if x > m {
                            *gt.0.add(r * nbytes + b) |= bit;
                        }
                    }
                }
            }
        });
    let v = std::slice::from_raw_parts_mut(valid, rows);
    for (d, f) in v.iter_mut().zip(&vflag) {
        *d = f.load(Ordering::Relaxed) as u8;
    }
}

/// 1列ぶんの入力（行は rows_idx で選ぶ。祝日などを除いた行）
#[derive(Clone, Copy)]
pub struct Src {
    ptr: Ptr<f64>,
    rs: isize,
    cs: isize,
}

impl Src {
    unsafe fn gather(&self, c: usize, rows: &[i64], dst: &mut [f64]) {
        if self.ptr.0.is_null() {
            dst.fill(f64::NAN);
            return;
        }
        for (k, &r) in rows.iter().enumerate() {
            dst[k] = *self.ptr.0.offset(r as isize * self.rs + c as isize * self.cs);
        }
    }
}

/// x の末尾 min(len, w) 本の rolling(w, mp) の最後の値（平均）
fn tail_mean(x: impl Iterator<Item = f64>, mp: usize) -> f64 {
    let (mut sum, mut comp, mut cnt) = (0.0f64, 0.0f64, 0usize);
    for v in x {
        if !v.is_nan() {
            let y = v - comp; let t = sum + y; comp = (t - sum) - y; sum = t; cnt += 1;
        }
    }
    if cnt >= mp.max(1) { sum / cnt as f64 } else { f64::NAN }
}

/// 末尾 min(len, w) 本の rolling(w, mp) の最後の値（最大 / 最小。NaN は除く）
fn tail_ext(x: &[f64], mp: usize, is_max: bool) -> f64 {
    let (mut best, mut cnt) = (f64::NAN, 0usize);
    for &v in x {
        if !v.is_nan() {
            cnt += 1;
            if best.is_nan() || (is_max && v >= best) || (!is_max && v <= best) {
                best = v;
            }
        }
    }
    if cnt >= mp.max(1) { best } else { f64::NAN }
}

/// 各行 r について「r より前で、値が x[r] より大きい（strict = true）/ 以上（false）の直近の行」+ 1（無ければ 0）。
/// NaN の行は対象にしない（単調スタック、O(行数)）
fn prev_bigger(col: &[f64], strict: bool, stack: &mut Vec<usize>, out: &mut [usize]) {
    stack.clear();
    for r in 0..col.len() {
        let x = col[r];
        if x.is_nan() {
            out[r] = 0;
            continue;
        }
        while let Some(&t) = stack.last() {
            if (strict && col[t] <= x) || (!strict && col[t] < x) {
                stack.pop();
            } else {
                break;
            }
        }
        out[r] = stack.last().map(|&t| t + 1).unwrap_or(0);
        stack.push(r);
    }
}

/// 新高値・新安値の判定を全期間まとめて（prev_extreme_1 を期間ごとに回すのと同じ結果）。
/// x[r] ≥ 窓の最大 ⇔ 窓の中に x[r] より大きい値が無い、x[r] > 窓の最大 ⇔ 窓の中に x[r] 以上の値が無い。
/// 窓 = 直前の w 本（NaN を含む窓は比較しない）。col は最小なら符号反転済み
fn prev_extreme_all(col: &[f64], ws: &[usize], pg: &mut [usize], pge: &mut [usize], nanpre: &mut [usize], stack: &mut Vec<usize>,
                    bit: u8, gb: usize, byte: usize, planes: &mut [&mut [u8]], mut valid: Option<&mut [Vec<bool>]>) {
    let n = col.len();
    prev_bigger(col, true, stack, pg);
    prev_bigger(col, false, stack, pge);
    nanpre[0] = 0;
    for r in 0..n {
        nanpre[r + 1] = nanpre[r] + col[r].is_nan() as usize;
    }
    for (pi, &w) in ws.iter().enumerate() {
        let w = w.max(1);
        for r in w..n {
            if nanpre[r] - nanpre[r - w] != 0 {
                continue;
            }
            if let Some(v) = valid.as_deref_mut() {
                v[pi][r] = true;
            }
            if col[r].is_nan() {
                continue;
            }
            let lim = r - w;                                   // 窓の最初の行（これより前なら窓の外）
            if pg[r] == 0 || pg[r] - 1 < lim {
                planes[pi * 2][r * gb + byte] |= bit;
            }
            if pge[r] == 0 || pge[r] - 1 < lim {
                planes[pi * 2 + 1][r * gb + byte] |= bit;
            }
        }
    }
}

pub const PREP_MA: [usize; 4] = [20, 40, 50, 200];
pub const PREP_PERIODS: [usize; 4] = [21, 63, 126, 252];
/// snap の並び（snap[k * cols + 列]）
pub const PREP_SNAP: usize = 11;   // sma50, sma150, sma200, sma200_prev, hi52, lo52, adr, dvol50, close, chg, rs_score
/// 1 タスクで受け持つ列数（= 行優先の f32 出力で 64 バイト = 1 キャッシュライン。スレッド間で同じ行を取り合わない）
const GROUP: usize = 16;
const GB: usize = GROUP / 8;
/// ビット面の数: [up, down, notna, up4, dn4] + above 4 + ma_valid 4 + flags 16
const PLANES: usize = 5 + 4 + 4 + 16;

/// Breadth の前計算（breadth.prepare の重い部分）を 1 回の読み込みで全部。
/// 入力: 終値・高値・安値・出来高（出来高は null 可）の (行 = 日付, 列 = 銘柄) とストライド、使う行の番号 rows_idx（nrow 個）。
/// 出力（呼び出し側が確保。ビットは np.packbits(axis=1) の形で行ごとに nbytes = ceil(cols/8) バイト）:
///   bits: [up, down, notna, up4, dn4] の 5 面、above / ma_valid: PREP_MA の 4 面ずつ、
///   flags: PREP_PERIODS × [高値≥, 高値>, 安値≤, 安値<] の 16 面、valid: PREP_PERIODS × nrow（0/1）、
///   prev_close・dvol・vol32: f32（行優先 = C 順。dvol・vol32 は出来高が無ければ null）、rs: f32（列優先 = F 順）、
///   snap: f64 PREP_SNAP × cols（最新日のスクリーナー用の値）
/// 列を GROUP 本ずつ並列に計算し、結果は手元のバッファにためてから行ごとにまとめて書く。
#[no_mangle]
pub unsafe extern "C" fn mv_prepare(
    c_ptr: *const f64, c_rs: isize, c_cs: isize,
    h_ptr: *const f64, h_rs: isize, h_cs: isize,
    l_ptr: *const f64, l_rs: isize, l_cs: isize,
    v_ptr: *const f64, v_rs: isize, v_cs: isize,
    rows_idx: *const i64, nrow: usize, cols: usize,
    bits: *mut u8, above: *mut u8, ma_valid: *mut u8, flags: *mut u8, valid: *mut u8,
    prev_close: *mut f32, dvol: *mut f32, vol32: *mut f32, rs_out: *mut f32, snap: *mut f64,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    if nrow == 0 || cols == 0 {
        return;
    }
    let src = |p: *const f64, rs, cs| Src { ptr: Ptr(p as *mut f64), rs, cs };
    let (sc, sh, sl, sv) = (src(c_ptr, c_rs, c_cs), src(h_ptr, h_rs, h_cs), src(l_ptr, l_rs, l_cs), src(v_ptr, v_rs, v_cs));
    let has_vol = !v_ptr.is_null();
    let rows = std::slice::from_raw_parts(rows_idx, nrow);
    let nbytes = (cols + 7) / 8;
    let plane_out = nrow * nbytes;
    // 出力のビット面（呼び出し側の 4 つの配列）を通し番号で
    let planes_out: Vec<Ptr<u8>> = (0..5).map(|k| Ptr(bits.add(k * plane_out)))
        .chain((0..4).map(|k| Ptr(above.add(k * plane_out))))
        .chain((0..4).map(|k| Ptr(ma_valid.add(k * plane_out))))
        .chain((0..16).map(|k| Ptr(flags.add(k * plane_out))))
        .collect();
    let (prev_close, dvol, vol32, rs_out, snap) = (Ptr(prev_close), Ptr(dvol), Ptr(vol32), Ptr(rs_out), Ptr(snap));
    let vflags: Vec<Vec<AtomicBool>> = (0..PREP_PERIODS.len()).map(|_| (0..nrow).map(|_| AtomicBool::new(false)).collect()).collect();
    let ngroups = (cols + GROUP - 1) / GROUP;
    struct Scratch { c: Vec<f64>, h: Vec<f64>, l: Vec<f64>, v: Vec<f64>, tmp: Vec<f64>,
                     bits: Vec<u8>, f32s: Vec<f32>, valid: Vec<Vec<bool>>, pg: Vec<usize>, pge: Vec<usize>, nanpre: Vec<usize>,
                     stack: Vec<usize> }
    (0..ngroups).into_par_iter().for_each_init(
        || {
            let z = vec![0f64; nrow];
            Scratch { c: z.clone(), h: z.clone(), l: z.clone(), v: z.clone(), tmp: z,
                      bits: vec![0u8; PLANES * nrow * GB], f32s: vec![0f32; 3 * nrow * GROUP],
                      valid: vec![vec![false; nrow]; PREP_PERIODS.len()], pg: vec![0; nrow], pge: vec![0; nrow],
                      nanpre: vec![0; nrow + 1], stack: Vec::with_capacity(nrow) }
        },
        |sc_, g| {
            let Scratch { c, h, l, v, tmp, bits: lb, f32s, valid: lv, pg, pge, nanpre, stack } = sc_;
            let (prev_close, dvol, vol32, rs_out, snap) = (prev_close, dvol, vol32, rs_out, snap);
            lb.fill(0);
            lv.iter_mut().for_each(|x| x.fill(false));
            let c0 = g * GROUP;
            let c1 = (c0 + GROUP).min(cols);
            let pl = nrow * GB;                                   // 手元のビット面 1 枚の大きさ
            for col in c0..c1 {
                let j = col - c0;
                let (byte, bit) = (j / 8, 0x80u8 >> (j % 8));
                let set = |lb: &mut [u8], k: usize, r: usize| lb[k * pl + r * GB + byte] |= bit;
                sc.gather(col, rows, c);
                sh.gather(col, rows, h);
                sl.gather(col, rows, l);
                sv.gather(col, rows, v);
                // 前日比・4% Breadth・前日終値・売買代金・出来高
                for r in 0..nrow {
                    let pc = if r > 0 { c[r - 1] } else { f64::NAN };
                    if c[r] > pc { set(lb, 0, r); }
                    if c[r] < pc { set(lb, 1, r); }
                    if !c[r].is_nan() { set(lb, 2, r); }
                    let pct = c[r] / pc - 1.0;
                    let vup = r > 0 && v[r] > v[r - 1];
                    if vup && pct >= 0.04 { set(lb, 3, r); }
                    if vup && pct <= -0.04 { set(lb, 4, r); }
                    f32s[r * GROUP + j] = pc as f32;
                    if has_vol {
                        f32s[(nrow + r) * GROUP + j] = (c[r] * v[r]) as f32;
                        let x = v[r] as f32;
                        f32s[(2 * nrow + r) * GROUP + j] = if x.is_nan() { 0.0 } else if x == f32::INFINITY { f32::MAX }
                                                           else if x == f32::NEG_INFINITY { f32::MIN } else { x };
                    }
                }
                // RS スコア（rs_score_array と同じ演算順）。列優先なのでそのまま書く
                const K: usize = 252;
                let rs_at = |r: usize, c: &[f64]| {
                    let mut a = (0.4 * c[r]) / c[r - 63];
                    a += (0.2 * c[r]) / c[r - 126];
                    a += (0.2 * c[r]) / c[r - 189];
                    a + (0.2 * c[r]) / c[r - 252]
                };
                let rcol = std::slice::from_raw_parts_mut(rs_out.0.add(col * nrow), nrow);
                for r in 0..nrow {
                    rcol[r] = if nrow > K && r >= K { rs_at(r, c) as f32 } else { f32::NAN };
                }
                // 移動平均より上か（20 / 40 / 50 / 200）と、最新日の 50 / 150 / 200 日線
                let sn = |k: usize, x: f64| *snap.0.add(k * cols + col) = x;
                // 5 本の移動平均（Kahan 加算。mv_rolling_mean と同じ演算）を 1 つのループで同時に進める
                // （1 本ずつだと前の結果を待つ計算の連鎖になって遅い。演算の順は同じなので結果も同じ）
                const MAW: [usize; 5] = [20, 40, 50, 150, 200];
                let (mut sum, mut comp, mut cnt) = ([0.0f64; 5], [0.0f64; 5], [0usize; 5]);
                for r in 0..nrow {
                    let x = c[r];
                    for k in 0..5 {
                        let w = MAW[k];
                        if !x.is_nan() {
                            let y = x - comp[k]; let t = sum[k] + y; comp[k] = (t - sum[k]) - y; sum[k] = t; cnt[k] += 1;
                        }
                        if r >= w {
                            let u = c[r - w];
                            if !u.is_nan() {
                                let y = -u - comp[k]; let t = sum[k] + y; comp[k] = (t - sum[k]) - y; sum[k] = t; cnt[k] -= 1;
                            }
                        }
                        let mv = if cnt[k] >= w { sum[k] / cnt[k] as f64 } else { f64::NAN };
                        // above / ma_valid は 20, 40, 50, 200（k = 0, 1, 2, 4 → 面 0..4）
                        if k != 3 {
                            let pk = if k == 4 { 3 } else { k };
                            if x > mv { set(lb, 5 + pk, r); }
                            if !mv.is_nan() { set(lb, 9 + pk, r); }
                        }
                        if r == nrow - 1 {
                            match k { 2 => sn(0, mv), 3 => sn(1, mv), 4 => sn(2, mv), _ => {} }
                        }
                        if k == 4 && nrow > 22 && r == nrow - 23 {
                            sn(3, mv);
                        }
                    }
                }
                if nrow <= 22 {
                    sn(3, f64::NAN);
                }
                let k52 = nrow.min(252);
                sn(4, tail_ext(&h[nrow - k52..], 200, true));
                sn(5, tail_ext(&l[nrow - k52..], 200, false));
                let k20 = nrow.saturating_sub(20);
                sn(6, tail_mean((k20..nrow).map(|r| h[r] / l[r] - 1.0), 15) * 100.0);
                let k50 = nrow.saturating_sub(50);
                sn(7, tail_mean((k50..nrow).map(|r| c[r] * v[r]), 40));
                sn(8, c[nrow - 1]);
                sn(9, if nrow > 1 { (c[nrow - 1] / c[nrow - 2] - 1.0) * 100.0 } else { f64::NAN });
                sn(10, if nrow > K { rs_at(nrow - 1, c) } else { f64::NAN });
                // 新高値・新安値（4 期間）
                for r in 0..nrow {
                    tmp[r] = -l[r];
                }
                let ws = PREP_PERIODS.map(|p| p - 1);
                // flags の面: 期間 pi の [高値≥, 高値>, 安値≤, 安値<] = 13 + pi*4 + 0..4
                let fl: Vec<&mut [u8]> = lb[13 * pl..29 * pl].chunks_mut(pl).collect();
                let (mut hp, mut lp): (Vec<&mut [u8]>, Vec<&mut [u8]>) = (vec![], vec![]);
                for (k, x) in fl.into_iter().enumerate() {
                    if k % 4 < 2 { hp.push(x) } else { lp.push(x) }
                }
                prev_extreme_all(h, &ws, pg, pge, nanpre, stack, bit, GB, byte, &mut hp, Some(lv.as_mut_slice()));
                prev_extreme_all(tmp, &ws, pg, pge, nanpre, stack, bit, GB, byte, &mut lp, None);
            }
            // まとめて書き出す（ビット: 行ごとに GB バイト、f32: 行ごとに GROUP 個）
            let ob = g * GB;
            let nb = GB.min(nbytes - ob);
            for (k, po) in planes_out.iter().enumerate() {
                for r in 0..nrow {
                    let src_ = &lb[k * pl + r * GB..k * pl + r * GB + nb];
                    std::ptr::copy_nonoverlapping(src_.as_ptr(), po.0.add(r * nbytes + ob), nb);
                }
            }
            let w = c1 - c0;
            for (k, out) in [prev_close, dvol, vol32].into_iter().enumerate() {
                if k > 0 && !has_vol {
                    break;
                }
                for r in 0..nrow {
                    std::ptr::copy_nonoverlapping(f32s[(k * nrow + r) * GROUP..].as_ptr(), out.0.add(r * cols + c0), w);
                }
            }
            for (pi, vf) in lv.iter().enumerate() {
                for r in 0..nrow {
                    if vf[r] && !vflags[pi][r].load(Ordering::Relaxed) {
                        vflags[pi][r].store(true, Ordering::Relaxed);
                    }
                }
            }
        });
    let vo = std::slice::from_raw_parts_mut(valid, PREP_PERIODS.len() * nrow);
    for (pi, vf) in vflags.iter().enumerate() {
        for r in 0..nrow {
            vo[pi * nrow + r] = vf[r].load(Ordering::Relaxed) as u8;
        }
    }
}

#[no_mangle]
pub extern "C" fn mv_version() -> i32 { 6 }
