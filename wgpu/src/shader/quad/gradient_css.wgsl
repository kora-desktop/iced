// The gradients only CSS has, in front of `gradient_linear` (see build.rs).

fn linear_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let lms = vec3<f32>(
        dot(c, vec3<f32>(0.4122214708, 0.5363325363, 0.0514459929)),
        dot(c, vec3<f32>(0.2119034982, 0.6806995451, 0.1073969566)),
        dot(c, vec3<f32>(0.0883024619, 0.2817188376, 0.6299787005))
    );
    let root = pow(max(lms, vec3<f32>(0.0)), vec3<f32>(1.0 / 3.0));
    return vec3<f32>(
        dot(root, vec3<f32>(0.2104542553, 0.7936177850, -0.0040720468)),
        dot(root, vec3<f32>(1.9779984951, -2.4285922050, 0.4505937099)),
        dot(root, vec3<f32>(0.0259040371, 0.7827717662, -0.8086757660))
    );
}

fn oklab_to_linear(c: vec3<f32>) -> vec3<f32> {
    let root = vec3<f32>(
        dot(c, vec3<f32>(1.0, 0.3963377774, 0.2158037573)),
        dot(c, vec3<f32>(1.0, -0.1055613458, -0.0638541728)),
        dot(c, vec3<f32>(1.0, -0.0894841775, -1.2914855480))
    );
    let lms = root * root * root;
    return vec3<f32>(
        dot(lms, vec3<f32>(4.0767416621, -3.3077115913, 0.2309699292)),
        dot(lms, vec3<f32>(-1.2684380046, 2.6097574011, -0.3413193965)),
        dot(lms, vec3<f32>(-0.0041960863, -0.7034186147, 1.7076147010))
    );
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, c / 12.92, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let high = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, c * 12.92, c <= vec3<f32>(0.0031308));
}

/// Mixes two premultiplied colors in Oklab, or in Oklch.
fn mix_oklab(from_: vec4<f32>, to_: vec4<f32>, factor: f32, polar: bool, is_linear: bool) -> vec4<f32> {
    var a = from_.rgb / max(from_.a, 0.0001);
    var b = to_.rgb / max(to_.a, 0.0001);
    if (!is_linear) {
        a = srgb_to_linear(a);
        b = srgb_to_linear(b);
    }
    a = linear_to_oklab(a);
    b = linear_to_oklab(b);

    let alpha = mix(from_.a, to_.a, factor);
    var mixed: vec3<f32>;
    if (polar) {
        let chroma_a = length(a.yz);
        let chroma_b = length(b.yz);
        var hue_a = atan2(a.z, a.y);
        var hue_b = atan2(b.z, b.y);
        // A gray has no hue of its own.
        if (chroma_a < 0.002) { hue_a = hue_b; }
        if (chroma_b < 0.002) { hue_b = hue_a; }
        let turn = hue_b - hue_a;
        let hue = hue_a + (turn - 6.283185307 * round(turn / 6.283185307)) * factor;
        let lc = mix(vec2<f32>(a.x, chroma_a) * from_.a, vec2<f32>(b.x, chroma_b) * to_.a, factor)
            / max(alpha, 0.0001);
        mixed = vec3<f32>(lc.x, lc.y * cos(hue), lc.y * sin(hue));
    } else {
        mixed = mix(a * from_.a, b * to_.a, factor) / max(alpha, 0.0001);
    }

    var color = oklab_to_linear(mixed);
    if (!is_linear) {
        color = linear_to_srgb(color);
    }
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)) * alpha, alpha);
}

fn is_tiled(flagged_type: u32) -> bool {
    return ((flagged_type >> 7u) & 1u) == 1u;
}

/// The first tile that shows, in pixels: it starts on a whole one, and the tiles
/// stretch to end on the edge of the quad that moved to one.
struct FirstTile {
    corner: vec2<f32>,
    size: vec2<f32>,
    step: vec2<f32>,
    from_corner: vec2<f32>,
    grown: vec2<f32>,
}

fn first_tile(input: GradientVertexInput) -> FirstTile {
    let box_pos = input.position_and_scale.xy * globals.scale;
    let end = box_pos + input.position_and_scale.zw * globals.scale;
    let corner = input.shadow.xy * globals.scale;
    let size = vec2<f32>(input.shadow.z, bitcast<f32>(input.flags.y)) * globals.scale;
    let step = max(input.border_dash * globals.scale, size);
    let first = corner + floor((box_pos - corner) / step + 0.0001) * step;

    var snapped = first;
    var grown = vec2<f32>(1.0);
    // css:begin
    // The second bit marks a CSS box.
    if ((input.flags.z & 1u) != 0u) {
    // css:end
    // css:off     if (bool(input.flags.z)) {
        snapped = floor(first + 0.501);
        grown = (floor(end + 0.501) - snapped) / max(end - first, vec2<f32>(0.0001));
    }
    return FirstTile(snapped, size * grown, size * grown + step - size, corner, grown);
}

fn tile_corner(input: GradientVertexInput, shadow_offset: vec2<f32>) -> vec2<f32> {
    if (!is_tiled(input.gradient_type)) {
        return shadow_offset;
    }
    return first_tile(input).corner;
}

fn tile_size(input: GradientVertexInput, shadow: vec4<f32>) -> vec4<f32> {
    if (!is_tiled(input.gradient_type)) {
        return shadow;
    }
    let tile = first_tile(input);
    return vec4<f32>(tile.size, tile.step);
}

/// Where a gradient goes on a quad that moves to whole pixels.
fn snapped_direction(
    input: GradientVertexInput,
    box_pos: vec2<f32>,
    box_size: vec2<f32>,
    pos_snap: vec2<f32>,
    scale_snap: vec2<f32>
) -> vec4<f32> {
    let kind = input.gradient_type & 3u;
    let direction = input.direction * globals.scale;
    var from_corner = box_pos;
    var corner = box_pos + pos_snap;
    var grown = (box_size + scale_snap) / max(box_size, vec2<f32>(0.0001));
    // css:begin
    // A browser moves a CSS box's corner to whole pixels but lays its
    // gradient out on the box's own size.
    if ((input.flags.z & 2u) != 0u) {
        grown = vec2<f32>(1.0);
    }
    // css:end
    if (is_tiled(input.gradient_type)) {
        let tile = first_tile(input);
        from_corner = tile.from_corner;
        corner = tile.corner;
        grown = tile.grown;
        // css:begin
        // A browser moves the tiles of a CSS box to whole pixels but lays
        // its gradient out on the tile's own size.
        if ((input.flags.z & 2u) != 0u) {
            grown = vec2<f32>(1.0);
        }
        // css:end
    }
    let first = corner + (direction.xy - from_corner) * grown;
    var second = corner + (direction.zw - from_corner) * grown;
    if (kind == 1u) {
        second = direction.zw * grown;
    } else if (kind == 2u) {
        // An angle, whatever the scale.
        second = input.direction.zw;
    }
    return vec4<f32>(first, second);
}

/// Where a pixel is in the first tile, if it is in any: the tile is packed as a
/// shadow, which a tiled gradient does not have (see `Batch::add`).
fn in_tile(input: GradientVertexOutput) -> vec3<f32> {
    let at = to_local(input.position.xy);
    if (!is_tiled(input.gradient_type)) {
        return vec3<f32>(at, 1.0);
    }
    let corner = input.shadow_offset;
    let size = input.shadow_blur_spread_dash.xy;
    let step = max(input.shadow_blur_spread_dash.zw, size);
    let from_corner = at - corner;
    let in_step = from_corner - floor(from_corner / step) * step;
    let shown = all(in_step < size);
    return vec3<f32>(corner + in_step, select(0.0, 1.0, shown));
}

/// Its type, marked when browsers would draw its tile once, into whole pixels,
/// and stretch that over every copy (see `Packed::repeats`).
fn smoothed_type(input: GradientVertexInput) -> u32 {
    let size = vec2<f32>(input.shadow.z, bitcast<f32>(input.flags.y)) * globals.scale;
    let over_16 = ((input.gradient_type >> 9u) & 1u) == 1u && all(size < vec2<f32>(1024.0));
    let over_64 = ((input.gradient_type >> 10u) & 1u) == 1u && size.x * size.y < 1048576.0;
    if (is_tiled(input.gradient_type) && (over_16 || over_64)) {
        return input.gradient_type | (1u << 11u);
    }
    return input.gradient_type;
}

/// A tiled gradient, through one picture of its tile if `smoothed_type` says so.
fn gradient_css(
    input: GradientVertexOutput,
    direction: vec4<f32>,
    flagged_type: u32,
    colors: array<vec4<f32>, 8>,
    offsets: array<f32, 8>,
    last_index: i32
) -> vec4<f32> {
    let tile = in_tile(input);
    if (((flagged_type >> 11u) & 1u) == 0u || tile.z == 0.0) {
        return gradient_flagged(tile, direction, flagged_type, colors, offsets, last_index);
    }
    let corner = input.shadow_offset;
    let size = input.shadow_blur_spread_dash.xy;
    // A browser rounds half a texel up; `round` would take the even one.
    let texels = max(floor(size + 0.5), vec2<f32>(1.0));
    let at = clamp((tile.xy - corner) / size * texels, vec2<f32>(0.5), texels - 0.5) - 0.5;
    let first = floor(at);
    let second = min(first + 1.0, texels - 1.0) + corner + 0.5;
    let part = at - first;
    let near = first + corner + 0.5;
    let a = gradient_flagged(vec3<f32>(near, 1.0), direction, flagged_type, colors, offsets, last_index);
    let b = gradient_flagged(vec3<f32>(second.x, near.y, 1.0), direction, flagged_type, colors, offsets, last_index);
    let c = gradient_flagged(vec3<f32>(near.x, second.y, 1.0), direction, flagged_type, colors, offsets, last_index);
    let d = gradient_flagged(vec3<f32>(second, 1.0), direction, flagged_type, colors, offsets, last_index);
    return mix(mix(a, b, part.x), mix(c, d, part.x), part.y);
}

// css:begin
/// The arctangent Firefox turns its conic gradients with: a polynomial that is
/// a little off, which decides the pixels right on a hard stop's ray.
fn browser_atan2(y: f32, x: f32) -> f32 {
    let a = abs(vec2<f32>(x, y));
    if (max(a.x, a.y) == 0.0) {
        return 0.0;
    }
    let slope = min(a.x, a.y) / max(a.x, a.y);
    let s2 = slope * slope;
    var r = ((-0.0464964749 * s2 + 0.15931422) * s2 - 0.327622764) * s2 * slope + slope;
    r = select(r, 1.57079637 - r, a.y > a.x);
    r = select(r, 3.14159274 - r, x < 0.0);
    return select(r, -r, y < 0.0);
}
// css:end

/// A gradient that repeats, mixes its colors in another space or turns
/// clockwise.
fn gradient_flagged(
    tile: vec3<f32>,
    direction: vec4<f32>,
    flagged_type: u32,
    colors: array<vec4<f32>, 8>,
    offsets: array<f32, 8>,
    last_index: i32
) -> vec4<f32> {
    let kind = flagged_type & 3u;
    let repeat = ((flagged_type >> 2u) & 1u) == 1u;
    let space = (flagged_type >> 3u) & 3u;
    let clockwise = ((flagged_type >> 5u) & 1u) == 1u;
    let is_linear = ((flagged_type >> 6u) & 1u) == 1u;

    let raw_position = tile.xy;
    if (last_index < 0 || tile.z == 0.0) {
        return vec4<f32>(0.0);
    }

    var colors_arr = colors;
    var offsets_arr = offsets;

    var at: f32;
    if (kind == 2u) {
        let diff = raw_position - direction.xy;
        // css:begin
        var angle = atan2(select(-diff.y, diff.y, clockwise), diff.x);
        if (((flagged_type >> 12u) & 1u) == 1u) {
            angle = browser_atan2(select(-diff.y, diff.y, clockwise), diff.x);
        }
        // css:end
        // css:off         let angle = atan2(select(-diff.y, diff.y, clockwise), diff.x);
        at = fract((angle - direction.z) / 6.283185307 + 2.0);
    } else if (kind == 1u) {
        at = length((raw_position - direction.xy) / direction.zw);
    } else {
        let along = direction.zw - direction.xy;
        at = dot(along, raw_position - direction.xy) / dot(along, along);
    }

    // A pixel right on a hard stop takes the color before it, as in browsers.
    if (!repeat) {
        at -= 2.0e-6;
    }
    let first = offsets_arr[0];
    let last = offsets_arr[last_index];
    if (repeat && last > first) {
        at = first + fract((at - first) / (last - first)) * (last - first);
    }

    var color = colors_arr[last_index];
    if (at <= first) {
        color = colors_arr[0];
    } else if (at < last) {
        for (var i: i32 = 0; i < last_index; i++) {
            let curr_offset = offsets_arr[i];
            let next_offset = offsets_arr[i + 1];
            if (curr_offset <= at && at < next_offset) {
                let factor = (at - curr_offset) / (next_offset - curr_offset);
                if (space == 0u) {
                    color = interpolate_color(colors_arr[i], colors_arr[i + 1], factor);
                } else {
                    color = mix_oklab(colors_arr[i], colors_arr[i + 1], factor, space == 2u, is_linear);
                }
            }
        }
    }

    let noise_granularity: f32 = 0.3/255.0;
    return color + mix(-noise_granularity, noise_granularity, random(floor(raw_position - globals.dither)));
}
