#!/usr/bin/env bash
# アプリメニューとデスクトップに KabuView のアイコンを登録する（ユーザー領域のみ、sudo 不要）
# フォルダを移動したら、もう一度実行すればパスが更新される。解除は uninstall.sh
#
#   ./install_desktop.sh             アプリメニュー + デスクトップ
#   ./install_desktop.sh --menu-only アプリメニューだけ
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"

MENU_ONLY=0
case "${1:-}" in
  "") ;;
  --menu-only) MENU_ONLY=1 ;;
  -h|--help) sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
esac

install -Dm644 "$APP_DIR/assets/kabuview.png" "$DATA/icons/hicolor/512x512/apps/kabuview.png"
rm -f "$DATA/icons/hicolor/scalable/apps/kabuview.svg"   # 旧アイコン。残っているとこちらが優先される

# ファイル名はウィンドウの app_id（KabuView）に合わせる。Wayland のタスクバーはこれでアイコンを探す
entry="$DATA/applications/KabuView.desktop"
mkdir -p "$(dirname "$entry")"
cat > "$entry" <<EOF
[Desktop Entry]
Type=Application
Name=KabuView
GenericName=Stock Charts
GenericName[ja]=株式チャート
Comment=Stock charting and market breadth
Comment[ja]=株式チャートと市場の地合い（Breadth）
Exec="$APP_DIR/run.sh"
Icon=kabuview
Terminal=false
Categories=Office;Finance;
Keywords=stock;chart;trading;株;チャート;
StartupWMClass=KabuView
EOF
echo "登録: $entry"

if [ "$MENU_ONLY" -eq 0 ]; then
  desk="$(xdg-user-dir DESKTOP 2>/dev/null || true)"
  desk="${desk:-$HOME/Desktop}"
  # デスクトップフォルダが無効な環境では xdg-user-dir が HOME を返す
  if [ -d "$desk" ] && [ "${desk%/}" != "$HOME" ]; then
    install -m755 "$entry" "$desk/KabuView.desktop"   # 実行権がないと起動前に確認が出る
    echo "登録: $desk/KabuView.desktop"
  fi
fi

# 一覧・アイコンのキャッシュ更新（無くても動く）
update-desktop-database "$DATA/applications" 2>/dev/null || true
touch "$DATA/icons/hicolor"
gtk-update-icon-cache -qtf "$DATA/icons/hicolor" 2>/dev/null || true
