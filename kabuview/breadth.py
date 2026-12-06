"""マーケットブレッドス：A/D Line と Net New Highs/Lows を取引所の上場銘柄から自前計算する。

参照: TradingView "Net New Highs/Lows" (© Fred6724, MPL-2.0)。同スクリプトは取引所集計シンボル
（52週: HIGQ/LOWQ・HIGN/LOWN・HIGA/LOWA、1/3/6か月: M1HQ 等）を
  Net = Σ(選択取引所の新高値) − Σ(新安値)
で合算し、3本連続 >0 / <0 で背景色を付ける。これらのシンボルは無料APIで取れないため、
nasdaqtrader.com の上場一覧（ETF・ワラント・優先株等は除外）から日足を取得して同じ定義で数える。

キャッシュ: ~/.cache/kabuview/raw_<取引所>.pkl に日足（高値・安値・終値）を保存し、
2回目以降は保存済み最終日の7日前からの差分だけ取得する（分割等で過去値が変わった銘柄は全期間取り直し）。
"""
from __future__ import annotations

import io
import pickle
import re
import time
import warnings
from pathlib import Path

import numpy as np
import pandas as pd

from . import fast as FAST
import requests

from .data import UA, naive, repair_download_tail

CONFIG_DIR = Path.home() / ".config" / "kabuview"
CACHE_DIR = Path.home() / ".cache" / "kabuview"
EXCHANGES = ["NASDAQ", "NYSE", "AMEX", "CUSTOM"]
PERIODS = {"1 MONTH": 21, "3 MONTHS": 63, "6 MONTHS": 126, "52 WEEKS": 252}
DEFAULT_YEARS = 3
YEARS_CHOICES = [3, 5, 10, 15, 20]
# SPAC（特別買収目的会社）の簡易判定: 銘柄名ベース
_SPAC_NAME = re.compile(r"\bAcquisition\s+(?:Corp|Corporation|Co|Company|Inc|Ltd|Limited|Holdings)\b"
                        r"|\bBlank\s+Check\b|\bMerger\s+(?:Corp|Corporation)\b|\bSPAC\b", re.I)
_BAD_NAME = re.compile(r"\b(?:Warrants?|Rights?|Units?|Preferred|Notes?|Debentures?|Subordinated)\b", re.I)


# ------------------------------------------------------------ universes
def _symdir(fname: str) -> pd.DataFrame:
    r = requests.get(f"https://www.nasdaqtrader.com/dynamic/SymDir/{fname}", headers=UA, timeout=30)
    r.raise_for_status()
    df = pd.read_csv(io.StringIO(r.text), sep="|", dtype=str)
    return df[~df.iloc[:, 0].str.startswith("File Creation", na=False)]


def _clean_syms(df: pd.DataFrame, sym_col: str) -> dict[str, str]:
    """{ティッカー: 銘柄名}。ETF・テスト銘柄・ワラント・優先株等を除外"""
    df = df[(df["Test Issue"] == "N") & (df["ETF"] == "N")]
    df = df[~df["Security Name"].str.contains(_BAD_NAME, na=False)]
    df = df[df[sym_col].notna() & ~df[sym_col].astype(str).str.contains(r"[\$\^=]")]
    return {str(sym).replace(".", "-"): str(name)
            for sym, name in zip(df[sym_col], df["Security Name"])}


def is_spac(name: str) -> bool:
    return bool(_SPAC_NAME.search(name or ""))


def custom_universe_file() -> Path:
    return CONFIG_DIR / "universe.txt"


def load_universe(name: str) -> dict[str, str]:
    """{ティッカー: 銘柄名}（CUSTOM は名前なし）"""
    if name == "CUSTOM":
        f = custom_universe_file()
        if not f.exists():
            raise RuntimeError(f"Put a ticker list (one per line) in {f}")
        syms = [l.split("#")[0].strip() for l in f.read_text().splitlines()]
        return {s: "" for s in syms if s}
    if name == "NASDAQ":
        return _clean_syms(_symdir("nasdaqlisted.txt"), "Symbol")
    code = {"NYSE": "N", "AMEX": "A"}[name]         # otherlisted: N=NYSE, A=NYSE American
    df = _symdir("otherlisted.txt")
    return _clean_syms(df[df["Exchange"] == code], "ACT Symbol")


# ------------------------------------------------------------ download / cache
def _download(syms: list[str], period: str, progress, label: str, start=None) -> dict[str, pd.DataFrame]:
    """period（例 "1mo"）か start（開始日）で日足を取得。"""
    import yfinance as yf

    parts: dict[str, list] = {"Close": [], "High": [], "Low": [], "Volume": []}
    step = 200
    failed = 0
    for k in range(0, len(syms), step):
        span = f"since {start:%Y-%m-%d}" if start is not None else period
        progress(f"Breadth[{label}]: downloading {span} {k}/{len(syms)} symbols…")
        chunk = syms[k:k + step]
        df = None
        for attempt in range(3):          # レート制限などで空振りしたら少し待って再試行
            try:
                kw = {"start": start.strftime("%Y-%m-%d")} if start is not None else {"period": period}
                df = yf.download(chunk, interval="1d", auto_adjust=False, actions=False,
                                 progress=False, threads=True, group_by="column", **kw)
            except Exception:
                df = None
            if df is not None and not df.empty:
                break
            time.sleep(3 * (attempt + 1))
        if df is None or df.empty:
            failed += len(chunk)
            continue
        df.index = naive(df.index)
        df = repair_download_tail(df, chunk)      # 最新日が NaN の銘柄を1時間足から補う
        for f in parts:
            x = df[f]
            if isinstance(x, pd.Series):
                x = x.to_frame(chunk[0])
            parts[f].append(x)
    if failed:
        progress(f"Breadth[{label}]: ⚠ {failed} symbols failed to download")
    return {f: pd.concat(v, axis=1) for f, v in parts.items() if v}


def _merge(old: pd.DataFrame, new: pd.DataFrame, years: int = DEFAULT_YEARS) -> pd.DataFrame:
    out = new.combine_first(old).sort_index()
    out = out.loc[:, ~out.columns.duplicated()]
    cutoff = out.index.max() - pd.DateOffset(years=years, days=10)
    return out[out.index >= cutoff]


OVERLAP_DAYS = 7          # 差分更新で重ねて取り直す日数（Yahoo の後日修正・NaN 補修用）
SPLIT_TOL = 0.03          # 重なり期間の終値がこれ以上食い違う銘柄は分割等とみなして全期間取り直す
NY = "America/New_York"


def last_session_close(now: pd.Timestamp | None = None) -> pd.Timestamp:
    """直近の米国市場の引け（休場日・13:00 の短縮取引を考慮）+ 20分の余裕を UTC で返す"""
    from . import mcal
    return mcal.last_close(now)


def is_fresh(raw: dict, now: pd.Timestamp | None = None) -> bool:
    """直近の引け後に取得したデータなら最新とみなす（取引中に取ったデータは引け後に取り直す）"""
    ts = raw.get("updated_at")
    return ts is not None and pd.Timestamp(ts) >= last_session_close(now)


def _split_suspects(old: pd.DataFrame, new: pd.DataFrame) -> list[str]:
    """重なり期間（最新日を除く）で終値の比が大きくずれた銘柄 = 株式分割・併合などで過去値が修正された"""
    common = old.columns.intersection(new.columns)
    days = old.index.intersection(new.index)
    if len(days) > 1:
        days = days[:-1]          # 当日分は途中経過の可能性があるので比較しない
    if not len(common) or not len(days):
        return []
    a = old.loc[days, common]
    b = new.loc[days, common]
    with np.errstate(all="ignore"):
        ratio = (b / a).median()
    bad = ratio[(ratio - 1).abs() > SPLIT_TOL].index
    return [str(c) for c in bad]


def load_raw(universe: str, progress=lambda s: None, force: bool = False, years: int = DEFAULT_YEARS,
             incremental: bool = False) -> dict:
    """force=全期間取り直し、incremental=鮮度に関係なく差分更新、どちらも無ければ必要な時だけ差分更新"""
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    f = CACHE_DIR / f"raw_{re.sub(r'[^A-Za-z0-9]+', '_', universe)}.pkl"
    today = pd.Timestamp.now().normalize()
    raw = None
    if f.exists() and not force:
        try:
            with open(f, "rb") as fh:      # ファイルから直接読む（read_bytes だとファイルと同じ大きさのコピーが一時的にできる）
                raw = pickle.load(fh)
        except Exception:
            raw = None
    if raw is not None and "Volume" not in raw:   # 旧形式キャッシュ（出来高なし）は取り直す
        raw = None
    if raw is not None and raw.get("years", DEFAULT_YEARS) < years:   # 期間を伸ばしたら全取得し直し
        raw = None
    if raw is not None and not incremental and is_fresh(raw):
        if raw.get("years", DEFAULT_YEARS) > years:    # 期間を縮めた場合は切り詰めるだけ
            cut = raw["Close"].index.max() - pd.DateOffset(years=years, days=10)
            raw = {**raw, **{k: raw[k][raw[k].index >= cut] for k in ("Close", "High", "Low", "Volume")}}
        return raw

    progress(f"Breadth[{universe}]: fetching symbol list…")
    names = load_universe(universe)
    syms = sorted(names)
    full_start = today - pd.DateOffset(years=years, days=10)
    fields = ("Close", "High", "Low", "Volume")
    if raw is None:
        data = _download(syms, "", progress, universe, start=full_start)
    else:
        have = set(raw["Close"].columns)
        old_syms = [s for s in syms if s in have]
        fresh = [s for s in syms if s not in have]
        # 保存済みの最終日の1週間前から取得（何日空いても穴があかない）
        inc_start = raw["Close"].index.max() - pd.Timedelta(days=OVERLAP_DAYS)
        upd = _download(old_syms, "", progress, universe, start=inc_start) if old_syms else {}
        resplit = _split_suspects(raw["Close"], upd["Close"]) if "Close" in upd else []
        if resplit:
            progress(f"Breadth[{universe}]: {len(resplit)} symbols changed history (split etc.), re-downloading…")
        full = _download(fresh + resplit, "", progress, universe, start=full_start) if (fresh or resplit) else {}
        data = {}
        for k in fields:
            x = raw[k]
            if resplit:
                x = x.drop(columns=[c for c in resplit if c in x.columns])
            if k in upd:
                y = upd[k].drop(columns=[c for c in resplit if c in upd[k].columns])
                x = _merge(x, y, years)
            if k in full:
                x = _merge(x, full[k], years)
            data[k] = x
        progress(f"Breadth[{universe}]: updated from {inc_start:%Y-%m-%d}"
                 + (f", {len(fresh)} new symbols" if fresh else "")
                 + (f", {len(resplit)} re-downloaded (split)" if resplit else ""))
    if not data:
        raise RuntimeError("Breadth: download failed")
    data = {k: _one_block(v) for k, v in data.items()}
    raw = {**data, "syms": syms, "names": names, "updated": today, "years": years,
           "updated_at": pd.Timestamp.now(tz="UTC")}
    tmp = f.with_name(f.name + ".tmp")
    with open(tmp, "wb") as fh:            # dumps でバイト列を丸ごと作らず直接書く。書き終えてから置き換える
        pickle.dump(raw, fh, protocol=pickle.HIGHEST_PROTOCOL)
    tmp.replace(f)
    return raw


def _one_block(df: pd.DataFrame) -> pd.DataFrame:
    """1つの float64 の塊（銘柄ごとに連続）にそろえる。差分更新で列を足すと塊が分かれ、
    Rust コアに渡すときに全体のコピー（数十〜百MB）が要るようになるため"""
    try:
        if df._mgr.nblocks == 1 and (df.dtypes == np.float64).all():
            return df
    except AttributeError:
        pass
    return pd.DataFrame(np.asfortranarray(df.to_numpy(np.float64)), index=df.index, columns=df.columns)


# ------------------------------------------------------------ calc
DEFAULT_FILTERS = {"min_price": 2.0, "min_dollar_vol": 10_000.0, "excl_spac": True, "ties": True,
                   "ad_filter": True}


def compute_counts(close: pd.DataFrame, high: pd.DataFrame, low: pd.DataFrame,
                   volume: pd.DataFrame | None = None, names: dict | None = None,
                   min_price: float = 2.0, min_dollar_vol: float = 10_000.0,
                   excl_spac: bool = True, ties: bool = True) -> pd.DataFrame:
    """日次の上昇/下落銘柄数と、各期間（1/3/6か月・52週）の新高値/新安値数。

    新高値 = 当日高値 ≥（ties=False なら >）前日までの (L−1) 営業日の最高値。履歴が足りない銘柄は数えない。
    NH/NL の対象（Barchart の HIGQ/LOWQ に近いとされる条件）:
      前日終値 > min_price、当日の 終値×出来高 > min_dollar_vol、SPAC 除外。A/D は SPAC 除外のみ。
    """
    if excl_spac and names:
        cols = [c for c in close.columns if not is_spac(names.get(c, ""))]
        close, high, low = close[cols], high[cols], low[cols]
        if volume is not None:
            volume = volume.reindex(columns=cols)
    cnt = close.notna().sum(axis=1)
    keep = cnt >= 0.5 * cnt.rolling(20, min_periods=1).max()   # 祝日・取得欠損日を除外
    close, high, low = close[keep], high[keep], low[keep]

    chg = close.diff()
    out = {"ADV": (chg > 0).sum(axis=1), "DEC": (chg < 0).sum(axis=1)}

    elig = close.notna()
    if min_price > 0:
        elig &= close.shift(1) > min_price
    if min_dollar_vol > 0 and volume is not None:
        vol = volume.reindex(index=close.index, columns=close.columns)
        elig &= (close * vol) > min_dollar_vol
    out["ELIGIBLE"] = elig.sum(axis=1)

    ph, pl = high.shift(1), low.shift(1)
    for name, L in PERIODS.items():
        hh = ph.rolling(L - 1, min_periods=L - 1).max()
        ll = pl.rolling(L - 1, min_periods=L - 1).min()
        valid = hh.notna().sum(axis=1) > 0
        is_h = (high >= hh) if ties else (high > hh)
        is_l = (low <= ll) if ties else (low < ll)
        out[f"NH_{L}"] = (is_h & elig).sum(axis=1).where(valid)
        out[f"NL_{L}"] = (is_l & elig).sum(axis=1).where(valid)
    return pd.DataFrame(out).astype(float)


def rs_score(close):
    """IBD 式の加重騰落率スコア（直近3か月を2倍に重み付け）:
    0.4×(C/C₆₃) + 0.2×(C/C₁₂₆) + 0.2×(C/C₁₈₉) + 0.2×(C/C₂₅₂)"""
    return (0.4 * close / close.shift(63) + 0.2 * close / close.shift(126)
            + 0.2 * close / close.shift(189) + 0.2 * close / close.shift(252))


_RS_TERMS = ((0.4, 63), (0.2, 126), (0.2, 189), (0.2, 252))


def rs_score_array(C: np.ndarray, dtype=np.float32, chunk: int = 64) -> np.ndarray:
    """rs_score と同じ計算（同じ演算順なので結果も同じ）を 2次元 ndarray（行 = 日付）で。
    float64 で計算して dtype で返す。chunk 列ずつ使い回しのバッファで計算するので一時配列は小さく、キャッシュにも乗る
    （DataFrame 版は全体サイズの一時配列を 8 個ほど作る）"""
    C = np.asarray(C, dtype=np.float64)
    n, ncol = C.shape
    out = np.full((n, ncol), np.nan, dtype, order="F")   # 入力と同じ F 順（列ごとの書き込みが連続になる）
    k = _RS_TERMS[-1][1]
    if n <= k or not ncol:
        return out
    acc = np.empty((n - k, min(chunk, ncol)), order="F")
    term = np.empty_like(acc, order="F")
    with np.errstate(invalid="ignore", divide="ignore"):
        for c0 in range(0, ncol, chunk):
            X = C[:, c0:c0 + chunk]
            w_ = X.shape[1]
            a, t = acc[:, :w_], term[:, :w_]
            for j, (w, lag) in enumerate(_RS_TERMS):       # ((0.4·C)/C₆₃ + (0.2·C)/C₁₂₆) + …
                dst = a if j == 0 else t
                np.multiply(w, X[k:], out=dst)
                np.divide(dst, X[k - lag:n - lag], out=dst)
                if j:
                    np.add(a, t, out=a)
            out[k:, c0:c0 + w_] = a
    return out


class RankUniverse:
    """RS Rating の母集団を、日付ごとに昇順に並べ替えて持つ（NaN は各行の末尾）。
    銘柄ごとの Rating は行ごとの二分探索で求まる（毎回 全銘柄 × 全日付 を比較しなくてよい）"""
    __slots__ = ("index", "sorted", "count")

    def __init__(self, universe: pd.DataFrame):
        self.index = universe.index
        a = np.array(universe.to_numpy(np.float32), dtype=np.float32, order="C")
        a.sort(axis=1)
        self.sorted = a
        self.count = a.shape[1] - np.isnan(a).sum(axis=1) if a.size else np.zeros(len(a), np.int64)

    def n_last(self) -> int:
        return int(self.count[-1]) if len(self.count) else 0

    def count_below(self, sv: np.ndarray) -> np.ndarray:
        """行ごとに「母集団のうち sv[i] より小さい値の個数」。全行まとめて二分探索する
        （log2(銘柄数) 回のベクトル演算。float32 の母集団は float64 に広げて比較するので結果は総当たりと同じ）"""
        out = np.zeros(len(sv), np.int64)
        rows = np.flatnonzero(~np.isnan(sv))
        A = self.sorted
        if not len(rows) or not A.shape[1]:
            return out
        q = sv[rows]
        lo = np.zeros(len(rows), np.int64)
        hi = self.count[rows].astype(np.int64)
        last = A.shape[1] - 1
        while True:
            act = lo < hi
            if not act.any():
                break
            mid = (lo + hi) // 2
            less = A[rows, np.minimum(mid, last)] < q
            lo = np.where(act & less, mid + 1, lo)
            hi = np.where(act & ~less, mid, hi)
        out[rows] = lo
        return out


def rank_universe(universe) -> RankUniverse | None:
    if universe is None or isinstance(universe, RankUniverse):
        return universe
    return RankUniverse(universe)


def rs_universe(preps: list[dict], filters: dict | None = None) -> pd.DataFrame | None:
    """順位付けの母集団（日付×銘柄のスコア）。株価・SPAC フィルターを適用"""
    f = {**DEFAULT_FILTERS, **(filters or {})}
    frames = []
    for p in preps:
        sc = p["rs"].copy(order="K")
        if f["excl_spac"]:
            sc[:, p["spac"]] = np.nan
        if f["min_price"] > 0:
            with np.errstate(invalid="ignore"):
                sc[~(p["prev_close"] > f["min_price"])] = np.nan
        frames.append(pd.DataFrame(sc, index=p["index"]))
    if not frames:
        return None
    return pd.concat(frames, axis=1)


def rs_rating(sym_close: pd.Series, universe, min_count: int = 100) -> pd.Series | None:
    """銘柄スコアが母集団の何%を上回るか → 1〜99（IBD の RS Rating と同じ尺度）。
    universe は rs_universe() の DataFrame か、それを rank_universe() で並べ替えたもの（何度も使うならこちらが速い）"""
    if universe is None or sym_close is None or len(sym_close) == 0:
        return None
    U = rank_universe(universe)
    s = rs_score(sym_close.astype(float))
    s.index = s.index.normalize()
    s = s[~s.index.duplicated(keep="last")].reindex(U.index)
    sv = s.to_numpy(np.float64)
    cnt = U.count
    with np.errstate(invalid="ignore"):
        less = U.count_below(sv)
        pct = less / np.where(cnt > 0, cnt, 1)
    rating = np.clip(np.floor(pct * 99) + 1, 1, 99)
    rating[(cnt < min_count) | np.isnan(sv)] = np.nan
    return pd.Series(rating, index=U.index, name="RS Rating")


def _vs_prev_extreme(X: np.ndarray, L: int, kind: str):
    """各日の値と「前日までの (L−1) 本の最高値（kind="max"）/ 最安値（"min"）」の比較
    （= shift(1) してからの rolling）。戻り値: (≥ / ≤ の Bits, > / < の Bits, 行ごとに比較できる銘柄があるか)。
    比較結果は bool に直接書くので、全体サイズの float64 一時配列は rolling の結果 1 つだけ"""
    nrow, ncol = X.shape
    fast_bits = FAST.prev_extreme_bits(X, L - 1, kind)     # Rust コア: 比較結果をビットで直接返す
    if fast_bits is not None:
        return fast_bits
    ge = np.zeros((nrow, ncol), bool, order="F")     # X・R と同じ F 順で比較（順序が混ざると桁違いに遅い）
    gt = np.zeros((nrow, ncol), bool, order="F")
    valid = np.zeros(nrow, bool)
    if nrow > 1:
        R = FAST.rolling(X[:-1], L - 1, L - 1, kind)
        cur = X[1:]
        with np.errstate(invalid="ignore"):
            if kind == "max":
                np.greater_equal(cur, R, out=ge[1:])
                np.greater(cur, R, out=gt[1:])
            else:
                np.less_equal(cur, R, out=ge[1:])
                np.less(cur, R, out=gt[1:])
        valid[1:] = (~np.isnan(R)).any(axis=1)
        del R
    return FAST.Bits(ge), FAST.Bits(gt), valid


def prepare(raw: dict) -> dict:
    """フィルターに依存しない重い計算を先に済ませておく。Rust コアがあれば1回の読み込みで全部（_prepare_rust）、
    無ければ numpy で（_prepare_py。結果は同じ）"""
    if FAST.has_prepare() and PERIODS and tuple(PERIODS.values()) == FAST.PREP_PERIODS:
        return _prepare_rust(raw)
    return _prepare_py(raw)


def _prepare_rust(raw: dict) -> dict:
    """Rust コア（mv_prepare）版。終値・高値・安値・出来高をコピーせずに渡し、各銘柄の列を1回読むだけで
    前日比・4% Breadth・移動平均との比較・新高値/新安値・RS スコア・スクリーナー用の最新値を全部作る
    （numpy 版は 70MB 級の一時配列を何枚も作るので、ピークメモリと時間がずっと小さい）"""
    close, high, low = raw["Close"], raw["High"], raw["Low"]
    vol = raw.get("Volume")
    names = raw.get("names") or {}
    cnt = close.notna().sum(axis=1)
    keep = (cnt >= 0.5 * cnt.rolling(20, min_periods=1).max()).to_numpy()   # 祝日・取得欠損日を除外
    rows = np.flatnonzero(keep)
    cols = close.columns
    same = lambda df: df is not None and df.columns.equals(cols) and df.index.equals(close.index)
    high = high if same(high) else high.reindex(index=close.index, columns=cols)
    low = low if same(low) else low.reindex(index=close.index, columns=cols)
    if vol is not None and not same(vol):
        vol = vol.reindex(index=close.index, columns=cols)
    core = FAST.prepare_core(close, high, low, vol, rows)
    index = close.index[rows]
    nrow = len(rows)
    sp = np.array([is_spac(names.get(c, "")) for c in cols])
    prep = {
        "index": index, "spac": sp,
        "up": core["up"], "down": core["down"], "notna": core["notna"],
        "prev_close": core["prev_close"], "dvol": core["dvol"], "rs": core["rs"],
        "flags": core["flags"], "valid": core["valid"],
        "n_syms": len(cols), "updated": raw["updated"], "updated_at": raw.get("updated_at"),
        "above": core["above"], "ma_valid": core["ma_valid"],
        "up4": core["up4"], "dn4": core["dn4"], "vol": core["vol"],
    }
    s = core["snap"]
    nan = np.full(len(cols), np.nan)
    screen = {
        "name": [names.get(c, "") for c in cols],
        "close": s["close"] if nrow else nan,
        "chg": s["chg"],
        "sma50": s["sma50"], "sma150": s["sma150"], "sma200": s["sma200"], "sma200_prev": s["sma200_prev"],
        "hi52": s["hi52"], "lo52": s["lo52"], "adr": s["adr"], "dvol50": s["dvol50"],
        "rs_score": s["rs_score"] if nrow else np.nan,
        "spac": sp,
    }
    prep["screen"] = pd.DataFrame(screen, index=cols)
    prep["screen_date"] = index[-1]
    return prep


def _prepare_py(raw: dict) -> dict:
    """フィルターに依存しない重い計算（ローリング高値・安値の判定）を先に済ませておく。
    フィルター変更時は counts_from() で論理積と合計を取るだけ（数十ms）。
    真偽値の配列は 1 ビットずつ詰めて（fast.Bits）持ち、float64 の一時配列は使い終わったらすぐ捨てる。"""
    B = FAST.Bits
    close, high, low = raw["Close"], raw["High"], raw["Low"]
    vol = raw.get("Volume")
    names = raw.get("names") or {}
    cnt = close.notna().sum(axis=1)
    keep = cnt >= 0.5 * cnt.rolling(20, min_periods=1).max()
    if not keep.all():                   # 祝日・取得欠損日を除外（全部残すならコピーしない）
        close, high, low = close[keep], high[keep], low[keep]
    cols = close.columns
    nrow, ncol = close.shape
    # 列（銘柄）ごとに連続した F 順にしておくとローリング計算がキャッシュに乗る
    C = np.asfortranarray(close.to_numpy(np.float64))
    V = (np.asfortranarray(vol.reindex(index=close.index, columns=cols).to_numpy(np.float64))
         if vol is not None else np.full_like(C, np.nan))
    with np.errstate(invalid="ignore", divide="ignore"):
        prevC = np.empty_like(C, order="F")      # 前日の終値（C と同じ F 順にして比較を速く）
        if nrow:
            prevC[0] = np.nan
            prevC[1:] = C[:-1]
        prep = {
            "index": close.index,
            "spac": np.array([is_spac(names.get(c, "")) for c in cols]),
            "up": B(C > prevC), "down": B(C < prevC),
            "notna": B(~np.isnan(C)),
            "prev_close": np.ascontiguousarray(prevC, dtype=np.float32),
            "dvol": np.ascontiguousarray(C * V, dtype=np.float32) if vol is not None else None,
            "rs": rs_score_array(C),
            "flags": {}, "valid": {},
            "n_syms": len(cols), "updated": raw["updated"], "updated_at": raw.get("updated_at"),
            "above": {}, "ma_valid": {},
        }
        # 4% Breadth（Stockbee）: 前日比 ±4% 以上かつ出来高が前日より多い
        pct = C / prevC - 1
        vup = np.zeros(C.shape, bool)
        vup[1:] = V[1:] > V[:-1]
        prep["up4"] = B((pct >= 0.04) & vup)
        prep["dn4"] = B((pct <= -0.04) & vup)
        del pct, vup, prevC
    # ---- 移動平均（%above MA の推移と、スクリーナー用の最新スナップショット）。ローリング計算は Rust コア
    snap = {}
    with np.errstate(invalid="ignore"):
        for n in (20, 40, 50, 150, 200):
            m = FAST.rolling(C, n, n, "mean")
            if n in (20, 40, 50, 200):
                prep["above"][n] = B(C > m)
                prep["ma_valid"][n] = B(~np.isnan(m))
            if n in (50, 150, 200):
                snap[f"sma{n}"] = m[-1].copy() if nrow else np.full(ncol, np.nan)
            if n == 200:
                snap["sma200_prev"] = m[-23].copy() if nrow > 22 else np.full(ncol, np.nan)   # 約1か月前の200日線
            del m
    last = lambda a: a[-1] if nrow else np.full(ncol, np.nan)
    H = np.asfortranarray(high.to_numpy(np.float64))
    with np.errstate(invalid="ignore", divide="ignore"):
        k = min(nrow, 252)
        snap["hi52"] = last(FAST.rolling(H[nrow - k:], 252, 200, "max"))
        snap["adr"] = None
        snap["dvol50"] = last(FAST.rolling(C[max(0, nrow - 50):] * V[max(0, nrow - 50):], 50, 40, "mean"))
    v32 = None
    if vol is not None:                  # 市場全体の上昇・下落出来高用（V を使い回し、reindex をやり直さない）
        v32 = V.astype(np.float32, order="C")
        np.nan_to_num(v32, copy=False, nan=0.0)
    del V
    Lo = np.asfortranarray(low.to_numpy(np.float64))
    with np.errstate(invalid="ignore", divide="ignore"):
        snap["lo52"] = last(FAST.rolling(Lo[nrow - k:], 252, 200, "min"))
        k20 = max(0, nrow - 20)
        snap["adr"] = last(FAST.rolling(H[k20:] / Lo[k20:] - 1, 20, 15, "mean")) * 100
        screen = {
            "name": [names.get(c, "") for c in cols],
            "close": last(C),
            "chg": (C[-1] / C[-2] - 1) * 100 if nrow > 1 else np.full(ncol, np.nan),
            "sma50": snap["sma50"], "sma150": snap["sma150"], "sma200": snap["sma200"],
            "sma200_prev": snap["sma200_prev"],
            "hi52": snap["hi52"], "lo52": snap["lo52"], "adr": snap["adr"], "dvol50": snap["dvol50"],
            "rs_score": rs_score_array(C[max(0, nrow - 253):], np.float64)[-1] if nrow else np.nan,
            "spac": prep["spac"],
        }
    prep["screen"] = pd.DataFrame(screen, index=cols)
    prep["screen_date"] = close.index[-1]
    del C
    for L in PERIODS.values():
        h_ge, h_gt, valid = _vs_prev_extreme(H, L, "max")
        l_le, l_lt, _ = _vs_prev_extreme(Lo, L, "min")
        prep["valid"][L] = valid
        prep["flags"][L] = (h_ge, h_gt, l_le, l_lt)
    prep["vol"] = v32
    return prep


def counts_from(prep: dict, filters: dict | None = None) -> pd.DataFrame:
    f = {**DEFAULT_FILTERS, **(filters or {})}
    col_ok = ~prep["spac"] if f["excl_spac"] else np.ones(len(prep["spac"]), bool)
    elig = FAST.as_bool(prep["notna"]) & col_ok
    with np.errstate(invalid="ignore"):
        if f["min_price"] > 0:
            elig &= prep["prev_close"] > f["min_price"]
        if f["min_dollar_vol"] > 0 and prep["dvol"] is not None:
            elig &= prep["dvol"] > f["min_dollar_vol"]
    ad_bool = elig if f.get("ad_filter", True) else np.broadcast_to(col_ok, elig.shape)  # A/D にも株価・売買代金条件を適用するか
    eligB = FAST.Bits(elig)
    adB = eligB if f.get("ad_filter", True) else col_ok
    ac = FAST.and_count
    out = {"ADV": ac(prep["up"], adB), "DEC": ac(prep["down"], adB), "ELIGIBLE": ac(eligB)}
    if "up4" in prep:                            # 4% Breadth（株価・売買代金フィルター適用）
        out["U4"] = ac(prep["up4"], eligB)
        out["D4"] = ac(prep["dn4"], eligB)
    if prep.get("vol") is not None:              # 市場全体の上昇・下落出来高（A/D と同じ母集団）
        vol = prep["vol"]
        out["UPVOL"] = np.where(FAST.as_bool(prep["up"]) & ad_bool, vol, 0).sum(axis=1, dtype=np.float64)
        out["DNVOL"] = np.where(FAST.as_bool(prep["down"]) & ad_bool, vol, 0).sum(axis=1, dtype=np.float64)
    del elig, ad_bool
    for n in (20, 40, 50, 200):                 # %above MA 用（A/D と同じ母集団）
        if n in prep.get("above", {}):
            out[f"ABV{n}"] = ac(prep["above"][n], adB)
            out[f"MAV{n}"] = ac(prep["ma_valid"][n], adB)
    for L in PERIODS.values():
        h_ge, h_gt, l_le, l_lt = prep["flags"][L]
        is_h, is_l = (h_ge, l_le) if f["ties"] else (h_gt, l_lt)
        valid = prep["valid"][L]
        out[f"NH_{L}"] = np.where(valid, ac(is_h, eligB), np.nan)
        out[f"NL_{L}"] = np.where(valid, ac(is_l, eligB), np.nan)
    out.update(leader_counts(prep, f))
    return pd.DataFrame(out, index=prep["index"]).astype(float)


LEADER_PCT = 0.80          # リーダー = その日の RS スコアが母集団の上位 20%（RS Rating ≈ 80 以上）
BREAK_VOL = 1.5            # リーダーの 50日線割れのうち、出来高が直前50日平均のこの倍以上のものを「崩れ」と数える


def leader_counts(prep: dict, f: dict) -> dict:
    """Leader Health 用の集計（取引所ごと。リーダーの判定もその取引所の中での RS 順位）。
    LEAD = リーダーの数、LEADA{n} / LEADV{n} = そのうち n日線より上 / n日線が計算できる数（n = 20, 50）、
    LBRK = 前日は50日線より上で、当日に出来高 BREAK_VOL 倍以上で50日線を割ったリーダーの数。
    株価・SPAC フィルターだけに依存するので、その組み合わせごとに prep に保存して使い回す"""
    if "rs" not in prep or 50 not in prep.get("above", {}):
        return {}
    key = (bool(f["excl_spac"]), float(f["min_price"]))
    cache = prep.setdefault("_leaders", {})
    if key in cache:
        return cache[key]
    rs = np.array(prep["rs"], dtype=np.float32, order="C")       # コピー（母集団の外を NaN にする）
    if f["excl_spac"]:
        rs[:, prep["spac"]] = np.nan
    if f["min_price"] > 0:
        with np.errstate(invalid="ignore"):
            rs[~(prep["prev_close"] > f["min_price"])] = np.nan
    nrow = rs.shape[0]
    cnt = (~np.isnan(rs)).sum(axis=1)
    thr = np.full(nrow, np.inf, np.float32)
    ok = cnt >= 100
    if ok.any():
        with np.errstate(invalid="ignore"), warnings.catch_warnings():
            warnings.simplefilter("ignore", RuntimeWarning)
            thr[ok] = np.nanquantile(rs[ok], LEADER_PCT, axis=1)
    with np.errstate(invalid="ignore"):
        lead = rs >= thr[:, None]                                # NaN は False
    del rs
    out = {"LEAD": lead.sum(axis=1).astype(float)}
    a50 = None
    for n in (20, 50):
        a = FAST.as_bool(prep["above"][n])
        v = FAST.as_bool(prep["ma_valid"][n])
        out[f"LEADA{n}"] = (lead & a & v).sum(axis=1).astype(float)
        out[f"LEADV{n}"] = (lead & v).sum(axis=1).astype(float)
        if n == 50:
            a50, v50 = a, v
    brk = np.zeros(nrow)
    if nrow > 1:
        cross = np.zeros_like(lead)
        cross[1:] = lead[1:] & a50[:-1] & ~a50[1:] & v50[1:]
        cross[:51] = False
        ii, jj = np.nonzero(cross)
        vol = prep.get("vol")
        if vol is not None and len(ii):
            keep = np.zeros(len(ii), bool)
            off = np.arange(-50, 0)
            for s in range(0, len(ii), 20000):               # 1回に (2万件 × 50日) ずつ
                i_, j_ = ii[s:s + 20000], jj[s:s + 20000]
                win = vol[i_[:, None] + off, j_[:, None]].astype(np.float64)
                avg = win.mean(axis=1)
                keep[s:s + 20000] = (avg > 0) & (vol[i_, j_] >= BREAK_VOL * avg)
            np.add.at(brk, ii[keep], 1.0)
    out["LBRK"] = brk
    cache.clear()
    cache[key] = out
    return out


def load_prepared(exchange: str, progress=lambda s: None, force: bool = False,
                  years: int = DEFAULT_YEARS, incremental: bool = False) -> dict:
    raw = load_raw(exchange, progress, force, years, incremental)
    progress(f"Breadth[{exchange}]: preparing {raw['Close'].shape[1]} symbols…")
    prep = prepare(raw)
    progress(f"Breadth[{exchange}]: {prep['n_syms']} symbols (updated {raw['updated']:%Y-%m-%d})")
    return prep


def load_counts(exchange: str, progress=lambda s: None, force: bool = False,
                filters: dict | None = None) -> pd.DataFrame:
    return counts_from(load_prepared(exchange, progress, force), filters)


def combine(counts: dict[str, pd.DataFrame], period: str = "52 WEEKS", streak: int = 3,
            hi_thr: float = 0, lo_thr: float = 0) -> pd.DataFrame:
    """選択取引所を合算: highAndLows = ΣNH − ΣNL（Pine の highAndLows と同じ）"""
    L = PERIODS[period]
    tot = None
    for df in counts.values():
        part = df[[c for c in ("ADV", "DEC", "ELIGIBLE", f"NH_{L}", f"NL_{L}",
                               "ABV20", "MAV20", "ABV40", "MAV40", "ABV50", "MAV50", "ABV200", "MAV200", "U4", "D4",
                               "UPVOL", "DNVOL", "LEAD", "LEADA20", "LEADV20", "LEADA50", "LEADV50", "LBRK")
                   if c in df.columns]]
        tot = part if tot is None else tot.add(part, fill_value=0)
    nh, nl = tot[f"NH_{L}"], tot[f"NL_{L}"]
    net = nh - nl
    pos = (net > 0).astype(float).rolling(streak).sum() == streak
    neg = (net < 0).astype(float).rolling(streak).sum() == streak
    state = pd.Series(np.where(pos, 1.0, np.where(neg, -1.0, 0.0)), index=tot.index).where(net.notna())
    dots_hi = (nh > hi_thr).astype(float).where(net.notna()) if hi_thr > 0 else net * np.nan
    dots_lo = (nl > lo_thr).astype(float).where(net.notna()) if lo_thr > 0 else net * np.nan
    elig = tot["ELIGIBLE"] if "ELIGIBLE" in tot else net * np.nan
    out = pd.DataFrame({"AD": (tot["ADV"] - tot["DEC"]).cumsum(), "NH": nh, "NL": nl, "ELIG": elig,
                        "NHNL": net, "STATE": state, "HI_DOT": dots_hi, "LO_DOT": dots_lo,
                        "ADV": tot["ADV"], "DEC": tot["DEC"]})
    for n in (20, 40, 50, 200):
        if f"ABV{n}" in tot:
            m = tot[f"MAV{n}"]
            out[f"PCT{n}"] = (tot[f"ABV{n}"] / m.where(m > 0) * 100)
    # McClellan（銘柄数が変わっても比較できる ratio-adjusted 版）: RANA = (A−D)/(A+D)×1000
    a, d = tot["ADV"], tot["DEC"]
    rana = (a - d) / (a + d).where((a + d) > 0) * 1000
    out["MCO"] = rana.ewm(span=19, adjust=False).mean() - rana.ewm(span=39, adjust=False).mean()
    out["MCS"] = out["MCO"].cumsum()
    out["CUMNHNL"] = net.fillna(0).cumsum().where(net.notna())
    if "U4" in tot:
        u4, d4 = tot["U4"], tot["D4"]
        out["B4UP"], out["B4DN"] = u4, d4
        out["R5"] = u4.rolling(5).sum() / d4.rolling(5).sum().where(lambda x: x > 0)
        out["R10"] = u4.rolling(10).sum() / d4.rolling(10).sum().where(lambda x: x > 0)
    if "UPVOL" in tot:
        uv, dv = tot["UPVOL"], tot["DNVOL"]
        out["UPVOL"], out["DNVOL"] = uv, dv
        out["UDR"] = uv / dv.where(dv > 0)
        out["UDR10"] = uv.rolling(10).sum() / dv.rolling(10).sum().where(lambda x: x > 0)
    # Leader Health: RS 上位20% の銘柄のうち 20日線・50日線より上にある割合と、出来高を伴う50日線割れの数
    if "LEAD" in tot:
        for n in (20, 50):
            v_ = tot[f"LEADV{n}"]
            out[f"LH{n}"] = tot[f"LEADA{n}"] / v_.where(v_ >= 20) * 100
        out["LEAD"] = tot["LEAD"]
        out["LBRK"] = tot["LBRK"]
        out["LBRK5"] = tot["LBRK"].rolling(5).sum() / tot["LEAD"].where(tot["LEAD"] > 0) * 100
        # リーダーと市場全体の差。過去1年の上位25%に入ったら「狭い相場」（一部の銘柄だけが上がっている）
        if "PCT50" in out:
            sp = out["LH50"] - out["PCT50"]
            out["LHSP"] = sp
            out["LHSP_PR"] = sp.dropna().rolling(252, min_periods=126).rank(pct=True).reindex(sp.index) * 100
    # Zweig Breadth Thrust: 上昇銘柄比率の10日EMAが 10日以内に 0.40 未満 → 0.615 超
    ratio = a / (a + d).where((a + d) > 0)
    z = ratio.ewm(span=10, adjust=False).mean()
    out["ZBT"] = z
    cross = (z > 0.615) & (z.shift(1) <= 0.615)
    out["ZBT_SIG"] = (cross & (z.rolling(11, min_periods=1).min() < 0.40)).astype(float).where(z.notna())
    return out


# ------------------------------------------------------------ screener
TT_COLS = ["c>150&200", "150>200", "200 up", "50>150&200", "c>50", "≥30% off low", "≤25% off high", "RS≥70"]


def screen(preps: list[dict], filters: dict | None = None, crit: dict | None = None) -> pd.DataFrame:
    """Minervini のトレンドテンプレート + 追加条件で全銘柄を絞り込む（最新日）。
    RS Rating は母集団（株価・SPAC フィルター適用後）でのパーセンタイル 1〜99。"""
    f = {**DEFAULT_FILTERS, **(filters or {})}
    c = {"tt": True, "rs_min": 70, "min_price": 10.0, "min_dvol": 20e6, "max_off_high": 25.0,
         "min_adr": 0.0, **(crit or {})}
    frames = [p["screen"] for p in preps if "screen" in p]
    if not frames:
        return pd.DataFrame()
    df = pd.concat(frames)
    df = df[~df.index.duplicated(keep="first")]
    uni = df["rs_score"].notna() & df["close"].notna()
    if f["excl_spac"]:
        uni &= ~df["spac"].astype(bool)
    if f["min_price"] > 0:
        uni &= df["close"] > f["min_price"]
    rs = df.loc[uni, "rs_score"].rank(pct=True)
    df["rs"] = np.nan
    df.loc[uni, "rs"] = np.clip(np.ceil(rs * 99), 1, 99)
    with np.errstate(invalid="ignore", divide="ignore"):
        df["off_high"] = (1 - df["close"] / df["hi52"]) * 100
        df["off_low"] = (df["close"] / df["lo52"] - 1) * 100
        df["ext50"] = (df["close"] / df["sma50"] - 1) * 100
        conds = [
            (df["close"] > df["sma150"]) & (df["close"] > df["sma200"]),
            df["sma150"] > df["sma200"],
            df["sma200"] > df["sma200_prev"],
            (df["sma50"] > df["sma150"]) & (df["sma50"] > df["sma200"]),
            df["close"] > df["sma50"],
            df["off_low"] >= 30,
            df["off_high"] <= 25,
            df["rs"] >= 70,
        ]
    df["tt"] = sum(cc.fillna(False).astype(int) for cc in conds)
    m = uni.copy()
    if c["tt"]:
        m &= df["tt"] == len(conds)
    if c["rs_min"]:
        m &= df["rs"] >= c["rs_min"]
    if c["min_price"]:
        m &= df["close"] >= c["min_price"]
    if c["min_dvol"]:
        m &= df["dvol50"] >= c["min_dvol"]
    if c["max_off_high"] is not None and c["max_off_high"] < 100:
        m &= df["off_high"] <= c["max_off_high"]
    if c["min_adr"]:
        m &= df["adr"] >= c["min_adr"]
    out = df[m].copy()
    out.attrs["universe"] = int(uni.sum())
    return out.sort_values("rs", ascending=False)
