struct PanelVertexInput {
    @builtin(vertex_index) vertex_index: u32,
    // The top-left and the bottom-right corner, in pixels like the rest.
    @location(0) edges: vec4<f32>,
    // Of the top-left, top-right, bottom-right and bottom-left corner.
    @location(1) rx: vec4<f32>,
    @location(2) ry: vec4<f32>,
    // Top, right, bottom and left.
    @location(3) widths: vec4<f32>,
    // The colors of the outer and the inner half.
    @location(4) top: vec4<u32>,
    @location(5) right: vec4<u32>,
    @location(6) bottom: vec4<u32>,
    @location(7) left: vec4<u32>,
    // The color, and flags: the style of each side in four bits, a bit for each
    // corner that has marks, the kind of mark this is, and its corner.
    @location(8) fill: vec3<u32>,
    // The center and the radius of a dot, or the ends of a dash.
    @location(9) mark_from: vec4<f32>,
    @location(10) mark_to: vec4<f32>,
}

struct PanelVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) edges: vec4<f32>,
    @location(1) @interpolate(flat) rx: vec4<f32>,
    @location(2) @interpolate(flat) ry: vec4<f32>,
    @location(3) @interpolate(flat) widths: vec4<f32>,
    @location(4) @interpolate(flat) top: vec4<u32>,
    @location(5) @interpolate(flat) right: vec4<u32>,
    @location(6) @interpolate(flat) bottom: vec4<u32>,
    @location(7) @interpolate(flat) left: vec4<u32>,
    @location(8) @interpolate(flat) fill: vec3<u32>,
    @location(9) @interpolate(flat) mark_from: vec4<f32>,
    @location(10) @interpolate(flat) mark_to: vec4<f32>,
}

const PANEL_DOUBLE = 1u;
const PANEL_DASHED = 2u;
const PANEL_DOTTED = 3u;
const PANEL_WAVY = 4u;
const PANEL_GROOVE = 5u;
const PANEL_LINE_DASHED = 6u;
const PANEL_LINE_DOTTED = 7u;

const PANEL_DOT = 1u;
const PANEL_DASH = 2u;

@vertex
fn panel_vs_main(input: PanelVertexInput) -> PanelVertexOutput {
    var out: PanelVertexOutput;
    out.edges = input.edges;
    out.rx = input.rx;
    out.ry = input.ry;
    out.widths = input.widths;
    out.top = input.top;
    out.right = input.right;
    out.bottom = input.bottom;
    out.left = input.left;
    out.fill = input.fill;
    out.mark_from = input.mark_from;
    out.mark_to = input.mark_to;

    var lo = input.edges.xy;
    var hi = input.edges.zw;
    let mark = (input.fill.z >> 20u) & 3u;
    if (mark != 0u) {
        // The part of its corner that a mark is in, from the outer corner.
        let corner = i32((input.fill.z >> 22u) & 3u);
        let size = corner_size(corner, out);
        var from_ = vec2<f32>(0.0);
        var to_ = size;
        if (mark == PANEL_DOT) {
            let reach = input.mark_from.z + 2.0;
            from_ = max(floor(input.mark_from.xy - reach), from_);
            to_ = min(ceil(input.mark_from.xy + reach), to_);
        }
        let right = corner == 1 || corner == 2;
        let below = corner >= 2;
        lo = vec2<f32>(
            select(input.edges.x + from_.x, input.edges.z - to_.x, right),
            select(input.edges.y + from_.y, input.edges.w - to_.y, below)
        );
        hi = lo + to_ - from_;
    }
    // css:begin
    let loose = globals.clip_count > 0u || ((input.fill.z >> 24u) & 1u) != 0u;
    if (loose && mark == 0u) {
        // Off the pixel grid, its outer edge is smoothed.
        lo -= vec2<f32>(1.0);
        hi += vec2<f32>(1.0);
    }
    // css:end
    let at = mix(lo, hi, vertex_position(input.vertex_index));
    out.position = to_clip(vec4<f32>(at, 0.0, 1.0));
    return out;
}

// About how far `p` is out of an ellipse around the origin.
fn ellipse_distance(p: vec2<f32>, radii: vec2<f32>) -> f32 {
    let q = p / max(radii * radii, vec2<f32>(1.0e-6));
    let one = select(0.0, 1.0, all(radii > vec2<f32>(0.0)));
    return (dot(p, q) - one) / max((1.0 + one) * length(q), 1.0e-6);
}

// The widths of the upright and the level side at a corner.
fn corner_widths(corner: i32, input: PanelVertexOutput) -> vec2<f32> {
    return vec2<f32>(
        select(input.widths.w, input.widths.y, corner == 1 || corner == 2),
        select(input.widths.x, input.widths.z, corner >= 2)
    );
}

fn corner_size(corner: i32, input: PanelVertexOutput) -> vec2<f32> {
    return max(vec2<f32>(input.rx[corner], input.ry[corner]), corner_widths(corner, input));
}

fn corner_far(corner: i32) -> vec2<bool> {
    return vec2<bool>(corner == 1 || corner == 2, corner >= 2);
}

// How far a point is out of a dot. The smallest dots are a single pixel.
fn dot_distance(away: vec2<f32>, radius: f32) -> f32 {
    if (radius <= 0.5 && (any(away <= vec2<f32>(-radius)) || any(away > vec2<f32>(radius)))) {
        return 1.0;
    }
    return length(away) - radius;
}

// How far `p` is from the outer corner, inwards.
fn corner_position(corner: i32, p: vec2<f32>, edges: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(
        select(p.x - edges.x, edges.z - p.x, corner == 1 || corner == 2),
        select(p.y - edges.y, edges.w - p.y, corner >= 2)
    );
}

fn side_style(side: i32, input: PanelVertexOutput) -> u32 {
    return (input.fill.z >> (4u * u32(side))) & 15u;
}

fn side_shades(side: i32, input: PanelVertexOutput) -> vec4<u32> {
    if (side == 0) {
        return input.top;
    } else if (side == 1) {
        return input.right;
    } else if (side == 2) {
        return input.bottom;
    }
    return input.left;
}

// A straight side, some way from its outer edge.
fn side_across(side: i32, deep: f32, width: f32, input: PanelVertexOutput) -> vec4<f32> {
    let shades = side_shades(side, input);
    let outer = unpack_color(shades.xy);
    let style = side_style(side, input);
    if (style == PANEL_DOUBLE) {
        let third = width / 3.0;
        if (third < 1.0) {
            return outer;
        }
        return outer * edge_coverage(min(deep - third, width - third - deep));
    } else if (style == PANEL_GROOVE) {
        return mix(unpack_color(shades.zw), outer, edge_coverage(deep - width * 0.5));
    }
    return outer;
}

// One of the two sides at a corner.
fn corner_side(corner: i32, upright: bool, q: vec2<f32>, r: vec2<f32>, w: vec2<f32>, level: f32, input: PanelVertexOutput) -> vec4<f32> {
    var side = select(0, 2, corner >= 2);
    if (upright) {
        side = select(3, 1, corner == 1 || corner == 2);
    }
    if (all(q < r)) {
        let style = side_style(side, input);
        let shades = side_shades(side, input);
        let outer = unpack_color(shades.xy);
        if (style == PANEL_DOUBLE) {
            let gap = min(
                -ellipse_distance(q - r, r - w / 3.0),
                ellipse_distance(q - r, r - w * 2.0 / 3.0)
            );
            return outer * edge_coverage(gap);
        } else if (style == PANEL_GROOVE) {
            let inside = edge_coverage(ellipse_distance(q - r, r - w * 0.5));
            // The other side is lit the other way in these corners.
            var turned = 0.0;
            if (corner == 1 || corner == 3) {
                turned = select(1.0 - level, level, upright);
            }
            return mix(outer, unpack_color(shades.zw), inside + turned - 2.0 * inside * turned);
        }
        return outer;
    }
    if (upright) {
        return side_across(side, q.x, w.x, input);
    }
    return side_across(side, q.y, w.y, input);
}

// The border in a corner, or a mark of it.
fn corner_color(corner: i32, q: vec2<f32>, input: PanelVertexOutput) -> vec4<f32> {
    let r = vec2<f32>(input.rx[corner], input.ry[corner]);
    let w = corner_widths(corner, input);
    if (all(w == vec2<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    var d = -1.0;
    let mark = (input.fill.z >> 20u) & 3u;
    if (mark == PANEL_DOT) {
        let away = q - input.mark_from.xy;
        d = dot_distance(select(away, -away, corner_far(corner)), input.mark_from.z);
    } else if (mark == PANEL_DASH) {
        d = max(
            dot(input.mark_from.xy - q, input.mark_from.zw),
            -dot(input.mark_to.xy - q, input.mark_to.zw)
        );
    }
    if (all(q < r)) {
        d = max(d, max(
            ellipse_distance(q - r, r),
            -ellipse_distance(q - r, max(r - w, vec2<f32>(0.0)))
        ));
    }

    let level = clamp(0.5 + (q.x * w.y - q.y * w.x) / max(length(w), 1.0e-6), 0.0, 1.0);
    let color = mix(
        corner_side(corner, true, q, r, w, level, input),
        corner_side(corner, false, q, r, w, level, input),
        level
    );
    return color * edge_coverage(d);
}

fn panel_mod(value: f32, by: f32) -> f32 {
    return value - floor(value / by) * by;
}

// How much of a pixel a wave covers: level at the top and at the bottom, with
// straight slopes in between.
fn wave_coverage(p: vec2<f32>, height: f32, width: f32) -> f32 {
    let slope = height - width;
    let level = max((width - 1.0) * 2.0, 1.0);
    let half_ = slope + level;
    let deep = select(height - p.y, p.y, panel_mod(p.x, 2.0 * half_) <= half_) - width * 0.5;
    let x = panel_mod(p.x, half_);
    let away = max(-deep, max((-x - deep) * 0.70710678, (x - level - deep) * 0.70710678));
    let coverage = edge_coverage(abs(away) - width * 0.5);
    if (width <= 2.0) {
        return select(0.0, 1.0, coverage > 0.5);
    }
    return coverage;
}

fn dash_pixel(pixel: f32, dash: f32) -> f32 {
    let x = clamp(pixel, 0.0, dash - 1.0) + 0.5;
    return select(0.0, 1.0, x < dash * 0.25 || x > dash * 0.75);
}

// A side between two corners.
fn straight_side(side: i32, p: vec2<f32>, deep: f32, input: PanelVertexOutput) -> vec4<f32> {
    let style = side_style(side, input);
    let width = input.widths[side];
    if (style < PANEL_DASHED || style == PANEL_GROOVE) {
        return side_across(side, deep, width, input);
    }

    let axis = side % 2;
    // The corners at its two ends, down or to the right.
    var ends = array<vec2<i32>, 4>(vec2(0, 1), vec2(1, 2), vec2(3, 2), vec2(0, 3));
    let start = input.edges[axis] + corner_size(ends[side].x, input)[axis];
    let length_ = input.edges[axis + 2] - corner_size(ends[side].y, input)[axis] - start;
    var at = p[axis] - start;

    var coverage = 1.0;
    if (style == PANEL_DASHED) {
        // Drawn once, in whole pixels, and stretched to fit.
        let count = 4.0 * ceil(ceil(length_ / (width * 1.5)) * 0.25);
        let dash = max(floor(length_ / count * 4.0 + 0.5), 1.0);
        let period = length_ / max(floor(length_ / dash + 0.5), 1.0);
        let x = panel_mod(at, period) / period * dash - 0.5;
        coverage = mix(dash_pixel(floor(x), dash), dash_pixel(floor(x) + 1.0, dash), fract(x));
    } else if (style == PANEL_DOTTED) {
        let period = 2.0 * width;
        let used = max(floor(length_ / period), 1.0) * period;
        let half = (length_ - used) * 0.5;
        at -= sign(half) * floor(abs(half) + 0.5);
        if (length_ < period * 0.75 || at < 0.0 || at >= used) {
            return vec4<f32>(0.0);
        }
        let across = select(deep - width * 0.5, width * 0.5 - deep, side == 1 || side == 2);
        coverage = edge_coverage(
            dot_distance(vec2<f32>(panel_mod(at, period) - width, across), width * 0.5)
        );
    } else if (style == PANEL_LINE_DASHED) {
        let dash = min(3.0 * width, 64.0);
        coverage = select(0.0, 1.0, panel_mod(at, 2.0 * dash) < dash);
    } else if (style == PANEL_LINE_DOTTED) {
        let radius = width * 0.5;
        coverage = edge_coverage(
            length(vec2<f32>(panel_mod(at, 2.0 * width) - radius, deep - radius)) - radius
        );
    }
    return unpack_color(side_shades(side, input).xy) * coverage;
}

@fragment
fn panel_fs_main(input: PanelVertexOutput) -> @location(0) vec4<f32> {
    let local_pos = to_local(input.position.xy);
    let p = local_pos;

    var corner = -1;
    var fill = 1.0;
    var curved = false;
    for (var i = 3; i >= 0; i--) {
        let q = corner_position(i, p, input.edges);
        let r = vec2<f32>(input.rx[i], input.ry[i]);
        if (all(q < r)) {
            fill *= edge_coverage(ellipse_distance(q - r, r));
            curved = true;
        }
        if (all(q < corner_size(i, input))) {
            corner = i;
        }
    }

    if (((input.fill.z >> 20u) & 3u) != 0u) {
        // A mark, which keeps to its own corner.
        if (corner != i32((input.fill.z >> 22u) & 3u)) {
            return vec4<f32>(0.0);
        }
        return corner_color(corner, corner_position(corner, p, input.edges), input)
            * layer_clip_alpha(p);
    }

    // Under a warp, or turned, its edges are off the pixel grid, so they are
    // smoothed.
    // css:begin
    let warped = globals.clip_count > 0u || ((input.fill.z >> 24u) & 1u) != 0u;
    // css:end
    // css:off let warped = false;
    let deep = vec4<f32>(
        p.y - input.edges.y,
        input.edges.z - p.x,
        input.edges.w - p.y,
        p.x - input.edges.x
    );
    var line = vec4<f32>(0.0);
    if (corner >= 0) {
        if (((input.fill.z >> (16u + u32(corner))) & 1u) == 0u) {
            line = corner_color(corner, corner_position(corner, p, input.edges), input);
        }
    } else if (side_style(0, input) == PANEL_WAVY) {
        line = unpack_color(input.top.xy)
            * wave_coverage(p - input.edges.xy, input.edges.w - input.edges.y, input.widths.x);
    } else {
        let soft = select(0.0, 0.5, warped);
        for (var i = 0; i < 4; i++) {
            if (deep[i] < input.widths[i] + soft && (!warped || input.widths[i] > 0.0)) {
                line = straight_side(i, p, deep[i], input);
                if (warped) {
                    line *= edge_coverage(deep[i] - input.widths[i]);
                }
                break;
            }
        }
    }

    var color = line + unpack_color(input.fill.xy) * fill * (1.0 - line.a);
    // A curve is smoothed already, its straight sides only past it.
    if (warped && !curved) {
        color *= edge_coverage(-min(min(deep.x, deep.y), min(deep.z, deep.w)));
    }
    return color * layer_clip_alpha(p);
}
