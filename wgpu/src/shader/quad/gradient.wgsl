struct GradientVertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) @interpolate(flat) colors_1: vec4<u32>,
    @location(1) @interpolate(flat) colors_2: vec4<u32>,
    @location(2) @interpolate(flat) colors_3: vec4<u32>,
    @location(3) @interpolate(flat) colors_4: vec4<u32>,
    @location(4) @interpolate(flat) offsets: vec4<u32>,
    @location(5) direction: vec4<f32>,  // Linear: start/end, Radial: center/radius
    @location(6) gradient_type: u32,
    @location(7) _padding: vec3<u32>,
    @location(8) position_and_scale: vec4<f32>,
    @location(9) border_color: vec4<f32>,
    @location(10) border_radius: vec4<f32>,
    @location(11) border_widths: vec4<f32>,
    @location(12) shadow_color: vec4<f32>,
    // Packed: xy = shadow_offset, z = shadow_blur_radius
    @location(13) shadow: vec3<f32>,
    // Packed: x = shadow_inset, y = shadow_spread_radius (bitcast to f32), z = snap, w = border_only
    @location(14) flags: vec4<u32>,
    @location(15) border_dash: vec2<f32>,
}

struct GradientVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) colors_1: vec4<u32>,
    @location(1) @interpolate(flat) colors_2: vec4<u32>,
    @location(2) @interpolate(flat) colors_3: vec4<u32>,
    @location(3) @interpolate(flat) colors_4: vec4<u32>,
    @location(4) @interpolate(flat) offsets: vec4<u32>,
    @location(5) direction: vec4<f32>,  // Linear: start/end, Radial: center/radius
    @location(6) @interpolate(flat) gradient_type: u32,
    @location(7) position_and_scale: vec4<f32>,
    @location(8) border_color: vec4<f32>,
    @location(9) border_radius: vec4<f32>,
    @location(10) border_widths: vec4<f32>,
    @location(11) shadow_color: vec4<f32>,
    @location(12) shadow_offset: vec2<f32>,
    // Packed: x = shadow_blur_radius, y = shadow_spread_radius, zw = border dash
    @location(13) shadow_blur_spread_dash: vec4<f32>,
    @location(14) @interpolate(flat) shadow_inset: u32,
    @location(15) @interpolate(flat) border_only: u32,
}

@vertex
fn gradient_vs_main(input: GradientVertexInput) -> GradientVertexOutput {
    var out: GradientVertexOutput;

    // Unpack flags: x = shadow_inset, y = shadow_spread_radius (bitcast), z = snap, w = border_only
    let shadow_inset = bool(input.flags.x);
    let shadow_spread_radius = bitcast<f32>(input.flags.y);
    let snap = bool(input.flags.z);

    let box_pos = input.position_and_scale.xy * globals.scale;
    let box_size = input.position_and_scale.zw * globals.scale;

    var pos_snap = vec2<f32>(0.0, 0.0);
    var scale_snap = vec2<f32>(0.0, 0.0);

    if snap {
        pos_snap = round(box_pos + vec2(0.001, 0.001)) - box_pos;
        scale_snap = round(box_pos + box_size + vec2(0.001, 0.001)) - box_pos - pos_snap - box_size;
    }

    // An outset shadow reaches past the box by its offset, its spread and three
    // standard deviations (half the blur radius each) of its blur.
    var reach_before = vec2<f32>(0.0, 0.0);
    var reach_after = vec2<f32>(0.0, 0.0);
    if !shadow_inset {
        let reach = 1.5 * input.shadow.z + max(shadow_spread_radius, 0.0);
        reach_before = (max(-input.shadow.xy, vec2(0.0)) + reach) * globals.scale;
        reach_after = (max(input.shadow.xy, vec2(0.0)) + reach) * globals.scale;
    }

    let pos = box_pos + pos_snap - reach_before;
    let scale = box_size + scale_snap + reach_before + reach_after;

    var min_border_radius = min(input.position_and_scale.z, input.position_and_scale.w) * 0.5;
    var border_radius: vec4<f32> = vec4<f32>(
        min(input.border_radius.x, min_border_radius),
        min(input.border_radius.y, min_border_radius),
        min(input.border_radius.z, min_border_radius),
        min(input.border_radius.w, min_border_radius)
    );

    var transform: mat4x4<f32> = mat4x4<f32>(
        vec4<f32>(scale.x + 1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, scale.y + 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(pos - vec2<f32>(0.5, 0.5), 0.0, 1.0)
    );

    out.position = globals.transform * transform * vec4<f32>(vertex_position(input.vertex_index), 0.0, 1.0);
    out.colors_1 = input.colors_1;
    out.colors_2 = input.colors_2;
    out.colors_3 = input.colors_3;
    out.colors_4 = input.colors_4;
    out.offsets = input.offsets;
    // For conic gradients (type 2), direction.z is angle in radians - don't scale it
    // For linear/radial, all components are coordinates that need scaling
    if ((input.gradient_type & 3u) == 2u) {
        out.direction = vec4<f32>(input.direction.xy * globals.scale, input.direction.z, input.direction.w);
    } else {
        out.direction = input.direction * globals.scale;
    }
    out.gradient_type = input.gradient_type;
    // Store original position/scale (without shadow expansion) for proper gradient sampling
    out.position_and_scale = vec4<f32>(input.position_and_scale.xy * globals.scale + pos_snap, input.position_and_scale.zw * globals.scale + scale_snap);
    out.border_color = premultiply(input.border_color);
    out.border_radius = border_radius * globals.scale;
    out.border_widths = snap_border_widths(input.border_widths * globals.scale);
    out.shadow_color = premultiply(input.shadow_color);
    out.shadow_offset = input.shadow.xy * globals.scale;
    out.shadow_blur_spread_dash = vec4<f32>(
        input.shadow.z * globals.scale,
        shadow_spread_radius * globals.scale,
        input.border_dash * globals.scale
    );
    out.shadow_inset = input.flags.x;
    out.border_only = input.flags.w;

    return out;
}

fn random(coords: vec2<f32>) -> f32 {
    return fract(sin(dot(coords, vec2(12.9898,78.233))) * 43758.5453);
}

/// Returns the current interpolated color with a max 8-stop gradient (linear)
fn gradient_linear(
    raw_position: vec2<f32>,
    direction: vec4<f32>,
    colors: array<vec4<f32>, 8>,
    offsets: array<f32, 8>,
    last_index: i32
) -> vec4<f32> {
    let start = direction.xy;
    let end = direction.zw;

    let v1 = end - start;
    let v2 = raw_position - start;
    let unit = normalize(v1);
    let coord_offset = dot(unit, v2) / length(v1);

    //need to store these as a var to use dynamic indexing in a loop
    //this is already added to wgsl spec but not in wgpu yet
    var colors_arr = colors;
    var offsets_arr = offsets;

    var color: vec4<f32>;

    let noise_granularity: f32 = 0.3/255.0;

    for (var i: i32 = 0; i < last_index; i++) {
        let curr_offset = offsets_arr[i];
        let next_offset = offsets_arr[i+1];

        if (coord_offset <= offsets_arr[0]) {
            color = colors_arr[0];
        }

        if (curr_offset <= coord_offset && coord_offset <= next_offset) {
            let from_ = colors_arr[i];
            let to_ = colors_arr[i+1];
            // Linear interpolation between stops (CSS semantics), not smoothstep —
            // an eased factor shifts the midpoint and makes bands look uneven.
            let range = next_offset - curr_offset;
            let factor = select(0.0, (coord_offset - curr_offset) / range, range > 0.0);

            color = interpolate_color(from_, to_, factor);
        }

        if (coord_offset >= offsets_arr[last_index]) {
            color = colors_arr[last_index];
        }
    }

    return color + mix(-noise_granularity, noise_granularity, random(raw_position));
}

/// Returns the current interpolated color with a max 8-stop radial gradient
fn gradient_radial(
    raw_position: vec2<f32>,
    center: vec2<f32>,
    radius: vec2<f32>,
    colors: array<vec4<f32>, 8>,
    offsets: array<f32, 8>,
    last_index: i32
) -> vec4<f32> {
    // Calculate normalized distance from center (elliptical)
    let diff = raw_position - center;
    let normalized_dist = length(diff / radius);

    var colors_arr = colors;
    var offsets_arr = offsets;

    var color: vec4<f32>;

    let noise_granularity: f32 = 0.3/255.0;

    for (var i: i32 = 0; i < last_index; i++) {
        let curr_offset = offsets_arr[i];
        let next_offset = offsets_arr[i+1];

        if (normalized_dist <= offsets_arr[0]) {
            color = colors_arr[0];
        }

        if (curr_offset <= normalized_dist && normalized_dist <= next_offset) {
            let from_ = colors_arr[i];
            let to_ = colors_arr[i+1];
            // Linear interpolation between stops (CSS semantics), not smoothstep.
            let range = next_offset - curr_offset;
            let factor = select(0.0, (normalized_dist - curr_offset) / range, range > 0.0);

            color = interpolate_color(from_, to_, factor);
        }

        if (normalized_dist >= offsets_arr[last_index]) {
            color = colors_arr[last_index];
        }
    }

    return color + mix(-noise_granularity, noise_granularity, random(raw_position));
}

/// Returns the current interpolated color with a max 8-stop conic (angular) gradient
/// For conic gradients, the gradient wraps around: after the last stop, it interpolates back to the first stop.
fn gradient_conic(
    raw_position: vec2<f32>,
    center: vec2<f32>,
    start_angle: f32,
    colors: array<vec4<f32>, 8>,
    offsets: array<f32, 8>,
    last_index: i32
) -> vec4<f32> {
    let PI: f32 = 3.141592653589793;
    let TWO_PI: f32 = 6.283185307179586;
    
    // Calculate vector from center to current position
    let diff = raw_position - center;
    
    // Compute angle using atan2
    // Note: In screen coordinates, Y increases downward, so we negate Y
    // to get standard mathematical angles (counterclockwise from right)
    let angle = atan2(-diff.y, diff.x);
    
    // Normalize to [0, 1] range, accounting for start angle
    // Add TWO_PI before fract to ensure positive result
    let normalized = (angle - start_angle + TWO_PI) / TWO_PI;
    let coord_offset = fract(normalized);

    var colors_arr = colors;
    var offsets_arr = offsets;

    var color: vec4<f32>;

    let noise_granularity: f32 = 0.3/255.0;

    // Handle wrap-around: if past the last stop, interpolate back to first stop
    if (coord_offset >= offsets_arr[last_index]) {
        let from_ = colors_arr[last_index];
        let to_ = colors_arr[0];
        // Calculate factor for wrap-around segment (from last_offset to 1.0, then 0.0 to first_offset)
        let wrap_length = (1.0 - offsets_arr[last_index]) + offsets_arr[0];
        let dist_from_last = coord_offset - offsets_arr[last_index];
        let factor = dist_from_last / wrap_length;
        color = interpolate_color(from_, to_, factor);
    } else if (coord_offset <= offsets_arr[0]) {
        // Before first stop - also part of wrap-around from last stop
        let from_ = colors_arr[last_index];
        let to_ = colors_arr[0];
        let wrap_length = (1.0 - offsets_arr[last_index]) + offsets_arr[0];
        let dist_from_last = (1.0 - offsets_arr[last_index]) + coord_offset;
        let factor = dist_from_last / wrap_length;
        color = interpolate_color(from_, to_, factor);
    } else {
        // Normal case: between two consecutive stops
        for (var i: i32 = 0; i < last_index; i++) {
            let curr_offset = offsets_arr[i];
            let next_offset = offsets_arr[i+1];

            if (curr_offset <= coord_offset && coord_offset <= next_offset) {
                let from_ = colors_arr[i];
                let to_ = colors_arr[i+1];
                let factor = smoothstep(curr_offset, next_offset, coord_offset);
                color = interpolate_color(from_, to_, factor);
                break;
            }
        }
    }

    return color + mix(-noise_granularity, noise_granularity, random(raw_position));
}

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
        at = fract((angle - direction.z) / 6.283185307 + 2.0);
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

@fragment
fn gradient_fs_main(input: GradientVertexOutput) -> @location(0) vec4<f32> {
    let colors = array<vec4<f32>, 8>(
        unpack_color(input.colors_1.xy),
        unpack_color(input.colors_1.zw),
        unpack_color(input.colors_2.xy),
        unpack_color(input.colors_2.zw),
        unpack_color(input.colors_3.xy),
        unpack_color(input.colors_3.zw),
        unpack_color(input.colors_4.xy),
        unpack_color(input.colors_4.zw),
    );

    let offsets_1: vec4<f32> = unpack_u32(input.offsets.xy);
    let offsets_2: vec4<f32> = unpack_u32(input.offsets.zw);

    var offsets = array<f32, 8>(
        offsets_1.x,
        offsets_1.y,
        offsets_1.z,
        offsets_1.w,
        offsets_2.x,
        offsets_2.y,
        offsets_2.z,
        offsets_2.w,
    );

    //TODO could just pass this in to the shader but is probably more performant to just check it here
    var last_index = 7;
    for (var i: i32 = 0; i <= 7; i++) {
        if (offsets[i] > 1.0) {
            last_index = i - 1;
            break;
        }
    }

    var mixed_color: vec4<f32>;

    // Check gradient type: 0 = linear, 1 = radial, 2 = conic
    // direction contains: Linear: start.xy/end.zw, Radial: center.xy/radius.zw, Conic: center.xy/angle.z
    if (input.gradient_type > 3u) {
        mixed_color = gradient_flagged(input.position.xy, input.direction, input.gradient_type, colors, offsets, last_index);
    } else if (input.gradient_type == 2u) {
        mixed_color = gradient_conic(input.position.xy, input.direction.xy, input.direction.z, colors, offsets, last_index);
    } else if (input.gradient_type == 1u) {
        mixed_color = gradient_radial(input.position.xy, input.direction.xy, input.direction.zw, colors, offsets, last_index);
    } else {
        mixed_color = gradient_linear(input.position.xy, input.direction, colors, offsets, last_index);
    }

    let pos = input.position_and_scale.xy;
    let scale = input.position_and_scale.zw;

    var dist: f32 = rounded_box_sdf(
        -(input.position.xy - pos - scale / 2.0) * 2.0,
        scale,
        input.border_radius * 2.0
    ) / 2.0;

    // Trim every output path to the layer's rounded clip.
    let clip_a = layer_clip_alpha(input.position.xy);

    // A dashed border shows the fill (or nothing, in border-only mode) in its gaps.
    let max_border_width = max(max(input.border_widths.x, input.border_widths.y), max(input.border_widths.z, input.border_widths.w));
    let dash = dash_coverage(input.position.xy, pos, scale, input.border_radius, input.shadow_blur_spread_dash.zw, max_border_width / 2.0);

    // Handle border_only mode: gradient fills only the border region
    if (bool(input.border_only) && max_border_width > 0.0) {
        let inner_dist = dist + max_border_width;
        return mixed_color * stroke_coverage(dist, inner_dist) * dash * clip_a;
    }

    let bw = input.border_widths; // [top, right, bottom, left]

    // Uniform borders can reuse the outer distance for their inner edge.
    let all_equal = bw.x == bw.y && bw.y == bw.z && bw.z == bw.w;

    var padding_dist = dist;
    if max_border_width > 0.0 {
        if all_equal {
            padding_dist = dist + bw.x;
        } else {
            // The border region is between the outline and the padding edge.
            padding_dist = padding_edge_distance(
                input.position.xy,
                pos,
                scale,
                input.border_radius,
                bw
            );
        }
    }

    let blur = input.shadow_blur_spread_dash.x;
    let spread = input.shadow_blur_spread_dash.y;

    // An inset shadow goes over the background and under the border.
    if input.shadow_color.a > 0.0 && bool(input.shadow_inset) {
        let band = inset_shadow_band(
            input.position.xy,
            dist,
            padding_dist,
            pos + vec2(bw.w, bw.x),
            pos + scale - vec2(bw.y, bw.z),
            max(input.border_radius - vec4(bw.w, bw.y, bw.y, bw.w), vec4(0.0)),
            max(input.border_radius - vec4(bw.x, bw.x, bw.z, bw.z), vec4(0.0)),
            input.shadow_offset,
            blur,
            spread
        );
        mixed_color = inset_shadow_over(mixed_color, input.shadow_color, band);
    }

    if max_border_width > 0.0 {
        // Where inner and outer edges coincide (0-width sides), both coverages
        // cancel out, producing no border artifact.
        mixed_color = border_over(mixed_color, input.border_color, border_fraction(dist, padding_dist) * dash);
    }

    let quad_alpha = edge_coverage(dist);
    let quad_color = mixed_color * quad_alpha;

    // An outset shadow is only painted outside the box.
    if input.shadow_color.a > 0.0 && !bool(input.shadow_inset) && quad_alpha < 1.0 {
        let shadow_alpha = outset_shadow_alpha(
            input.position.xy,
            pos,
            scale,
            input.border_radius,
            input.shadow_offset,
            blur,
            spread
        );

        return mix(quad_color, input.shadow_color, (1.0 - quad_alpha) * shadow_alpha) * clip_a;
    }

    return quad_color * clip_a;
}
