#!/usr/bin/env bash
# Builds the Linux release from any machine with Docker (the Mac, or GitHub's
# Linux machines for releases):
#   dist/geng-fi-linux-x86_64.tar.gz  (geng-fi, geng-fi-cli, install.sh,
#   the app menu entry and its icon)
#
#   scripts/build-linux.sh            # x86_64
#   ARCH=aarch64 scripts/build-linux.sh
#
# Runtime needs: OpenSSL 3, ALSA (PipeWire or PulseAudio provide it), libxkbcommon-x11
# or Wayland, OpenGL; all on any desktop install.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${ARCH:-x86_64}
case "$arch" in
    x86_64) platform=linux/amd64 ;;
    aarch64) platform=linux/arm64 ;;
    *) echo "ARCH must be x86_64 or aarch64" >&2; exit 1 ;;
esac
image=gengfi-linux-build:$arch
docker build -q --platform "$platform" -t "$image" packaging/linux >/dev/null
# Cargo's registry and target folder live in volumes: rebuilds are quick.
docker run --rm --platform "$platform" \
    -v "$PWD":/src:ro -v "gengfi-linux-target-$arch":/target -v "gengfi-linux-cargo-$arch":/usr/local/cargo/registry \
    -e CARGO_TARGET_DIR=/target -e GENGFI_STATS_URL="${GENGFI_STATS_URL:-}" -w /src "$image" \
    cargo build --release --locked -p gengfi-gui -p gengfi-cli \
        --config "build.rustflags=['--remap-path-prefix=/src=.','--remap-path-prefix=/usr/local/cargo=cargo']"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
dir="$stage/geng-fi"
mkdir -p "$dir" dist
id=$(docker create --platform "$platform" -v "gengfi-linux-target-$arch":/target "$image")
for bin in geng-fi geng-fi-cli; do docker cp "$id:/target/release/$bin" "$dir/$bin"; done
docker rm "$id" >/dev/null
cp packaging/linux/install.sh packaging/linux/geng-fi.desktop "$dir/"
cp assets/logo.png "$dir/geng-fi.png"
out="dist/geng-fi-linux-$arch.tar.gz"
# Neutral owner, no macOS metadata: the local user name stays out of the archive.
if tar --version | grep -q 'GNU tar'; then
    owner=(--owner=root:0 --group=root:0)
else
    owner=(--uid 0 --gid 0 --uname root --gname root --no-mac-metadata)
fi
tar "${owner[@]}" -C "$stage" -czf "$out" geng-fi
echo "$out ($(du -h "$out" | cut -f1))"
