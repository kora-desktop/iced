#!/bin/sh
# Builds the APK: the Rust library with cargo-ndk, a test clip with ffmpeg, then Gradle.
# Needs the Android SDK and NDK (ANDROID_HOME, ANDROID_NDK_HOME), cargo-ndk, ffmpeg,
# Gradle and a JDK 17. ABIs default to x86_64 for the emulator; add arm64-v8a and
# armeabi-v7a for phones.
set -eu
cd "$(dirname "$0")"
abis=${*:-x86_64}
targets=$(for abi in $abis; do printf -- "-t %s " "$abi"; done)

# shellcheck disable=SC2086
cargo ndk $targets --platform 29 -o target/jniLibs build -p android --lib --release --keep-going

mkdir -p target/assets
[ -f target/assets/clip.mp4 ] || ffmpeg -loglevel error -f lavfi -i testsrc2=size=1280x720:rate=30 \
    -t 6 -c:v libx264 -profile:v baseline -pix_fmt yuv420p -movflags +faststart target/assets/clip.mp4

# On NixOS the aapt2 Gradle downloads cannot run; use the SDK's.
aapt2=$(ls -d "$ANDROID_HOME"/build-tools/*/aapt2 | tail -1)
gradle -p gradle --no-daemon -Pandroid.aapt2FromMavenOverride="$aapt2" assembleDebug
echo "APK: $(pwd)/gradle/app/build/outputs/apk/debug/app-debug.apk"
