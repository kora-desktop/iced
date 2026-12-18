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

/// What the vertex shader worked out for one instance.
struct GradientVertexOutput {
    position: vec4<f32>,
    colors_1: vec4<u32>,
    colors_2: vec4<u32>,
    colors_3: vec4<u32>,
    colors_4: vec4<u32>,
    offsets: vec4<u32>,
    direction: vec4<f32>,  // Linear: start/end, Radial: center/radius
    gradient_type: u32,
    position_and_scale: vec4<f32>,
    border_color: vec4<f32>,
    border_radius: vec4<f32>,
    border_widths: vec4<f32>,
    shadow_color: vec4<f32>,
    shadow_offset: vec2<f32>,
    // Packed: x = shadow_blur_radius, y = shadow_spread_radius, zw = border dash
    shadow_blur_spread_dash: vec4<f32>,
    shadow_inset: u32,
    border_only: u32,
}

fn gradient_instance(input: GradientVertexInput) -> GradientVertexOutput {
    var out: GradientVertexOutput;

    // Unpack flags: x = shadow_inset, y = shadow_spread_radius (bitcast), z = snap, w = border_only
    let shadow_inset = bool(input.flags.x);
    let shadow_spread_radius = bitcast<f32>(input.flags.y);
    // css:begin
    // The second bit marks a CSS box.
    let snap = (input.flags.z & 1u) != 0u;
    // css:end
    // css:off     let snap = bool(input.flags.z);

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

    out.position = to_clip(transform * vec4<f32>(vertex_position(input.vertex_index), 0.0, 1.0));
    // css:begin
    out.position = to_clip(vec4<f32>(grown_corner(pos, scale, vertex_position(input.vertex_index)), 0.0, 1.0));
    // css:end
    out.colors_1 = input.colors_1;
    out.colors_2 = input.colors_2;
    out.colors_3 = input.colors_3;
    out.colors_4 = input.colors_4;
    out.offsets = input.offsets;
    // For conic gradients (type 2), direction.z is angle in radians - don't scale it
    // For linear/radial, all components are coordinates that need scaling
    if (input.gradient_type == 2u) {
        out.direction = vec4<f32>(input.direction.xy * globals.scale, input.direction.z, input.direction.w);
    } else {
        out.direction = input.direction * globals.scale;
    }
    out.gradient_type = input.gradient_type;
    // css:begin
    // A CSS box turns its conic gradients as Firefox does.
    if ((input.flags.z & 2u) != 0u) {
        out.gradient_type |= 1u << 12u;
    }
    // css:end
    // Store original position/scale (without shadow expansion) for proper gradient sampling
    out.position_and_scale = vec4<f32>(input.position_and_scale.xy * globals.scale + pos_snap, input.position_and_scale.zw * globals.scale + scale_snap);
    out.border_color = premultiply(input.border_color);
    out.border_widths = snap_border_widths(input.border_widths * globals.scale);
    out.border_radius = corner_radii(
        border_radius * globals.scale,
        out.border_widths,
        // css:begin
        // Only a CSS box takes a browser's corners.
        select(vec4(0.0), input.border_color, (input.flags.z & 2u) != 0u),
        // css:end
        // css:off         input.border_color,
        input.border_dash,
    );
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

/// Stop `i` of eight, read with constant indices: a loop index into a local array sends every
/// pixel through scratch memory on a phone's GPU.
fn stop_offset(offsets: array<f32, 8>, i: i32) -> f32 {
    switch i {
        case 0: { return offsets[0]; }
        case 1: { return offsets[1]; }
        case 2: { return offsets[2]; }
        case 3: { return offsets[3]; }
        case 4: { return offsets[4]; }
        case 5: { return offsets[5]; }
        case 6: { return offsets[6]; }
        default: { return offsets[7]; }
    }
}

/// The colour of stop `i`, as [`stop_offset`].
fn stop_color(colors: array<vec4<f32>, 8>, i: i32) -> vec4<f32> {
    switch i {
        case 0: { return colors[0]; }
        case 1: { return colors[1]; }
        case 2: { return colors[2]; }
        case 3: { return colors[3]; }
        case 4: { return colors[4]; }
        case 5: { return colors[5]; }
        case 6: { return colors[6]; }
        default: { return colors[7]; }
    }
}

/// `color`, or the blend between stops `i` and `i + 1` where `coord` lies between them.
fn linear_segment(
    color: vec4<f32>,
    i: i32,
    last_index: i32,
    coord: f32,
    from_offset: f32,
    to_offset: f32,
    from_: vec4<f32>,
    to_: vec4<f32>
) -> vec4<f32> {
    if (i >= last_index || coord < from_offset || coord > to_offset) {
        return color;
    }
    // Linear interpolation between stops (CSS semantics), not smoothstep —
    // an eased factor shifts the midpoint and makes bands look uneven.
    let range = to_offset - from_offset;
    let factor = select(0.0, (coord - from_offset) / range, range > 0.0);
    return interpolate_color(from_, to_, factor);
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

    var color: vec4<f32>;

    let noise_granularity: f32 = 0.3/255.0;

    if (last_index > 0) {
        // The last segment that holds the point wins, as stops may coincide.
        color = linear_segment(color, 0, last_index, coord_offset, offsets[0], offsets[1], colors[0], colors[1]);
        color = linear_segment(color, 1, last_index, coord_offset, offsets[1], offsets[2], colors[1], colors[2]);
        color = linear_segment(color, 2, last_index, coord_offset, offsets[2], offsets[3], colors[2], colors[3]);
        color = linear_segment(color, 3, last_index, coord_offset, offsets[3], offsets[4], colors[3], colors[4]);
        color = linear_segment(color, 4, last_index, coord_offset, offsets[4], offsets[5], colors[4], colors[5]);
        color = linear_segment(color, 5, last_index, coord_offset, offsets[5], offsets[6], colors[5], colors[6]);
        color = linear_segment(color, 6, last_index, coord_offset, offsets[6], offsets[7], colors[6], colors[7]);

        if (coord_offset <= offsets[0]) {
            color = colors[0];
        }

        if (coord_offset >= stop_offset(offsets, last_index)) {
            color = stop_color(colors, last_index);
        }
    }

    return color + mix(-noise_granularity, noise_granularity, random(raw_position));
}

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

fn gradient_fragment(input: GradientVertexOutput) -> vec4<f32> {
    // css:begin
    let exact_pos = to_local(input.position.xy);
    let local_pos = inside_layer(exact_pos);
    // css:end
    // css:off     let local_pos = to_local(input.position.xy);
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
    // The first unused stop lies past 1.0; read with constant indices, as `stop_offset`.
    var last_index = 7;
    if (offsets[7] > 1.0) { last_index = 6; }
    if (offsets[6] > 1.0) { last_index = 5; }
    if (offsets[5] > 1.0) { last_index = 4; }
    if (offsets[4] > 1.0) { last_index = 3; }
    if (offsets[3] > 1.0) { last_index = 2; }
    if (offsets[2] > 1.0) { last_index = 1; }
    if (offsets[1] > 1.0) { last_index = 0; }
    if (offsets[0] > 1.0) { last_index = -1; }

    var mixed_color: vec4<f32>;

    // Check gradient type: 0 = linear, 1 = radial, 2 = conic
    // direction contains: Linear: start.xy/end.zw, Radial: center.xy/radius.zw, Conic: center.xy/angle.z
    if (input.gradient_type == 2u) {
        mixed_color = gradient_conic(local_pos, input.direction.xy, input.direction.z, colors, offsets, last_index);
    } else if (input.gradient_type == 1u) {
        mixed_color = gradient_radial(local_pos, input.direction.xy, input.direction.zw, colors, offsets, last_index);
    } else {
        mixed_color = gradient_linear(local_pos, input.direction, colors, offsets, last_index);
    }

    let pos = input.position_and_scale.xy;
    let scale = input.position_and_scale.zw;

    // css:begin
    if input.shadow_color.a <= 0.0 && !bool(input.border_only) && drawn_upright(local_pos, pos, scale, input.border_radius, input.border_widths) {
        return upright_sampled(local_pos, pos, scale, input.border_radius, input.border_widths, mixed_color, input.border_color, input.shadow_blur_spread_dash.zw) * layer_clip_alpha(exact_pos);
    }
    // css:end

    var dist: f32 = rounded_box_sdf(
        -(local_pos - pos - scale / 2.0) * 2.0,
        scale,
        input.border_radius * 2.0
    ) / 2.0;

    // Trim every output path to the layer's rounded clip.
    // css:begin
    let clip_a = layer_clip_alpha(exact_pos);
    // css:end
    // css:off     let clip_a = layer_clip_alpha(local_pos);

    // A dashed border shows the fill (or nothing, in border-only mode) in its gaps.
    let max_border_width = max(max(input.border_widths.x, input.border_widths.y), max(input.border_widths.z, input.border_widths.w));
    let dash = dash_coverage(local_pos, pos, scale, input.border_radius, input.shadow_blur_spread_dash.zw, max_border_width / 2.0);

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
                local_pos,
                pos,
                scale,
                input.border_radius,
                bw
            );
        }
        // css:begin
        let warped = warped_distances(local_pos, pos, scale, input.border_radius, bw, input.border_color, input.shadow_blur_spread_dash.zw);
        if globals.clip_count > 0u && warped.z > 0.0 {
            dist = warped.x;
            padding_dist = warped.y;
        }
        padding_dist = padding_on_target(local_pos, pos, scale, input.border_radius, bw, padding_dist);
        // css:end
    }

    let blur = input.shadow_blur_spread_dash.x;
    let spread = input.shadow_blur_spread_dash.y;
    let quad_alpha = edge_coverage(dist);
    let inset = bool(input.shadow_inset);

    // An inset shadow goes over the background and under the border; an outset
    // one is only painted outside the box.
    var shadow = 0.0;
    if input.shadow_color.a > 0.0 && (inset || quad_alpha < 1.0) {
        shadow = shadow_coverage(
            local_pos,
            inset,
            dist,
            padding_dist,
            pos,
            scale,
            input.border_radius,
            pos + vec2(bw.w, bw.x),
            pos + scale - vec2(bw.y, bw.z),
            max(input.border_radius - vec4(bw.w, bw.y, bw.y, bw.w), vec4(0.0)),
            max(input.border_radius - vec4(bw.x, bw.x, bw.z, bw.z), vec4(0.0)),
            input.shadow_offset,
            blur,
            spread
        );
    }

    if input.shadow_color.a > 0.0 && inset {
        mixed_color = inset_shadow_over(mixed_color, input.shadow_color, shadow);
    }

    if max_border_width > 0.0 {
        // Where inner and outer edges coincide (0-width sides), both coverages
        // cancel out, producing no border artifact.
        mixed_color = border_over(mixed_color, input.border_color, border_fraction(dist, padding_dist) * dash);
    }

    let quad_color = mixed_color * quad_alpha;

    if input.shadow_color.a > 0.0 && !inset && quad_alpha < 1.0 {
        return mix(quad_color, input.shadow_color, (1.0 - quad_alpha) * shadow) * clip_a;
    }

    return quad_color * clip_a;
}

/// What crosses to the fragment shader: the values the vertex shader works out, seven
/// variables. The colors and offsets stay in the instance buffer, read by the instance's index,
/// so the pipeline fits the 15 inter-stage variables of GLES 3.0.
struct GradientVarying {
    @builtin(position) position: vec4<f32>,
    // x = instance, y = gradient type, z = shadow_inset, w = border_only
    @location(0) @interpolate(flat) ids: vec4<u32>,
    @location(1) @interpolate(flat) direction: vec4<f32>,
    @location(2) @interpolate(flat) position_and_scale: vec4<f32>,
    @location(3) @interpolate(flat) border_radius: vec4<f32>,
    @location(4) @interpolate(flat) border_widths: vec4<f32>,
    @location(5) @interpolate(flat) shadow_offset: vec2<f32>,
    @location(6) @interpolate(flat) shadow_blur_spread_dash: vec4<f32>,
}

/// The instances, as the vertex buffer holds them: 15 words of four each (see `gradient.rs`).
@group(1) @binding(0) var<storage, read> gradient_instances: array<vec4<u32>>;

@vertex
fn gradient_vs_main(
    input: GradientVertexInput,
    @builtin(instance_index) instance: u32,
) -> GradientVarying {
    let out = gradient_instance(input);
    return GradientVarying(
        out.position,
        vec4<u32>(instance, out.gradient_type, out.shadow_inset, out.border_only),
        out.direction,
        out.position_and_scale,
        out.border_radius,
        out.border_widths,
        out.shadow_offset,
        out.shadow_blur_spread_dash,
    );
}

@fragment
fn gradient_fs_main(crossed: GradientVarying) -> @location(0) vec4<f32> {
    let at = crossed.ids.x * 15u;
    var input: GradientVertexOutput;
    input.position = crossed.position;
    input.colors_1 = gradient_instances[at];
    input.colors_2 = gradient_instances[at + 1u];
    input.colors_3 = gradient_instances[at + 2u];
    input.colors_4 = gradient_instances[at + 3u];
    input.offsets = gradient_instances[at + 4u];
    input.direction = crossed.direction;
    input.gradient_type = crossed.ids.y;
    input.position_and_scale = crossed.position_and_scale;
    input.border_color = premultiply(bitcast<vec4<f32>>(gradient_instances[at + 8u]));
    input.border_radius = crossed.border_radius;
    input.border_widths = crossed.border_widths;
    input.shadow_color = premultiply(bitcast<vec4<f32>>(gradient_instances[at + 11u]));
    input.shadow_offset = crossed.shadow_offset;
    input.shadow_blur_spread_dash = crossed.shadow_blur_spread_dash;
    input.shadow_inset = crossed.ids.z;
    input.border_only = crossed.ids.w;
    // css:begin
    return gradient_fragment(input) * globals.opacity;
    // css:end
    // css:off     return gradient_fragment(input);
}
