#!/usr/bin/env bash
# KabuView のアンインストール。キャッシュ・設定・保存データ・スクリーンショット・.venv・ビルド成果物を消す
#
#   ./uninstall.sh                     消す対象を一覧表示して確認してから削除
#   ./uninstall.sh -y                  確認なしで削除
#   ./uninstall.sh --dry-run           消す対象を表示するだけ（何も消さない）
#   ./uninstall.sh --keep-config       設定・描画・ウォッチリスト・予想 EPS は残す（キャッシュとアプリだけ消す）
#   ./uninstall.sh --keep-screenshots  ~/Pictures/KabuView は残す
#   ./uninstall.sh --yfinance-cache    yfinance 共通のキャッシュ（~/.cache/py-yfinance）も消す
#   ./uninstall.sh --purge             このフォルダ（ソースごと）も消す
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

YES=0 DRY=0 KEEP_CONFIG=0 KEEP_SHOTS=0 YF=0 PURGE=0
for a in "$@"; do
  case "$a" in
    -y|--yes) YES=1 ;;
    -n|--dry-run) DRY=1 ;;
    --keep-config) KEEP_CONFIG=1 ;;
    --keep-screenshots) KEEP_SHOTS=1 ;;
    --yfinance-cache) YF=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a (see --help)" >&2; exit 2 ;;
  esac
done

: "${HOME:?HOME is not set}"

# --- 消す対象 ---------------------------------------------------------------
# 旧名 miniview の場所も念のため含める
targets=(
  "$HOME/.cache/kabuview"            # 株価・決算・Breadth・銘柄一覧などのキャッシュ
  "$HOME/.cache/miniview"
)
# install_desktop.sh が作ったアイコンとランチャー
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
DESK="$(xdg-user-dir DESKTOP 2>/dev/null || true)"
targets+=(
  "$DATA/applications/KabuView.desktop"
  "$DATA/icons/hicolor/512x512/apps/kabuview.png"
  "$DATA/icons/hicolor/scalable/apps/kabuview.svg"
  "${DESK:-$HOME/Desktop}/KabuView.desktop"
)
if [ "$KEEP_CONFIG" -eq 0 ]; then
  targets+=(
    "$HOME/.config/kabuview"         # 設定・描画・ウォッチリスト・NAAIM・テーマ
    "$HOME/.config/miniview"
    "$HOME/.local/share/kabuview"    # 保存した予想 EPS（取り直せない）
    "$HOME/.local/share/miniview"
  )
fi
if [ "$KEEP_SHOTS" -eq 0 ]; then
  targets+=("$HOME/Pictures/KabuView" "$HOME/Pictures/MiniView")
fi
[ "$YF" -eq 1 ] && targets+=("$HOME/.cache/py-yfinance")

if [ "$PURGE" -eq 1 ]; then
  targets+=("$APP_DIR")
else
  # アプリ本体のうち再生成できるもの（ソースとコミット済みのバイナリは残す）
  targets+=(
    "$APP_DIR/.venv"
    "$APP_DIR/rs/target"
    "$APP_DIR/rust/mvcore/target"
  )
  while IFS= read -r -d '' d; do targets+=("$d"); done \
    < <(find "$APP_DIR" -path "$APP_DIR/.git" -prune -o -path "$APP_DIR/.venv" -prune \
             -o -type d -name __pycache__ -print0 2>/dev/null)
fi

# 安全確認: HOME 直下や / を消さない
for t in "${targets[@]}"; do
  case "$t" in
    ""|"/"|"$HOME"|"$HOME/"|"$HOME/.cache"|"$HOME/.config"|"$HOME/.local"|"$HOME/.local/share"|"$HOME/Pictures")
      echo "refusing to remove: '$t'" >&2; exit 1 ;;
  esac
done

existing=()
for t in "${targets[@]}"; do
  [ -e "$t" ] || [ -L "$t" ] && existing+=("$t")
done

if [ "${#existing[@]}" -eq 0 ]; then
  echo "消すものはありません。"
  exit 0
fi

echo "以下を削除します:"
for t in "${existing[@]}"; do
  printf '  %-8s %s\n' "$(du -sh -- "$t" 2>/dev/null | cut -f1)" "$t"
done
if [ "$KEEP_CONFIG" -eq 0 ]; then
  echo
  echo "注意: 設定・描画・ウォッチリスト・保存した予想 EPS も消えます（--keep-config で残せます）。"
fi
[ "$PURGE" -eq 1 ] && echo "注意: --purge により $APP_DIR（ソースと .git を含む）も消えます。"

if [ "$DRY" -eq 1 ]; then
  echo; echo "(dry-run: 何も削除していません)"
  exit 0
fi

if [ "$YES" -eq 0 ]; then
  echo
  read -r -p "削除しますか？ [y/N] " ans
  case "$ans" in y|Y|yes|YES) ;; *) echo "中止しました。"; exit 1 ;; esac
fi

# --- 起動中のアプリを止める ---------------------------------------------------
stop() {
  local pat="$1"
  if pgrep -f -- "$pat" >/dev/null 2>&1; then
    echo "停止: $pat"
    pkill -TERM -f -- "$pat" || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      pgrep -f -- "$pat" >/dev/null 2>&1 || return 0
      sleep 0.3
    done
    pkill -KILL -f -- "$pat" || true
  fi
}
stop "$APP_DIR/bin/kabuview-rs"
stop "$APP_DIR/rs/target/release/kabuview-rs"
stop "kabuview-rs"
stop "-m kabuview.server"

# --- 削除 ---------------------------------------------------------------------
for t in "${existing[@]}"; do
  rm -rf -- "$t"
  echo "削除: $t"
done

echo
echo "アンインストールしました。"
if [ "$PURGE" -eq 0 ]; then
  echo "ソース一式は $APP_DIR に残っています（フォルダごと消すには --purge）。"
  echo "再セットアップ: python3 -m venv .venv && .venv/bin/pip install -r requirements.txt"
fi
