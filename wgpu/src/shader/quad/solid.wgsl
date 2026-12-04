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

    if bool(input.snap) {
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

    out.position = globals.transform * transform * vec4<f32>(vertex_position(input.vertex_index), 0.0, 1.0);
    out.color = premultiply(input.color);
    out.border_color = premultiply(input.border_color);
    out.pos = input.pos * globals.scale + pos_snap;
    out.scale = input.scale * globals.scale + scale_snap;
    out.border_radius = border_radius * globals.scale;
    out.border_widths = snap_border_widths(input.border_widths * globals.scale);
    out.shadow_color = premultiply(input.shadow_color);
    out.shadow_offset = input.shadow_offset * globals.scale;
    out.shadow_blur_radius = input.shadow_blur_radius * globals.scale;
    out.shadow_inset = input.shadow_inset;
    out.shadow_spread_radius = input.shadow_spread_radius * globals.scale;
    out.border_dash = input.border_dash * globals.scale;

    return out;
}

@fragment
fn solid_fs_main(
    input: SolidVertexOutput
) -> @location(0) vec4<f32> {
    var dist = rounded_box_sdf(
        -(input.position.xy - input.pos - input.scale * 0.5) * 2.0,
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
                input.position.xy,
                input.pos,
                input.scale,
                input.border_radius,
                bw
            );
        }
    }

    // An inset shadow goes over the background and under the border.
    var fill = input.color;
    if input.shadow_color.a > 0.0 && bool(input.shadow_inset) {
        let band = inset_shadow_band(
            input.position.xy,
            dist,
            padding_dist,
            input.pos + vec2(bw.w, bw.x),
            input.pos + input.scale - vec2(bw.y, bw.z),
            max(input.border_radius - vec4(bw.w, bw.y, bw.y, bw.w), vec4(0.0)),
            max(input.border_radius - vec4(bw.x, bw.x, bw.z, bw.z), vec4(0.0)),
            input.shadow_offset,
            input.shadow_blur_radius,
            input.shadow_spread_radius
        );
        fill = inset_shadow_over(fill, input.shadow_color, band);
    }

    var mixed_color = fill;
    if max_border_width > 0.0 {
        // A dashed border shows the fill in its gaps.
        let dash = dash_coverage(input.position.xy, input.pos, input.scale, input.border_radius, input.border_dash, max_border_width / 2.0);

        // Where inner and outer edges coincide (0-width sides), both coverages
        // cancel out, producing no border artifact.
        mixed_color = border_over(fill, input.border_color, border_fraction(dist, padding_dist) * dash);
    }

    let quad_alpha = edge_coverage(dist);
    let quad_color = mixed_color * quad_alpha;

    // Trim the fragment (fill + shadow) to the layer's rounded clip.
    let clip_a = layer_clip_alpha(input.position.xy);

    // An outset shadow is only painted outside the box.
    if input.shadow_color.a > 0.0 && !bool(input.shadow_inset) && quad_alpha < 1.0 {
        let shadow_alpha = outset_shadow_alpha(
            input.position.xy,
            input.pos,
            input.scale,
            input.border_radius,
            input.shadow_offset,
            input.shadow_blur_radius,
            input.shadow_spread_radius
        );

        return mix(quad_color, input.shadow_color, (1.0 - quad_alpha) * shadow_alpha) * clip_a;
    }

    return quad_color * clip_a;
}

// `solid_fs_main` for quads with no shadow and a solid border: the same pixels from a far
// smaller shader, which a phone's GL driver compiles in a fraction of the time.
@fragment
fn solid_fs_plain(
    input: SolidVertexOutput
) -> @location(0) vec4<f32> {
    var dist = rounded_box_sdf(
        -(input.position.xy - input.pos - input.scale * 0.5) * 2.0,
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
                input.position.xy,
                input.pos,
                input.scale,
                input.border_radius,
                bw
            );
        }
        mixed_color = border_over(input.color, input.border_color, border_fraction(dist, padding_dist) * 1.0);
    }

    return mixed_color * edge_coverage(dist) * layer_clip_alpha(input.position.xy);
}

// Lab: whether `frag` is a whole pixel inside the layer's rounded clip, where its alpha is 1.
fn lab_inside_clip(frag: vec2<f32>) -> bool {
    let r = globals.clip_radius;
    let m = max(max(r.x, r.y), max(r.z, r.w)) + 1.0;
    return all(frag >= globals.clip_bounds.xy + vec2(m))
        && all(frag <= globals.clip_bounds.xy + globals.clip_bounds.zw - vec2(m));
}

fn lab_plain(input: SolidVertexOutput) -> vec4<f32> {
    var dist = rounded_box_sdf(
        -(input.position.xy - input.pos - input.scale * 0.5) * 2.0,
        input.scale,
        input.border_radius * 2.0
    ) / 2.0;

    let bw = input.border_widths;
    let max_border_width = max(max(bw.x, bw.y), max(bw.z, bw.w));
    let all_equal = bw.x == bw.y && bw.y == bw.z && bw.z == bw.w;

    var mixed_color = input.color;
    if max_border_width > 0.0 {
        var padding_dist = dist + bw.x;
        if !all_equal {
            padding_dist = padding_edge_distance(input.position.xy, input.pos, input.scale, input.border_radius, bw);
        }
        mixed_color = border_over(input.color, input.border_color, border_fraction(dist, padding_dist));
    }

    return mixed_color * edge_coverage(dist) * layer_clip_alpha(input.position.xy);
}

// Lab 'e': the plain shader with an early return for pixels deep inside the box.
@fragment
fn solid_fs_fast(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    let p = input.position.xy - input.pos - input.scale * 0.5;
    let r = input.border_radius;
    let w = input.border_widths;
    let m = max(max(max(r.x, r.y), max(r.z, r.w)), max(max(w.x, w.y), max(w.z, w.w))) + 1.0;
    if all(abs(p) < input.scale * 0.5 - vec2(m)) && lab_inside_clip(input.position.xy) {
        return input.color;
    }
    return lab_plain(input);
}

// Lab 'c': the fill color only (wrong edges), the floor of the standard varyings.
@fragment
fn solid_fs_color(input: SolidVertexOutput) -> @location(0) vec4<f32> {
    return input.color;
}

struct CompactOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) border_color: vec4<f32>,
    // The fragment's offset from the box center (physical px).
    @location(2) local: vec2<f32>,
    // Half the box size, and the half size less the edge band.
    @location(3) @interpolate(flat) half_inner: vec4<f32>,
    @location(4) @interpolate(flat) border_radius: vec4<f32>,
    @location(5) @interpolate(flat) border_widths: vec4<f32>,
}

// Lab 'v': quads without shadow or dash, with a fraction of the varyings.
@vertex
fn solid_vs_compact(input: SolidVertexInput) -> CompactOutput {
    var out: CompactOutput;

    let box_pos = input.pos * globals.scale;
    let box_size = input.scale * globals.scale;

    var pos_snap = vec2<f32>(0.0, 0.0);
    var scale_snap = vec2<f32>(0.0, 0.0);

    if bool(input.snap) {
        pos_snap = round(box_pos + vec2(0.001, 0.001)) - box_pos;
        scale_snap = round(box_pos + box_size + vec2(0.001, 0.001)) - box_pos - pos_snap - box_size;
    }

    let pos = box_pos + pos_snap;
    let size = box_size + scale_snap;
    let corner = pos - vec2(0.5, 0.5);
    let vertex = corner + vertex_position(input.vertex_index) * (size + 1.0);

    out.position = globals.transform * vec4<f32>(vertex, 0.0, 1.0);

    let border_radius = min(input.border_radius, vec4(min(input.scale.x, input.scale.y) / 2.0)) * globals.scale;
    let border_widths = snap_border_widths(input.border_widths * globals.scale);
    let r = border_radius;
    let w = border_widths;
    let band = max(max(max(r.x, r.y), max(r.z, r.w)), max(max(w.x, w.y), max(w.z, w.w))) + 1.0;

    out.color = premultiply(input.color);
    out.border_color = premultiply(input.border_color);
    out.local = vertex - (pos + size * 0.5);
    out.half_inner = vec4(size * 0.5, size * 0.5 - vec2(band));
    out.border_radius = border_radius;
    out.border_widths = border_widths;

    return out;
}

@fragment
fn solid_fs_compact(input: CompactOutput) -> @location(0) vec4<f32> {
    if all(abs(input.local) < input.half_inner.zw) && lab_inside_clip(input.position.xy) {
        return input.color;
    }

    let half = input.half_inner.xy;
    var dist = rounded_box_sdf(-input.local * 2.0, half * 2.0, input.border_radius * 2.0) / 2.0;

    let bw = input.border_widths;
    let max_border_width = max(max(bw.x, bw.y), max(bw.z, bw.w));
    let all_equal = bw.x == bw.y && bw.y == bw.z && bw.z == bw.w;

    var mixed_color = input.color;
    if max_border_width > 0.0 {
        var padding_dist = dist + bw.x;
        if !all_equal {
            let pos = input.position.xy - input.local - half;
            padding_dist = padding_edge_distance(input.position.xy, pos, half * 2.0, input.border_radius, bw);
        }
        mixed_color = border_over(input.color, input.border_color, border_fraction(dist, padding_dist));
    }

    return mixed_color * edge_coverage(dist) * layer_clip_alpha(input.position.xy);
}

// Lab 'vc': the fill color only with the compact varyings.
@fragment
fn solid_fs_compact_color(input: CompactOutput) -> @location(0) vec4<f32> {
    return input.color;
}
