#!/bin/sh
# Installs Geng-fi for the current user (no root): ~/.local/bin, the app
# menu entry and its icon. Run it again to update; remove with --uninstall.
set -e
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps"
if [ "$1" = "--uninstall" ]; then
    rm -f "$bin/geng-fi" "$bin/geng-fi-cli" "$apps/geng-fi.desktop" "$apps/geng-fi-links.desktop" "$icons/geng-fi.png"
    echo "Geng-fi removed (your settings stay in ~/.config/Geng-fi and ~/.local/share/Geng-fi)."
    exit 0
fi
mkdir -p "$bin" "$apps" "$icons"
install -m 755 "$here/geng-fi" "$here/geng-fi-cli" "$bin/"
install -m 644 "$here/geng-fi.desktop" "$apps/"
install -m 644 "$here/geng-fi.png" "$icons/"
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" 2>/dev/null || true
# "Listen on Geng-fi" links (gengfi://) open the app.
rm -f "$apps/geng-fi-links.desktop"
command -v xdg-mime >/dev/null && xdg-mime default geng-fi.desktop x-scheme-handler/gengfi 2>/dev/null || true
echo "Geng-fi installed: find it in your app menu, or run geng-fi."
case ":$PATH:" in *":$bin:"*) ;; *) echo "(Add $bin to your PATH to run it from a terminal.)" ;; esac
