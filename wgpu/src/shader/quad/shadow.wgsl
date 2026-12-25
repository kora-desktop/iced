// A box's outset shadow, drawn once into a mask and sampled from then on. The blur adds up
// sixteen slices per pixel (see `blurred_rows`), and it is the same picture in every frame.
//
// A long box has a short mask: past the reach of its corners a shadow does not change along a
// side, so the mask leaves out the middle.

struct MaskInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) radii: vec4<f32>,
    // xy = the size of the shadow's box without what is left out, z = how far it stands from
    // the mask's edges, w = the blur's deviation
    @location(1) shape: vec4<f32>,
}

struct MaskOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) radii: vec4<f32>,
    @location(1) @interpolate(flat) shape: vec4<f32>,
}

@vertex
fn mask_vs_main(input: MaskInput) -> MaskOutput {
    // One triangle over the whole mask.
    let corner = vec2<f32>(vec2((input.vertex_index << 1u) & 2u, input.vertex_index & 2u));
    return MaskOutput(vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0), input.radii, input.shape);
}

@fragment
fn mask_fs_main(input: MaskOutput) -> @location(0) vec4<f32> {
    let lo = vec2(input.shape.z);
    let covered = blurred_box(input.position.xy, lo, lo + input.shape.xy, input.radii, input.radii, input.shape.w);
    return vec4(covered, 0.0, 0.0, 1.0);
}

@group(1) @binding(0) var mask: texture_2d<f32>;
@group(1) @binding(1) var mask_sampler: sampler;

// As `SolidVertexInput`, but for `border_only`: how its box fits the mask (see `Shadow::place`).
struct KeptInput {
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
    @location(10) shadow_spread_radius: f32,
    @location(11) snap: u32,
    @location(12) place: u32,
}

struct KeptOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) border_color: vec4<f32>,
    @location(2) @interpolate(flat) pos_and_scale: vec4<f32>,
    @location(3) @interpolate(flat) border_radius: vec4<f32>,
    @location(4) @interpolate(flat) border_widths: vec4<f32>,
    @location(5) @interpolate(flat) shadow_color: vec4<f32>,
    // xy = the corner of the shadow's box, zw = its size
    @location(6) @interpolate(flat) shadow_box: vec4<f32>,
    // xy = what the mask leaves out of the middle, z = how far the box stands from its edges
    @location(7) @interpolate(flat) cut: vec3<f32>,
}

// Vertices 0..24 draw the box and its shadow around the largest rectangle inside its corners and
// border, whose pixels are all fill, and 24..30 that rectangle: a box without a fill needs none.
@vertex
fn kept_vs_main(input: KeptInput) -> KeptOutput {
    var out: KeptOutput;

    let box_pos = input.pos * globals.scale;
    let box_size = input.scale * globals.scale;
    var pos = box_pos;
    var size = box_size;
    if (input.snap & 1u) != 0u {
        pos = round(box_pos + vec2(0.001, 0.001));
        size = round(box_pos + box_size + vec2(0.001, 0.001)) - pos;
    }

    let spread = input.shadow_spread_radius * globals.scale;
    let offset = input.shadow_offset * globals.scale;
    let reach = 1.5 * input.shadow_blur_radius * globals.scale + max(spread, 0.0);
    let start = pos - max(-offset, vec2(0.0)) - reach - 0.5;
    let end = pos + size + max(offset, vec2(0.0)) + reach + 0.5;

    // Radii are [top-left, top-right, bottom-right, bottom-left], widths [top, right, bottom, left].
    let r = min(input.border_radius, vec4(min(input.scale.x, input.scale.y) / 2.0)) * globals.scale;
    let w = snap_border_widths(input.border_widths * globals.scale);
    let border = vec4(w.w, w.x, w.y, w.z);
    let corners = vec4(max(r.x, r.w), max(r.x, r.y), max(r.y, r.z), max(r.w, r.z));
    let wide = hole(pos, size, max(border, vec4(corners.x, 0.0, corners.z, 0.0)));
    let tall = hole(pos, size, max(border, vec4(0.0, corners.y, 0.0, corners.w)));
    let area = vec2(wide.z - wide.x, tall.z - tall.x) * vec2(wide.w - wide.y, tall.w - tall.y);
    let inner = select(tall, wide, area.x >= area.y);

    // Above it, below it, left of it, right of it, and itself.
    var low = inner.xy;
    var high = inner.zw;
    switch input.vertex_index / 6u {
        case 0u: { low = start; high = vec2(end.x, inner.y); }
        case 1u: { low = vec2(start.x, inner.w); high = end; }
        case 2u: { low = vec2(start.x, inner.y); high = inner.xw; }
        case 3u: { low = inner.zy; high = vec2(end.x, inner.w); }
        default: {}
    }

    out.position = to_clip(vec4<f32>(mix(low, high, vertex_position(input.vertex_index % 6u)), 0.0, 1.0));
    out.color = premultiply(input.color);
    out.border_color = premultiply(input.border_color);
    out.pos_and_scale = vec4(pos, size);
    out.border_radius = r;
    out.border_widths = w;
    out.shadow_color = premultiply(input.shadow_color);
    out.shadow_box = vec4(pos + offset - spread, size + 2.0 * spread);
    let ends = vec2<f32>(vec2(input.place, input.place >> 12u) & vec2(0xfffu));
    out.cut = vec3(select(vec2(0.0), out.shadow_box.zw - ends, ends > vec2(0.0)), f32(input.place >> 24u));
    return out;
}

// The box at `pos` of `size` without `inset` [left, top, right, bottom] and a pixel more, as its
// two corners.
fn hole(pos: vec2<f32>, size: vec2<f32>, inset: vec4<f32>) -> vec4<f32> {
    let low = pos + min(inset.xy + 1.0, size * 0.5);
    return vec4(low, max(pos + size - inset.zw - 1.0, low));
}

// `solid_fs_main` for an outset shadow and a solid border in a layer without a rounded clip.
@fragment
fn kept_fs_main(input: KeptOutput) -> @location(0) vec4<f32> {
    let at = input.position.xy;
    let pos = input.pos_and_scale.xy;
    let size = input.pos_and_scale.zw;
    let bw = input.border_widths;
    let dist = rounded_box_sdf(-(at - pos - size * 0.5) * 2.0, size, input.border_radius * 2.0) / 2.0;
    let quad_alpha = edge_coverage(dist);

    var color = input.color;
    if max(max(bw.x, bw.y), max(bw.z, bw.w)) > 0.0 {
        var padding_dist = dist + bw.x;
        if !(bw.x == bw.y && bw.y == bw.z && bw.z == bw.w) {
            padding_dist = padding_edge_distance(at, pos, size, input.border_radius, bw);
        }
        color = border_over(color, input.border_color, border_fraction(dist, padding_dist));
    }

    // Right of and below its middle, the mask stands at the end of the box.
    let from_corner = at - input.shadow_box.xy;
    let half = (input.shadow_box.zw - input.cut.xy) * 0.5;
    var on_mask = select(max(from_corner - input.cut.xy, half), from_corner, from_corner <= half);
    // Where the box is on the target adds a hair to it, which could change what is read.
    on_mask = round(on_mask * 256.0) / 256.0;
    let texel = (on_mask + input.cut.z) / vec2<f32>(textureDimensions(mask));
    let shadow = textureSampleLevel(mask, mask_sampler, texel, 0.0).x;

    return mix(color * quad_alpha, input.shadow_color, (1.0 - quad_alpha) * shadow);
}
