#!/bin/sh
# Rebuilds the Metal libraries an iOS device loads instead of compiling the renderer's shaders
# on a first launch (src/metal.rs). Run it on a Mac with Xcode's Metal toolchain after changing a
# shader or moving wgpu or cryoglyph: a library whose source no longer matches is never loaded,
# and that pipeline compiles from source again.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

ICED_METAL_SOURCES="$work" cargo test -p iced_wgpu --features image,svg --lib \
    metal::tests::write_metal_sources -- --ignored --exact

rm -f ./*.metallib
for source in "$work"/*.metal; do
    key=$(basename "$source" .metal)
    # shellcheck disable=SC2046 # the flags file holds several flags
    xcrun -sdk iphoneos metal -w -mios-version-min=17.0 $(cat "$work/$key.flags") \
        "$source" -o "$key.metallib"
done
ls ./*.metallib | wc -l | xargs printf '%s libraries\n'
