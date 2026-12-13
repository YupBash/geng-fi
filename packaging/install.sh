#!/bin/sh
# Installs or updates Geng-fi on Linux or macOS, for the current user:
#
#   curl -fsSL https://github.com/YupBash/geng-fi/releases/latest/download/install.sh | sh
#
# Linux: ~/.local/bin and the app menu. macOS: Geng-fi in Applications.
# Run it again to update. Remove: `sh install.sh --uninstall`.
set -eu
base="${GENGFI_DOWNLOADS:-https://github.com/YupBash/geng-fi/releases/latest/download}"
say() { printf '%s\n' "$*"; }
die() { printf 'Geng-fi: %s\n' "$*" >&2; exit 1; }
command -v curl >/dev/null || die "curl is needed."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$(uname -s)" in
Linux)
    case "$(uname -m)" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) die "no Linux build for $(uname -m) (x86_64 and aarch64 only)." ;;
    esac
    if [ "${1:-}" = "--uninstall" ]; then
        curl -fsSL "$base/geng-fi-linux-$arch.tar.gz" | tar -xz -C "$tmp"
        sh "$tmp/geng-fi/install.sh" --uninstall
        exit 0
    fi
    say "Downloading Geng-fi for Linux ($arch)…"
    curl -fL --progress-bar "$base/geng-fi-linux-$arch.tar.gz" | tar -xz -C "$tmp"
    sh "$tmp/geng-fi/install.sh"
    ;;
Darwin)
    # /Applications when it can be written to, else ~/Applications.
    apps=/Applications
    [ -w "$apps" ] || apps="$HOME/Applications"
    if [ "${1:-}" = "--uninstall" ]; then
        rm -rf "$apps/Geng-fi.app" "$HOME/.local/bin/geng-fi-cli"
        say "Geng-fi removed (your settings stay in ~/Library/Application Support/Geng-fi)."
        exit 0
    fi
    say "Downloading Geng-fi for macOS…"
    curl -fL --progress-bar -o "$tmp/geng-fi.zip" "$base/Geng-fi-mac.zip"
    ditto -x -k "$tmp/geng-fi.zip" "$tmp"
    # An open Geng-fi is closed first, then opened again with the new version.
    if pgrep -xq geng-fi; then
        osascript -e 'quit app "Geng-fi"' >/dev/null 2>&1 || true
        sleep 2
        pkill -x geng-fi 2>/dev/null || true
    fi
    mkdir -p "$apps"
    rm -rf "$apps/Geng-fi.app"
    mv "$tmp/Geng-fi.app" "$apps/"
    # Downloaded by curl, the app carries no quarantine: it opens like any other.
    xattr -dr com.apple.quarantine "$apps/Geng-fi.app" 2>/dev/null || true
    say "Geng-fi installed in $apps."
    open "$apps/Geng-fi.app"
    ;;
*)
    die "this installer is for Linux and macOS. On Windows: https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe"
    ;;
esac
