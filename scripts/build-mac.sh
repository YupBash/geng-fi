#!/usr/bin/env bash
# Builds the macOS app on a Mac: dist/Geng-fi-mac.zip holds Geng-fi.app, one
# executable for Apple Silicon and Intel Macs (macOS 11 or later).
#
#   scripts/build-mac.sh
#
# Needs the Rust targets aarch64-apple-darwin and x86_64-apple-darwin, and
# the Xcode command-line tools (lipo, codesign). The app is signed ad hoc
# (no Apple developer account): installed with install.sh it opens like any
# app; downloaded with a browser, macOS asks once to allow it (see README).
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -nE 's/^version = "([^"]+)"/\1/p' Cargo.toml | head -1)
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
for triple in aarch64-apple-darwin x86_64-apple-darwin; do
    # Keep local folder names (user name, project path) out of the executable.
    remap="target.$triple.rustflags=['--remap-path-prefix=$HOME=~','--remap-path-prefix=$cargo_home=cargo','--remap-path-prefix=$PWD=geng-fi']"
    MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked --target "$triple" -p gengfi-gui -p gengfi-cli --config "$remap"
done
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/Geng-fi.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for bin in geng-fi geng-fi-cli; do
    lipo -create -output "$app/Contents/MacOS/$bin" \
        "target/aarch64-apple-darwin/release/$bin" "target/x86_64-apple-darwin/release/$bin"
    if LC_ALL=C grep -aq "$HOME" "$app/Contents/MacOS/$bin"; then
        echo "$bin still contains the local home folder: stopped." >&2
        exit 1
    fi
done
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp packaging/macos/AppIcon.icns "$app/Contents/Resources/"
codesign --force --deep --sign - "$app"
mkdir -p dist
out="dist/Geng-fi-mac.zip"
rm -f "$out"
ditto -c -k --norsrc --noextattr --noacl --keepParent "$app" "$out"
echo "$out ($(du -h "$out" | cut -f1))"
