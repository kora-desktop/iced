struct SolidVertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) color: vec4<f32>,
    @location(1) pos: vec2<f32>,
    @location(2) scale: vec2<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) border_radius: vec4<f32>,
    @location(5) border_widths: vec4<f32>,
    @location(6) shadow_color: vec4<f32>,
    @location(7) shadow_offset: vec2<f32>,
    @location(8) shadow_blur_radius: f32,
    @location(9) shadow_inset: u32,
    @location(10) shadow_spread_radius: f32,
    @location(11) snap: u32,
    @location(12) border_only: u32,
    @location(13) border_dash: vec2<f32>,
}

struct SolidVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) border_color: vec4<f32>,
    @location(2) pos: vec2<f32>,
    @location(3) scale: vec2<f32>,
    @location(4) border_radius: vec4<f32>,
    @location(5) border_widths: vec4<f32>,
    @location(6) shadow_color: vec4<f32>,
    @location(7) shadow_offset: vec2<f32>,
    @location(8) shadow_blur_radius: f32,
    @location(9) @interpolate(flat) shadow_inset: u32,
    @location(10) shadow_spread_radius: f32,
    @location(11) border_dash: vec2<f32>,
}

@vertex
fn solid_vs_main(input: SolidVertexInput) -> SolidVertexOutput {
    var out: SolidVertexOutput;

    let box_pos = input.pos * globals.scale;
    let box_size = input.scale * globals.scale;

    var pos_snap = vec2<f32>(0.0, 0.0);
    var scale_snap = vec2<f32>(0.0, 0.0);

    // css:begin
    // The second bit marks a CSS box.
    if (input.snap & 1u) != 0u {
    // css:end
    // css:off     if bool(input.snap) {
        pos_snap = round(box_pos + vec2(0.001, 0.001)) - box_pos;
        scale_snap = round(box_pos + box_size + vec2(0.001, 0.001)) - box_pos - pos_snap - box_size;
    }

    // An outset shadow reaches past the box by its offset, its spread and three
    // standard deviations (half the blur radius each) of its blur.
    var reach_before = vec2<f32>(0.0, 0.0);
    var reach_after = vec2<f32>(0.0, 0.0);
    if !bool(input.shadow_inset) {
        let reach = 1.5 * input.shadow_blur_radius + max(input.shadow_spread_radius, 0.0);
        reach_before = (max(-input.shadow_offset, vec2(0.0)) + reach) * globals.scale;
        reach_after = (max(input.shadow_offset, vec2(0.0)) + reach) * globals.scale;
    }

    let pos = box_pos + pos_snap - reach_before;
    let scale = box_size + scale_snap + reach_before + reach_after;

    let border_radius = min(input.border_radius, vec4(min(input.scale.x, input.scale.y) / 2.0));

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
    out.color = premultiply(input.color);
    out.border_color = premultiply(input.border_color);
    out.pos = input.pos * globals.scale + pos_snap;
    out.scale = input.scale * globals.scale + scale_snap;
    out.border_widths = snap_border_widths(input.border_widths * globals.scale);
    out.border_radius = corner_radii(
        border_radius * globals.scale,
        out.border_widths,
        // css:begin
        // Only a CSS box takes a browser's corners.
        select(vec4(0.0), input.border_color, (input.snap & 2u) != 0u),
        // css:end
        // css:off         input.border_color,
        input.border_dash,
    );
    out.shadow_color = premultiply(input.shadow_color);
    out.shadow_offset = input.shadow_offset * globals.scale;
    out.shadow_blur_radius = input.shadow_blur_radius * globals.scale;
    out.shadow_inset = input.shadow_inset;
    out.shadow_spread_radius = input.shadow_spread_radius * globals.scale;
    out.border_dash = input.border_dash * globals.scale;

    return out;
}

@fragment
// css:begin
fn solid_fs_main(
    input: SolidVertexOutput
) -> @location(0) vec4<f32> {
    return solid_main(input) * globals.opacity;
}

fn solid_main(
    input: SolidVertexOutput
) -> vec4<f32> {
// css:end
// css:off fn solid_fs_main(
// css:off     input: SolidVertexOutput
// css:off ) -> @location(0) vec4<f32> {
    // css:begin
    let exact_pos = to_local(input.position.xy);
    let local_pos = inside_layer(exact_pos);
    // css:end
    // css:off     let local_pos = to_local(input.position.xy);
    // css:begin
    if input.shadow_color.a <= 0.0 && drawn_upright(local_pos, input.pos, input.scale, input.border_radius, input.border_widths) {
        return upright_sampled(local_pos, input.pos, input.scale, input.border_radius, input.border_widths, input.color, input.border_color, input.border_dash) * layer_clip_alpha(exact_pos);
    }
    // css:end
    var dist = rounded_box_sdf(
        -(local_pos - input.pos - input.scale * 0.5) * 2.0,
        input.scale,
        input.border_radius * 2.0
    ) / 2.0;

    let bw = input.border_widths; // [top, right, bottom, left]
    let max_border_width = max(max(bw.x, bw.y), max(bw.z, bw.w));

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
                input.pos,
                input.scale,
                input.border_radius,
                bw
            );
        }
        // css:begin
        let warped = warped_distances(local_pos, input.pos, input.scale, input.border_radius, bw, input.border_color, input.border_dash);
        if globals.clip_count > 0u && warped.z > 0.0 {
            dist = warped.x;
            padding_dist = warped.y;
        }
        padding_dist = padding_on_target(local_pos, input.pos, input.scale, input.border_radius, bw, padding_dist);
        // css:end
    }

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
            input.pos,
            input.scale,
            input.border_radius,
            input.pos + vec2(bw.w, bw.x),
            input.pos + input.scale - vec2(bw.y, bw.z),
            max(input.border_radius - vec4(bw.w, bw.y, bw.y, bw.w), vec4(0.0)),
            max(input.border_radius - vec4(bw.x, bw.x, bw.z, bw.z), vec4(0.0)),
            input.shadow_offset,
            input.shadow_blur_radius,
            input.shadow_spread_radius
        );
    }

    var fill = input.color;
    if input.shadow_color.a > 0.0 && inset {
        fill = inset_shadow_over(fill, input.shadow_color, shadow);
    }

    var mixed_color = fill;
    if max_border_width > 0.0 {
        // A dashed border shows the fill in its gaps.
        let dash = dash_coverage(local_pos, input.pos, input.scale, input.border_radius, input.border_dash, max_border_width / 2.0);

        // Where inner and outer edges coincide (0-width sides), both coverages
        // cancel out, producing no border artifact.
        mixed_color = border_over(fill, input.border_color, border_fraction(dist, padding_dist) * dash);
    }

    let quad_color = mixed_color * quad_alpha;

    // Trim the fragment (fill + shadow) to the layer's rounded clip.
    // css:begin
    let clip_a = layer_clip_alpha(exact_pos);
    // css:end
    // css:off     let clip_a = layer_clip_alpha(local_pos);

    if input.shadow_color.a > 0.0 && !inset && quad_alpha < 1.0 {
        return mix(quad_color, input.shadow_color, (1.0 - quad_alpha) * shadow) * clip_a;
    }

    return quad_color * clip_a;
}

// `solid_fs_main` for quads with no shadow and a solid border: the same pixels from a far
// smaller shader, which a phone's GL driver compiles in a fraction of the time.
@fragment
// css:begin
fn solid_fs_plain(
    input: SolidVertexOutput
) -> @location(0) vec4<f32> {
    return solid_plain(input) * globals.opacity;
}

fn solid_plain(
    input: SolidVertexOutput
) -> vec4<f32> {
// css:end
// css:off fn solid_fs_plain(
// css:off     input: SolidVertexOutput
// css:off ) -> @location(0) vec4<f32> {
    // css:begin
    let exact_pos = to_local(input.position.xy);
    let local_pos = inside_layer(exact_pos);
    // css:end
    // css:off     let local_pos = to_local(input.position.xy);
    // css:begin
    if drawn_upright(local_pos, input.pos, input.scale, input.border_radius, input.border_widths) {
        return upright_sampled(local_pos, input.pos, input.scale, input.border_radius, input.border_widths, input.color, input.border_color, input.border_dash) * layer_clip_alpha(exact_pos);
    }
    // css:end
    var dist = rounded_box_sdf(
        -(local_pos - input.pos - input.scale * 0.5) * 2.0,
        input.scale,
        input.border_radius * 2.0
    ) / 2.0;

    let bw = input.border_widths; // [top, right, bottom, left]
    let max_border_width = max(max(bw.x, bw.y), max(bw.z, bw.w));
    let all_equal = bw.x == bw.y && bw.y == bw.z && bw.z == bw.w;

    var mixed_color = input.color;
    if max_border_width > 0.0 {
        var padding_dist = dist + bw.x;
        if !all_equal {
            padding_dist = padding_edge_distance(
                local_pos,
                input.pos,
                input.scale,
                input.border_radius,
                bw
            );
        }
        // css:begin
        let warped = warped_distances(local_pos, input.pos, input.scale, input.border_radius, bw, input.border_color, input.border_dash);
        if globals.clip_count > 0u && warped.z > 0.0 {
            dist = warped.x;
            padding_dist = warped.y;
        }
        padding_dist = padding_on_target(local_pos, input.pos, input.scale, input.border_radius, bw, padding_dist);
        // css:end
        mixed_color = border_over(input.color, input.border_color, border_fraction(dist, padding_dist) * 1.0);
    }

    // css:begin
    return mixed_color * edge_coverage(dist) * layer_clip_alpha(exact_pos);
    // css:end
    // css:off     return mixed_color * edge_coverage(dist) * layer_clip_alpha(local_pos);
}

// Quads with no shadow or dash, unclipped, as nine cells: the middle one, whose pixels are all
// fill, and the eight around it with the anti-aliased edges, corners and border. Vertices
// 48..54 draw the middle cell, 0..48 the rest.
@vertex
fn solid_vs_split(input: SolidVertexInput) -> SolidVertexOutput {
    var out: SolidVertexOutput;

    let box_pos = input.pos * globals.scale;
    let box_size = input.scale * globals.scale;

    var pos_snap = vec2<f32>(0.0, 0.0);
    var scale_snap = vec2<f32>(0.0, 0.0);

    // css:begin
    // The second bit marks a CSS box.
    if (input.snap & 1u) != 0u {
    // css:end
    // css:off     if bool(input.snap) {
        pos_snap = round(box_pos + vec2(0.001, 0.001)) - box_pos;
        scale_snap = round(box_pos + box_size + vec2(0.001, 0.001)) - box_pos - pos_snap - box_size;
    }

    let pos = box_pos + pos_snap;
    let size = box_size + scale_snap;
    let border_radius = min(input.border_radius, vec4(min(input.scale.x, input.scale.y) / 2.0)) * globals.scale;
    let border_widths = snap_border_widths(input.border_widths * globals.scale);

    // Radii are [top-left, top-right, bottom-right, bottom-left], widths [top, right, bottom, left].
    // One pixel past the corners and the border, every pixel center is fully inside the fill.
    let r = border_radius;
    let w = border_widths;
    let inset_start = vec2(max(max(r.x, r.w), w.w), max(max(r.x, r.y), w.x)) + 1.0;
    let inset_end = vec2(max(max(r.y, r.z), w.y), max(max(r.w, r.z), w.z)) + 1.0;

    let outer_start = pos - vec2(0.5, 0.5);
    let outer_end = pos + size + vec2(0.5, 0.5);
    let inner_start = clamp(pos + inset_start, outer_start, outer_end);
    let inner_end = clamp(pos + size - inset_end, inner_start, outer_end);

    let index = input.vertex_index / 6u;
    let cell = select(index + u32(index >= 4u), 4u, index == 8u);
    let grid = vec2(cell % 3u, cell / 3u);

    let start = select(select(inner_end, inner_start, grid == vec2(1u)), outer_start, grid == vec2(0u));
    let end = select(select(outer_end, inner_end, grid == vec2(1u)), inner_start, grid == vec2(0u));
    let vertex = mix(start, end, vertex_position(input.vertex_index % 6u));

    out.position = to_clip(vec4<f32>(vertex, 0.0, 1.0));
    out.color = premultiply(input.color);
    out.border_color = premultiply(input.border_color);
    out.pos = pos;
    out.scale = size;
    out.border_radius = border_radius;
    out.border_widths = border_widths;

    return out;
}

// The middle cell of `solid_vs_split`.
@fragment
fn solid_fs_fill(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    // css:begin
    return input.color * globals.opacity;
    // css:end
    // css:off     return input.color;
}

// PROBE: which factor of solid_fs_plain goes to zero in a hole.
@fragment
fn solid_fs_probe_a(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let local_pos = to_local(input.position.xy);
    let dist = rounded_box_sdf(-(local_pos - input.pos - input.scale * 0.5) * 2.0, input.scale, input.border_radius * 2.0) / 2.0;
    return vec4(edge_coverage(dist), layer_clip_alpha(local_pos), clamp(-dist / 8.0, 0.0, 1.0), 1.0);
}

@fragment
fn solid_fs_probe_b(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    return vec4(fract(input.pos / 64.0), fract(input.scale.x / 256.0), 1.0);
}

@fragment
fn solid_fs_probe_c(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let local_pos = to_local(input.position.xy);
    return vec4(fract(local_pos / 64.0), fract(input.scale.y / 16.0), 1.0);
}

@fragment
fn solid_fs_probe_d(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb, 1.0);
}

fn probe_plain_body(input: SolidVertexOutput) -> vec4<f32> {
    let local_pos = to_local(input.position.xy);
    var dist = rounded_box_sdf(-(local_pos - input.pos - input.scale * 0.5) * 2.0, input.scale, input.border_radius * 2.0) / 2.0;
    let bw = input.border_widths;
    let max_border_width = max(max(bw.x, bw.y), max(bw.z, bw.w));
    let all_equal = bw.x == bw.y && bw.y == bw.z && bw.z == bw.w;
    var mixed_color = input.color;
    if max_border_width > 0.0 {
        var padding_dist = dist + bw.x;
        if !all_equal {
            padding_dist = padding_edge_distance(local_pos, input.pos, input.scale, input.border_radius, bw);
        }
        mixed_color = border_over(input.color, input.border_color, border_fraction(dist, padding_dist) * 1.0);
    }
    return vec4(edge_coverage(dist), layer_clip_alpha(local_pos), select(0.25, 0.75, max_border_width > 0.0), mixed_color.g);
}

// The body of solid_fs_plain, its factors shown opaque.
@fragment
fn solid_fs_probe_e(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    return vec4(probe_plain_body(input).xyz, 1.0);
}

// The colour solid_fs_plain returns, made opaque.
@fragment
fn solid_fs_probe_f(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let f = probe_plain_body(input);
    let c = input.color * f.x * f.y;
    return vec4(c.rgb, 1.0);
}

// Every varying solid_fs_plain reads, folded into the output.
@fragment
fn solid_fs_probe_g(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let s = dot(input.border_color, vec4(1.0)) + dot(input.border_widths, vec4(1.0)) + dot(input.border_radius, vec4(1.0));
    return vec4(fract(input.pos.x / 64.0), fract(s + input.scale.y / 16.0), input.color.g, 1.0);
}

// solid_fs_plain itself, a copy.
@fragment
fn solid_fs_probe_h(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let f = probe_plain_body(input);
    return input.color * f.x * f.y;
}

// The alpha solid_fs_plain computes, shown in red, opaque.
@fragment
fn solid_fs_probe_i(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let f = probe_plain_body(input);
    let c = input.color * f.x * f.y;
    return vec4(c.a, c.g, c.b, 1.0);
}

// solid_fs_plain with the alpha from coverage alone.
@fragment
fn solid_fs_probe_j(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let f = probe_plain_body(input);
    let c = input.color * f.x * f.y;
    return vec4(c.rgb, f.x * f.y);
}

// The colour's alpha alone, in red, opaque.
@fragment
fn solid_fs_probe_k(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let f = probe_plain_body(input);
    return vec4(input.color.a, input.color.g * f.x * f.y, 0.5, 1.0);
}
