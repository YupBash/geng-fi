#!/bin/sh
# Builds geng-fi.apk (arm64 phones) without Gradle: the Rust library with
# cargo-ndk, the Java part with javac + d8, resources with aapt2, then
# zipalign and apksigner from the Android SDK build-tools.
#
#   ANDROID_HOME=... ANDROID_NDK_HOME=... JAVA_HOME=... ./build-apk.sh [out.apk]
#
# Signing: $GENGFI_KEYSTORE (+ $GENGFI_KEYSTORE_PASS), else the standard
# Android debug key (~/.android/debug.keystore, created if missing).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${1:-"$root/target/geng-fi.apk"}
: "${ANDROID_HOME:?set ANDROID_HOME}"
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
platform="$ANDROID_HOME/platforms/android-35/android.jar"
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
java_bin=${JAVA_HOME:+$JAVA_HOME/bin/}
work="$root/target/apk-build"
rm -rf "$work" && mkdir -p "$work/classes" "$work/res" "$work/lib/arm64-v8a"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
code=$(echo "$version" | awk -F. '{ print $1 * 10000 + $2 * 100 + $3 }')

echo "== Rust ($version)"
# winit lets a process build one event loop, ever. On Android the process
# outlives the window while music plays (the playback service), and reopening
# Geng-fi builds a new one: build against a copy of winit that allows it
winit_version=$(awk '/^name = "winit"$/ { getline; sub(/version = "/, ""); sub(/"/, ""); print; exit }' "$root/Cargo.lock")
winit_src=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"winit-$winit_version" | head -1)
winit_copy="$root/target/winit-android"
rm -rf "$winit_copy" && cp -R "$winit_src" "$winit_copy" && chmod -R u+w "$winit_copy"
sed -i.bak 's/if EVENT_LOOP_CREATED.swap(true, Ordering::Relaxed) {/if EVENT_LOOP_CREATED.swap(true, Ordering::Relaxed) \&\& !cfg!(target_os = "android") {/' \
    "$winit_copy/src/event_loop.rs"
# ...and the old window's loop must end when Android closes it (winit only logs it).
perl -0pi -e 's/(warn!\("TODO: forward onDestroy notification to application"\);)/$1 self.window_target.p.exit();/' \
    "$winit_copy/src/platform_impl/android/mod.rs"
# ...and the buttons of a headset go to Android (so to the playback service):
# winit takes every key but the volume ones, for nothing.
perl -0pi -e 's/Keycode::VolumeUp \| Keycode::VolumeDown \| Keycode::VolumeMute\n/Keycode::VolumeUp | Keycode::VolumeDown | Keycode::VolumeMute\n                    | Keycode::Headsethook | Keycode::MediaPlayPause | Keycode::MediaPlay | Keycode::MediaPause\n                    | Keycode::MediaNext | Keycode::MediaPrevious | Keycode::MediaStop\n/' \
    "$winit_copy/src/platform_impl/android/mod.rs"
grep -q 'cfg!(target_os = "android")' "$winit_copy/src/event_loop.rs" \
    && grep -q 'Keycode::Headsethook' "$winit_copy/src/platform_impl/android/mod.rs" \
    && grep -q 'application"); self.window_target.p.exit();' "$winit_copy/src/platform_impl/android/mod.rs" \
    || { echo "winit patch failed" >&2; exit 1; }
cp "$root/Cargo.lock" "$work/Cargo.lock"
(cd "$root" && cargo ndk -t arm64-v8a -P 26 build --release -p gengfi-mobile \
    --config "patch.crates-io.winit.path='$winit_copy'") || { cp "$work/Cargo.lock" "$root/Cargo.lock"; exit 1; }
cp "$work/Cargo.lock" "$root/Cargo.lock"
cp "${CARGO_TARGET_DIR:-$root/target}/aarch64-linux-android/release/libgengfi_mobile.so" "$work/lib/arm64-v8a/"

echo "== Java"
find "$here/android/java" -name '*.java' > "$work/sources.txt"
"${java_bin}javac" -source 11 -target 11 -encoding UTF-8 -Xlint:-options \
    -classpath "$platform" -d "$work/classes" @"$work/sources.txt"
"$tools/d8" --release --min-api 26 --lib "$platform" --output "$work" $(find "$work/classes" -name '*.class')

echo "== Resources"
sed -e "s/@VERSION_CODE@/$code/" -e "s/@VERSION_NAME@/$version/" \
    "$here/android/AndroidManifest.xml" > "$work/AndroidManifest.xml"
"$tools/aapt2" compile --dir "$here/android/res" -o "$work/res.zip"
"$tools/aapt2" link -o "$work/base.apk" -I "$platform" --manifest "$work/AndroidManifest.xml" \
    --min-sdk-version 26 --target-sdk-version 34 "$work/res.zip"

echo "== Package"
(cd "$work" && zip -q base.apk classes.dex && zip -q -r base.apk lib)
"$tools/zipalign" -f -p 4 "$work/base.apk" "$work/aligned.apk"
if [ -n "${GENGFI_KEYSTORE:-}" ]; then
    ks=$GENGFI_KEYSTORE
    pass=${GENGFI_KEYSTORE_PASS:?set GENGFI_KEYSTORE_PASS}
else
    ks="$HOME/.android/debug.keystore"
    pass=android
    if [ ! -f "$ks" ]; then
        mkdir -p "$HOME/.android"
        "${java_bin}keytool" -genkeypair -keystore "$ks" -storepass android -keypass android \
            -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
            -dname "CN=Android Debug,O=Android,C=US" >/dev/null
    fi
fi
mkdir -p "$(dirname "$out")"
"$tools/apksigner" sign --ks "$ks" --ks-pass "pass:$pass" --out "$out" "$work/aligned.apk"
"$tools/apksigner" verify "$out"
echo "== $out ($(du -h "$out" | cut -f1))"
