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

/// A gradient that repeats, mixes its colors in another space or turns
/// clockwise.
fn gradient_flagged(
    raw_position: vec2<f32>,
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

    if (last_index < 0) {
        return vec4<f32>(0.0);
    }

    var colors_arr = colors;
    var offsets_arr = offsets;

    var at: f32;
    if (kind == 2u) {
        let diff = raw_position - direction.xy;
        let angle = atan2(select(-diff.y, diff.y, clockwise), diff.x);
        // The vertices scale all but the angle of the types they know.
        at = fract((angle - direction.z / globals.scale) / 6.283185307 + 2.0);
    } else if (kind == 1u) {
        at = length((raw_position - direction.xy) / direction.zw);
    } else {
        let along = direction.zw - direction.xy;
        at = dot(along, raw_position - direction.xy) / dot(along, along);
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
    return color + mix(-noise_granularity, noise_granularity, random(raw_position));
}
