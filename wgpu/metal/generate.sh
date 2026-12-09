#!/bin/sh
# Rebuilds the Metal libraries an iOS device loads instead of compiling the renderer's shaders
# on a first launch (src/metal.rs). Run it on a Mac with Xcode's Metal toolchain and macOS 26
# after changing a shader or moving wgpu or cryoglyph: a library whose source no longer matches
# is never loaded, and that pipeline compiles from source again. `check.sh` tells when to.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

ICED_METAL_SOURCES="$work" cargo test -p iced_wgpu --features image,svg,geometry,web-colors --lib \
    metal::tests::write_metal_sources -- --ignored --exact

rm -f ./*.metallib
for source in "$work"/*.metal; do
    key=$(basename "$source" .metal)
    flags=$(cat "$work/$key.flags")
    # A device only loads a library built for the language version it picks: 4.0 on iOS 26,
    # 3.2 on iOS 18 to 25.
    case "$flags" in
    *-std=metal4.0*) minimum=26.0 ;;
    *-std=metal3.2*) minimum=18.0 ;;
    *) echo "No iOS version for: $flags" >&2; exit 1 ;;
    esac
    # shellcheck disable=SC2086 # the flags file holds several flags
    xcrun -sdk iphoneos metal -w -mios-version-min=$minimum $flags \
        "$source" -o "$key.metallib"
done
ls ./*.metallib | wc -l | xargs printf '%s libraries\n'
