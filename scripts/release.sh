#!/usr/bin/env bash
# Publishes a Geng-fi release on GitHub from a Mac: the Windows executables
# (cross-built for x86_64-pc-windows-gnu), the Android app, then the Scoop
# and Chocolatey manifests. Every installed copy picks it up (automatic
# updates on Windows, the update card on Android).
#
#   1. Bump `version` in Cargo.toml (e.g. 0.2.15 -> 0.2.16), run
#      `cargo update -w`, and commit.
#   2. Run:  scripts/release.sh
#
# On a version already released (nothing that goes into the builds changed
# since its tag), it builds and adds only the files the release lacks: an
# APK-only release gets its .exe files, for instance.
#
# Needs the GitHub CLI signed in (`gh auth login`), the Rust targets
# x86_64-pc-windows-gnu and aarch64-linux-android, mingw-w64 (Homebrew), and
# the Android build tools (paths below, overridable from the environment).

set -euo pipefail
cd "$(dirname "$0")/.."

die() { printf '\033[31m%s\033[0m\n' "$*" >&2; exit 1; }
say() { printf '\033[35m%s\033[0m\n' "$*"; }

version=$(sed -nE 's/^version = "([^"]+)"/\1/p' Cargo.toml | head -1)
tag="v$version"
repo_slug=$(gh repo view --json nameWithOwner -q .nameWithOwner)
say "Releasing Geng-fi $tag"

[ -z "$(git status --porcelain)" ] || die 'Commit your changes first (the release is built from the last commit).'
git fetch --tags --quiet

# What the release already has, when it is out.
have=""
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    # Completing it is fine while what goes into the builds is as tagged.
    git diff --quiet "$tag" HEAD -- . ':!scripts' ':!bucket' ':!packaging' ':!docs' ':!site' ':!README.md' ':!.github' ||
        die "The code changed since $tag: bump the version in Cargo.toml."
    if have=$(gh release view "$tag" --json assets -q '.assets[].name' 2>/dev/null); then
        say "$tag is out already; adding what it lacks."
    else
        have=""
    fi
    tagged=1
else
    tagged=0
fi
lacks() { ! grep -qx "$1" <<<"$have"; }

want_exe=0
want_apk=0
{ lacks geng-fi.exe || lacks geng-fi-cli.exe; } && want_exe=1
lacks geng-fi.apk && want_apk=1
[ $want_exe = 1 ] || [ $want_apk = 1 ] || die "$tag already has every file."

mkdir -p dist
files=()

# ---- Windows -------------------------------------------------------------------
if [ $want_exe = 1 ]; then
    triple=x86_64-pc-windows-gnu
    # Address of the anonymous usage count server (docs/USAGE-STATS.md), built
    # into geng-fi.exe. Set GENGFI_STATS_URL to override it, or to '' for none.
    export GENGFI_STATS_URL="${GENGFI_STATS_URL-https://geng-fi.nasofbm.eu/ping}"
    [ -n "$GENGFI_STATS_URL" ] || say 'GENGFI_STATS_URL is empty: this release will not report the usage count.'
    if [ -z "${GENGFI_LASTFM_KEY:-}" ] || [ -z "${GENGFI_LASTFM_SECRET:-}" ]; then
        say 'GENGFI_LASTFM_KEY / GENGFI_LASTFM_SECRET are not set: Last.fm scrobbling needs a key in config.toml.'
    fi
    # Keep local folder names (user name, project path, cargo cache) out of
    # the executables: source paths are embedded for error messages.
    cargo_home="${CARGO_HOME:-$HOME/.cargo}"
    remap="target.$triple.rustflags=['--remap-path-prefix=$HOME=~','--remap-path-prefix=$cargo_home=cargo','--remap-path-prefix=$PWD=geng-fi']"
    cargo build --release --locked --target "$triple" -p gengfi-gui -p gengfi-cli --config "$remap"
    for exe in geng-fi.exe geng-fi-cli.exe; do
        path="target/$triple/release/$exe"
        if LC_ALL=C grep -aq "$HOME" "$path"; then die "$exe still contains the local home folder: release stopped."; fi
        # Every import must be bound by the Windows loader (see gengfi-daemon's pecheck).
        GENGFI_PECHECK_EXE="$PWD/$path" cargo test -q --locked -p gengfi-daemon --lib other_exe -- --ignored >/dev/null ||
            die "$exe has imports Windows would never bind: release stopped."
        cp "$path" "dist/$exe"
        files+=("dist/$exe")
    done
fi

# ---- Android -------------------------------------------------------------------
if [ $want_apk = 1 ]; then
    export ANDROID_HOME="${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
    export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@17}"
    export GENGFI_KEYSTORE="${GENGFI_KEYSTORE:-$HOME/.android/geng-fi-release.jks}"
    if [ -z "${GENGFI_KEYSTORE_PASS:-}" ]; then
        GENGFI_KEYSTORE_PASS=$(cat "$HOME/.android/geng-fi-release.pass")
        export GENGFI_KEYSTORE_PASS
    fi
    bash crates/gengfi-mobile/build-apk.sh
    build_tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
    # In-app updates need the same signing certificate as before.
    cert=$("$build_tools/apksigner" verify --print-certs target/geng-fi.apk | sed -nE 's/.*SHA-256 digest: ([0-9a-f]+)/\1/p' | head -1)
    [ "$cert" = 6ea36607078b03897fc811d96545ae1a4e4f735643d7040f52dd1f2dd1e94fa4 ] ||
        die "geng-fi.apk is signed with another certificate ($cert): phones could not update to it."
    apk_version=$("$build_tools/aapt2" dump badging target/geng-fi.apk | sed -nE "s/.*versionName='([^']+)'.*/\1/p")
    [ "$apk_version" = "$version" ] || die "geng-fi.apk says $apk_version, not $version."
    cp target/geng-fi.apk dist/geng-fi.apk
    files+=(dist/geng-fi.apk)
fi

# ---- GitHub --------------------------------------------------------------------
if [ $tagged = 0 ]; then
    git tag -a "$tag" -m "Geng-fi $version"
fi
git push origin HEAD --follow-tags

if [ -z "$have" ]; then
    notes="**Windows:** download [geng-fi.exe](https://github.com/$repo_slug/releases/download/$tag/geng-fi.exe) and run it. Already installed? Geng-fi updates itself at its next start.

\`geng-fi-cli.exe\` is the optional command-line remote (put it next to geng-fi.exe).

**Android:** download [geng-fi.apk](https://github.com/$repo_slug/releases/download/$tag/geng-fi.apk). Already installed? The app offers the update."
    gh release create "$tag" "${files[@]}" --title "Geng-fi $version" --notes "$notes" --generate-notes
else
    gh release upload "$tag" "${files[@]}"
fi

# ---- Scoop and Chocolatey ------------------------------------------------------
if [ $want_exe = 1 ]; then
    gui_hash=$(shasum -a 256 dist/geng-fi.exe | cut -d' ' -f1)
    cli_hash=$(shasum -a 256 dist/geng-fi-cli.exe | cut -d' ' -f1)
    python3 - "$version" "$gui_hash" "$cli_hash" <<'EOF'
import re, sys
version, gui, cli = sys.argv[1:]
def edit(path, *subs):
    text = open(path, encoding="utf-8", newline="").read()
    for pattern, repl in subs:
        text, n = re.subn(pattern, repl, text, count=1, flags=re.S)
        if n != 1:
            sys.exit(f"{path}: {pattern!r} not found")
    open(path, "w", encoding="utf-8", newline="").write(text)
edit("bucket/geng-fi.json",
     (r'"version": "[^"]+"', f'"version": "{version}"'),
     (r'download/v[^/]+/geng-fi\.exe"', f'download/v{version}/geng-fi.exe"'),
     (r'download/v[^/]+/geng-fi-cli\.exe"', f'download/v{version}/geng-fi-cli.exe"'),
     (r'"hash": \[\s*"[0-9a-f]+",\s*"[0-9a-f]+"', f'"hash": [\n        "{gui}",\n        "{cli}"'))
edit("packaging/chocolatey/geng-fi.nuspec",
     (r"<version>[^<]+</version>", f"<version>{version}</version>"),
     (r"releases/tag/v[^<]+</releaseNotes>", f"releases/tag/v{version}</releaseNotes>"))
edit("packaging/chocolatey/tools/chocolateyinstall.ps1",
     (r"\$version = '[^']+'", f"$version = '{version}'"),
     (r"(Name = 'geng-fi\.exe'; Sha256 = ')[0-9a-f]+", rf"\g<1>{gui}"),
     (r"(Name = 'geng-fi-cli\.exe'; Sha256 = ')[0-9a-f]+", rf"\g<1>{cli}"))
EOF
    git add bucket/geng-fi.json packaging/chocolatey
    git commit -q -m "Scoop and Chocolatey: $version"
    git push origin HEAD
fi

printf '\033[32mDone: %s is live.\033[0m\n' "$tag"
