#!/bin/sh
# Fails when the committed Metal libraries are not the ones the renderer's pipelines need: a
# library is named after the key of the source it was built from, so a changed shader, wgpu or
# cryoglyph leaves the keys that the pipelines produce different from the committed names.
# The pipelines are created with the features and surface format of the phone app (image, svg,
# geometry, web-colors). Needs macOS 26 (see src/metal.rs). Rebuilding takes a Mac with Xcode's
# Metal toolchain.
# With ICED_METAL_SOURCES_OUT set, a failing check copies the sources there to compare.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

ICED_METAL_SOURCES="$work" cargo test -p iced_wgpu --features image,svg,geometry,web-colors --lib \
    metal::tests::write_metal_sources -- --ignored --exact

ls "$work"/*.metal | xargs -n1 basename | sed 's/\.metal$//' | sort >"$work/needed.txt"
ls ./*.metallib | xargs -n1 basename | sed 's/\.metallib$//' | sort >"$work/committed.txt"

if ! diff "$work/needed.txt" "$work/committed.txt" >"$work/diff.txt"; then
    echo "Needed (<) and committed (>) library keys differ:" >&2
    cat "$work/diff.txt" >&2
    echo "Stale: run wgpu/metal/generate.sh on a Mac. A pull request is checked merged into" >&2
    echo "its base, so merge the base first when it changed a shader." >&2
    if [ -n "${ICED_METAL_SOURCES_OUT:-}" ]; then
        mkdir -p "$ICED_METAL_SOURCES_OUT"
        cp "$work"/* "$ICED_METAL_SOURCES_OUT"/
    fi
    exit 1
fi
wc -l <"$work/needed.txt" | xargs printf '%s libraries are current\n'

# The lookup a phone does, end to end: every pipeline finds the library with its key.
cargo test -p iced_wgpu --features image,svg,geometry,web-colors --lib \
    metal::tests::every_pipeline_finds_a_library -- --ignored --exact
