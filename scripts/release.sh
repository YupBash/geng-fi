#!/usr/bin/env bash
# Publishes a Geng-fi release on GitHub from a Mac: the Windows executables
# (x86_64-pc-windows-gnu), the Android app, the macOS app, the Linux packages
# (x86_64 and aarch64) with install.sh, then the Scoop manifest. Every
# installed copy picks it up (automatic updates on Windows, macOS and Linux,
# the update card on Android).
#
# Everything runs at the same time: GitHub's machines build the Windows and
# Linux files (.github/workflows/release.yml) and test the same commit
# (ci.yml), while the Mac builds its own app, then the APK unless its signing
# key is in the repository's secrets. Nothing is tagged or published before
# all of it succeeded, tests included. GENGFI_MAC_ON_GITHUB=1 has GitHub build
# the Mac app too (slower: machines are scarce there). GENGFI_BUILD_ON_MAC=1
# builds everything on the Mac instead (GitHub Actions down): no tests then.
#
#   1. Bump `version` in Cargo.toml (e.g. 0.2.15 -> 0.2.16), run
#      `cargo update -w`, write what's new in release-notes/vX.Y.Z.md (the
#      apps' "What's new" window shows it: `###` headings ending in
#      "(Windows)" or "(Android)" show only on that app), and commit.
#   2. Run:  scripts/release.sh
#
# On a version already released (nothing that goes into the builds changed
# since its tag), it builds and adds only the files the release lacks: an
# APK-only release gets its .exe files, for instance.
#
# Needs the GitHub CLI signed in (`gh auth login`) and the Android build
# tools (paths below, overridable from the environment: they check the APK,
# and build it while its key isn't on GitHub). Building on the Mac also needs
# the Rust targets x86_64-pc-windows-gnu, aarch64-linux-android,
# aarch64-apple-darwin and x86_64-apple-darwin, mingw-w64 (Homebrew) and
# Docker (OrbStack).

set -euo pipefail
cd "$(dirname "$0")/.."

die() { printf '\033[31m%s\033[0m\n' "$*" >&2; exit 1; }
say() { printf '\033[35m%s\033[0m\n' "$*"; }

version=$(sed -nE 's/^version = "([^"]+)"/\1/p' Cargo.toml | head -1)
tag="v$version"
repo_slug=$(gh repo view --json nameWithOwner -q .nameWithOwner)
say "Releasing Geng-fi $tag"

[ -z "$(git status --porcelain)" ] || die 'Commit your changes first (the release is built from the last commit).'
notes_file="release-notes/$tag.md"
[ -f "$notes_file" ] || git rev-parse -q --verify "refs/tags/$tag" >/dev/null \
    || die "Write what's new in $notes_file first (the apps show it after updating)."

git fetch --tags --quiet

# What the release already has, when it is out.
have=""
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    # Completing it is fine while what goes into the builds is as tagged.
    git diff --quiet "$tag" HEAD -- . ':!scripts' ':!bucket' ':!packaging' ':!docs' ':!site' ':!README.md' ':!.github' ':!release-notes' ||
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
want_mac=0
want_linux=0
{ lacks geng-fi.exe || lacks geng-fi-cli.exe; } && want_exe=1
lacks Geng-fi-mac.zip && want_mac=1
{ lacks geng-fi-linux-x86_64.tar.gz || lacks geng-fi-linux-aarch64.tar.gz || lacks install.sh; } && want_linux=1
lacks geng-fi.apk && want_apk=1
[ $want_exe = 1 ] || [ $want_apk = 1 ] || [ $want_mac = 1 ] || [ $want_linux = 1 ] || die "$tag already has every file."

mkdir -p dist
files=()
# Address of the anonymous usage count server (docs/USAGE-STATS.md), built
# into the apps. Set GENGFI_STATS_URL to override it, or to '' for none.
export GENGFI_STATS_URL="${GENGFI_STATS_URL-https://geng-fi.nasofbm.eu/ping}"

on_mac=${GENGFI_BUILD_ON_MAC:-0}
apk_here=$want_apk
# The Mac app is built here, unless GitHub is asked to.
mac_here=0
[ "${GENGFI_MAC_ON_GITHUB:-0}" = 1 ] || mac_here=$want_mac
mac_built=0
apk_built=0

build_mac() {
    [ $mac_built = 0 ] || return 0
    scripts/build-mac.sh
    unzip -p dist/Geng-fi-mac.zip Geng-fi.app/Contents/Info.plist | grep -q "<string>$version</string>" ||
        die "Geng-fi-mac.zip isn't version $version."
    files+=(dist/Geng-fi-mac.zip)
    mac_built=1
}

export ANDROID_HOME="${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@17}"
build_apk() {
    [ $apk_built = 0 ] || return 0
    export GENGFI_KEYSTORE="${GENGFI_KEYSTORE:-$HOME/.android/geng-fi-release.jks}"
    if [ -z "${GENGFI_KEYSTORE_PASS:-}" ]; then
        GENGFI_KEYSTORE_PASS=$(cat "$HOME/.android/geng-fi-release.pass")
        export GENGFI_KEYSTORE_PASS
    fi
    bash crates/gengfi-mobile/build-apk.sh
    apk_built=1
}

# Waits for the tests of commit $1 on GitHub; stops the release if they fail.
wait_for_tests() {
    local run="" state="" misses=0
    for _ in $(seq 40); do
        run=$(gh run list --workflow ci.yml --commit "$1" -L 5 --json databaseId,conclusion \
            -q '[.[] | select(.conclusion != "cancelled")][0].databaseId // ""') || run=""
        [ -n "$run" ] && break
        sleep 5
    done
    [ -n "$run" ] || die "No tests ran on GitHub for $1: start them with \`gh workflow run ci.yml\`, then run this again."
    say "Waiting for the tests: https://github.com/$repo_slug/actions/runs/$run"
    while :; do
        if state=$(gh run view "$run" --json status,conclusion -q '.status + " " + .conclusion' 2>/dev/null); then
            misses=0
            [[ $state == completed* ]] && break
        else
            misses=$((misses + 1))
            [ $misses -lt 40 ] || die "Can't reach GitHub to follow the tests."
        fi
        sleep 15
    done
    [ "$state" = "completed success" ] || die "The tests failed on GitHub ($state): nothing was published."
}

# ---- On GitHub -----------------------------------------------------------------
if [ "$on_mac" != 1 ]; then
    only=""
    [ $want_exe = 1 ] && only="$only exe"
    [ $want_mac = 1 ] && [ $mac_here = 0 ] && only="$only mac"
    [ $want_linux = 1 ] && only="$only linux"
    [ $want_apk = 1 ] && only="$only apk"
    # Only the Mac app is missing: an empty list would mean everything.
    if [ -z "$only" ]; then
        only=" mac"
        mac_here=0
    fi
    only=${only# }
    # GitHub builds the pushed commit.
    git push -q origin HEAD
    head=$(git rev-parse HEAD)
    id="$tag $(date +%s)"
    say "Building on GitHub: $only"
    gh workflow run release.yml --ref "$(git rev-parse --abbrev-ref HEAD)" \
        -f id="$id" -f only="$only" -f stats_url="$GENGFI_STATS_URL"
    run=""
    for _ in $(seq 60); do
        run=$(gh run list --workflow release.yml --event workflow_dispatch -L 20 --json databaseId,displayTitle \
            -q ".[] | select(.displayTitle == \"Release builds $id\") | .databaseId" | head -1) || run=""
        [ -n "$run" ] && break
        sleep 3
    done
    [ -n "$run" ] || die "The build on GitHub didn't start (see the repository's Actions tab)."
    run_url="https://github.com/$repo_slug/actions/runs/$run"
    # A read that fails (network hiccup) is retried, like the wait below.
    built=""
    for _ in $(seq 20); do
        built=$(gh run view "$run" --json headSha -q .headSha 2>/dev/null) && break
        sleep 15
    done
    [ -n "$built" ] || die "Can't reach GitHub to check the build: $run_url"
    [ "$built" = "$head" ] || die "GitHub builds $built, not $head: release stopped ($run_url)."
    # Meanwhile, one after the other so that the Mac doesn't overheat.
    [ $mac_here = 1 ] && build_mac
    if [ $want_apk = 1 ] && ! gh secret list --json name -q '.[].name' | grep -qx GENGFI_KEYSTORE_B64; then
        build_apk
    fi
    say "Waiting for $run_url"
    # Polled rather than `gh run watch`, which gives up on the first network
    # hiccup and then looks like a failed build: a read that fails is retried.
    state=""
    misses=0
    while :; do
        if state=$(gh run view "$run" --json status,conclusion -q '.status + " " + .conclusion' 2>/dev/null); then
            misses=0
            [[ $state == completed* ]] && break
        else
            misses=$((misses + 1))
            [ $misses -lt 20 ] || die "Can't reach GitHub to follow the build: $run_url"
        fi
        sleep 15
    done
    if [ "$state" != "completed success" ]; then
        # GitHub sometimes finds no macOS machine for a while and cancels that
        # job: this Mac then builds the app itself. Anything else stops here.
        jobs=$(gh run view "$run" --json jobs -q '.jobs[] | .name + "=" + .conclusion') ||
            die "The build on GitHub failed ($state): $run_url"
        if [ $want_mac = 1 ] && grep -qx 'mac=cancelled' <<<"$jobs" && ! grep -v '^mac=' <<<"$jobs" | grep -qv '=success$'; then
            say "GitHub's Mac build was cancelled (no macOS machine): building the Mac app on this Mac."
            build_mac
            mac_here=1
        else
            die "The build on GitHub failed ($state): $run_url"
        fi
    fi
    got=$(mktemp -d)
    trap 'rm -rf "$got"' EXIT
    # A download cut by the network is tried again from scratch.
    for attempt in 1 2 3 4 5; do
        rm -rf "${got:?}"/*
        gh run download "$run" -D "$got" && break
        [ $attempt -lt 5 ] || die "Can't download the build's files from GitHub: $run_url"
        say "Download failed: trying again in 30 s."
        sleep 30
    done
    take() { # artifact file: the downloaded file, into dist/
        [ -f "$got/$1/$2" ] || die "GitHub's build has no $2 ($run_url)."
        cp "$got/$1/$2" "dist/$2"
        files+=("dist/$2")
    }
    if [ $want_exe = 1 ]; then
        for exe in geng-fi.exe geng-fi-cli.exe; do
            take exe "$exe"
            [ "$(head -c 2 "dist/$exe")" = MZ ] || die "$exe isn't a Windows program."
        done
    fi
    if [ $want_mac = 1 ] && [ $mac_here = 0 ]; then
        take mac Geng-fi-mac.zip
        unzip -p dist/Geng-fi-mac.zip Geng-fi.app/Contents/Info.plist | grep -q "<string>$version</string>" ||
            die "Geng-fi-mac.zip isn't version $version."
    fi
    if [ $want_linux = 1 ]; then
        for arch in x86_64 aarch64; do take "linux-$arch" "geng-fi-linux-$arch.tar.gz"; done
        cp packaging/install.sh dist/install.sh
        files+=(dist/install.sh)
    fi
    if [ $want_apk = 1 ] && [ -f "$got/apk/geng-fi.apk" ]; then
        cp "$got/apk/geng-fi.apk" target/geng-fi.apk
        apk_here=0
    elif [ $want_apk = 1 ]; then
        build_apk
        apk_here=0
    fi
    wait_for_tests "$head"
fi

# ---- Windows -------------------------------------------------------------------
if [ "$on_mac" = 1 ] && [ $want_exe = 1 ]; then
    triple=x86_64-pc-windows-gnu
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

# ---- macOS ---------------------------------------------------------------------
if { [ "$on_mac" = 1 ] || [ $mac_here = 1 ]; } && [ $want_mac = 1 ]; then
    build_mac
fi

# ---- Linux ---------------------------------------------------------------------
if [ "$on_mac" = 1 ] && [ $want_linux = 1 ]; then
    for arch in x86_64 aarch64; do
        ARCH=$arch scripts/build-linux.sh
        files+=("dist/geng-fi-linux-$arch.tar.gz")
    done
    # The one-line installer for macOS and Linux (README).
    cp packaging/install.sh dist/install.sh
    files+=(dist/install.sh)
fi

# ---- Android -------------------------------------------------------------------
if [ $want_apk = 1 ]; then
    [ $apk_here = 1 ] && build_apk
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

**Android:** download [geng-fi.apk](https://github.com/$repo_slug/releases/download/$tag/geng-fi.apk). Already installed? The app offers the update.

**macOS and Linux:** in a terminal, \`curl -fsSL https://github.com/$repo_slug/releases/download/$tag/install.sh | sh\` (run it again to update). On a Mac you can also download [Geng-fi-mac.zip](https://github.com/$repo_slug/releases/download/$tag/Geng-fi-mac.zip) (Apple Silicon and Intel), open it and move Geng-fi to Applications.

$(cat "$notes_file")"
    gh release create "$tag" "${files[@]}" --title "Geng-fi $version" --notes "$notes"
else
    gh release upload "$tag" "${files[@]}"
fi

# ---- Scoop ---------------------------------------------------------------------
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
EOF
    git add bucket/geng-fi.json
    git commit -q -m "Scoop: $version"
    git push origin HEAD
fi

printf '\033[32mDone: %s is live.\033[0m\n' "$tag"
