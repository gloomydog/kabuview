"""株価データの CSV / TSV 書き出し（GUI 非依存）"""
from __future__ import annotations

from pathlib import Path

import pandas as pd

from . import data as D


def frame_for_export(df: pd.DataFrame, tf: str, start=None, end=None) -> pd.DataFrame:
    if start is not None:
        df = df[df.index >= start]
    if end is not None:
        df = df[df.index < end + pd.Timedelta(days=1)]
    fmt = "%Y-%m-%d %H:%M" if tf in D.INTRADAY else "%Y-%m-%d"
    out = df[["Open", "High", "Low", "Close", "Volume"]].copy()
    out.insert(0, "Date", out.index.strftime(fmt))
    out["Volume"] = out["Volume"].round().astype("int64")
    return out.reset_index(drop=True)


def export_prices(symbols, tfs, folder, combined: bool, sep: str, start=None, end=None,
                  demo: bool = False, progress=lambda m: None, workers: int = 4) -> dict:
    from concurrent.futures import ThreadPoolExecutor
    folder = Path(folder).expanduser()
    folder.mkdir(parents=True, exist_ok=True)
    ext = "tsv" if sep == "\t" else "csv"
    jobs = [(sym, tf) for sym in symbols for tf in tfs]
    fetch = D.synthetic_prices if demo else D.fetch_prices

    def one(job):
        sym, tf = job
        try:
            return job, frame_for_export(fetch(sym, tf), tf, start, end), None
        except Exception as e:
            return job, None, f"{sym} {tf}: {e}"

    files, failed, parts = [], [], {}
    with ThreadPoolExecutor(max_workers=max(1, workers)) as ex:
        for k, ((sym, tf), out, err) in enumerate(ex.map(one, jobs), 1):
            progress(f"Exporting {sym} {tf} ({k}/{len(jobs)})…")
            if err:
                failed.append(err)
            elif combined:
                out.insert(0, "Timeframe", tf)
                out.insert(0, "Symbol", sym)
                parts[(sym, tf)] = out
            else:
                fn = folder / f"{sym.replace('/', '_')}_{tf}.{ext}"
                out.to_csv(fn, index=False, sep=sep, float_format="%.4f")
                files.append(str(fn))
    if combined and parts:
        fn = folder / f"prices_{pd.Timestamp.now():%Y%m%d_%H%M}.{ext}"
        pd.concat([parts[j] for j in jobs if j in parts], ignore_index=True).to_csv(
            fn, index=False, sep=sep, float_format="%.4f")
        files.append(str(fn))
    return {"files": files, "failed": failed}
