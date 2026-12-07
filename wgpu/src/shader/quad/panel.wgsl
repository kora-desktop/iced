struct PanelVertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) bounds: vec4<f32>,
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
    // The color, and the style of each side in four bits.
    @location(8) fill: vec3<u32>,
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
}

@vertex
fn panel_vs_main(input: PanelVertexInput) -> PanelVertexOutput {
    var out: PanelVertexOutput;

    let lo = round(input.bounds.xy * globals.scale + 0.001);
    let hi = round((input.bounds.xy + input.bounds.zw) * globals.scale + 0.001);
    let at = mix(lo, hi, vertex_position(input.vertex_index));

    out.position = globals.transform * vec4<f32>(at, 0.0, 1.0);
    out.edges = vec4<f32>(lo, hi);
    out.rx = input.rx * globals.scale;
    out.ry = input.ry * globals.scale;
    out.widths = snap_border_widths(input.widths * globals.scale);
    out.top = input.top;
    out.right = input.right;
    out.bottom = input.bottom;
    out.left = input.left;
    out.fill = input.fill;
    return out;
}

// The signed distance from `p` to a box with elliptical corners: exact along
// the sides and on the curves.
fn ellipse_box_distance(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>) -> f32 {
    let before = lo - p;
    let after = p - hi;
    var insets = array<vec2<f32>, 4>(
        before,
        vec2<f32>(after.x, before.y),
        after,
        vec2<f32>(before.x, after.y)
    );

    for (var i = 0; i < 4; i++) {
        let r = vec2<f32>(rx[i], ry[i]);
        let q = insets[i] + r;
        if (r.x > 0.0 && r.y > 0.0 && q.x > 0.0 && q.y > 0.0) {
            let k0 = length(q / r);
            let k1 = length(q / (r * r));
            return k0 * (k0 - 1.0) / k1;
        }
    }

    let d = max(before, after);
    return min(max(d.x, d.y), 0.0) + length(max(d, vec2<f32>(0.0)));
}

// Half of a corner of the line down the middle of a border, given the radius
// along and across that side, and the widths of it and of the next side. With
// no next side it ends `lead` from the edge.
fn half_corner(radius: vec2<f32>, width: f32, next: f32, lead: f32) -> vec2<f32> {
    if (radius.x <= 0.0 || radius.y <= 0.0) {
        return vec2<f32>(select(lead, next * 0.5, next > 0.0), 0.0);
    }
    let r = max(radius - vec2<f32>(next, width) * 0.5, vec2<f32>(0.0));
    return vec2<f32>(radius.x, 0.7853982 * length(r) * 0.70710678);
}

// How far into a half corner a point `q` from its center is, from 0 where the
// side becomes straight to 1 in the middle of the corner.
fn into_corner(q: vec2<f32>, radius: vec2<f32>, width: f32, next: f32) -> f32 {
    let r = max(radius - vec2<f32>(next, width) * 0.5, vec2<f32>(0.01));
    return atan2(q.x / r.x, q.y / r.y) / 0.7853982;
}

// How far along a side a point is, and how long the side is, both down the
// middle of the border between the middles of its corners.
fn along_side(p: vec2<f32>, side: i32, style: u32, edges: vec4<f32>, rx: vec4<f32>, ry: vec4<f32>, widths: vec4<f32>) -> vec2<f32> {
    let from_ = p - edges.xy;
    let to_ = edges.zw - p;
    let size = edges.zw - edges.xy;

    // The point and the length along the side, how deep the point is, and the
    // radii at each end.
    var at: f32;
    var len: f32;
    var deep: f32;
    var start: vec2<f32>;
    var end: vec2<f32>;
    var next: vec2<f32>;
    if (side == 0) {
        at = from_.x; len = size.x; deep = from_.y;
        start = vec2<f32>(rx.x, ry.x); end = vec2<f32>(rx.y, ry.y); next = widths.wy;
    } else if (side == 1) {
        at = from_.y; len = size.y; deep = to_.x;
        start = vec2<f32>(ry.y, rx.y); end = vec2<f32>(ry.z, rx.z); next = widths.xz;
    } else if (side == 2) {
        at = from_.x; len = size.x; deep = to_.y;
        start = vec2<f32>(rx.w, ry.w); end = vec2<f32>(rx.z, ry.z); next = widths.wy;
    } else {
        at = from_.y; len = size.y; deep = from_.x;
        start = vec2<f32>(ry.x, rx.x); end = vec2<f32>(ry.w, rx.w); next = widths.xz;
    }

    let width = widths[side];
    var lead = 0.0;
    if (style == 2u) {
        lead = width;
    } else if (style == 3u) {
        lead = width * 0.5;
    }
    let first = half_corner(start, width, next.x, lead);
    let last = half_corner(end, width, next.y, lead);
    let total = max(first.y + len - first.x - last.x + last.y, 0.01);

    var s = first.y + at - first.x;
    if (first.y > 0.0 && at < first.x) {
        s = first.y * (1.0 - into_corner(vec2<f32>(first.x - at, start.y - deep), start, width, next.x));
    } else if (last.y > 0.0 && at > len - last.x) {
        s = total - last.y * (1.0 - into_corner(vec2<f32>(at - len + last.x, end.y - deep), end, width, next.y));
    }
    return vec2<f32>(s, total);
}

// How much of a pixel a side covers, given how far it is from the outer and the
// inner edge of the border.
fn style_coverage(style: u32, p: vec2<f32>, side: i32, outer: f32, inner: f32, input: PanelVertexOutput) -> f32 {
    if (style == 0u) {
        return 1.0;
    }
    if (style == 1u) {
        let third = max(round((outer + inner) / 3.0), 1.0);
        return min(edge_coverage(outer - third) + edge_coverage(inner - third), 1.0);
    }

    let width = max(input.widths[side], 1.0);
    let along = along_side(p, side, style, input.edges, input.rx, input.ry, input.widths);
    if (style == 4u) {
        let turn = 3.1415927 / width * along.x;
        let high = width / 3.0;
        let away = (outer - inner) * 0.5 - high * sin(turn);
        let slope = high * 3.1415927 / width * cos(turn);
        return edge_coverage(abs(away) / sqrt(1.0 + slope * slope) - width / 6.0);
    }

    let dash = select(width, 2.0 * width, style == 2u);
    let period = along.y / max(round(along.y / (2.0 * dash)), 1.0);
    let away = abs(along.x - round(along.x / period) * period);
    if (style == 2u) {
        return edge_coverage(away - period * 0.25);
    }
    return edge_coverage(length(vec2<f32>(away, (outer - inner) * 0.5)) - width * 0.5);
}

fn side_color(side: i32, p: vec2<f32>, outer: f32, inner: f32, input: PanelVertexOutput) -> vec4<f32> {
    var shades = input.top;
    if (side == 1) {
        shades = input.right;
    } else if (side == 2) {
        shades = input.bottom;
    } else if (side == 3) {
        shades = input.left;
    }

    let shade = clamp(0.5 + (outer - inner) * 0.5, 0.0, 1.0);
    let color = mix(unpack_color(shades.xy), unpack_color(shades.zw), shade);
    let style = (input.fill.z >> (4u * u32(side))) & 15u;
    return color * style_coverage(style, p, side, outer, inner, input);
}

@fragment
fn panel_fs_main(input: PanelVertexOutput) -> @location(0) vec4<f32> {
    let p = input.position.xy;
    let lo = input.edges.xy;
    let hi = input.edges.zw;
    let widths = input.widths;
    let fill = unpack_color(input.fill.xy);

    let outer = ellipse_box_distance(p, lo, hi, input.rx, input.ry);
    let padding_lo = lo + widths.wx;
    let padding_hi = hi - widths.yz;
    var inner = 1.0e4;
    if (all(padding_lo < padding_hi)) {
        inner = ellipse_box_distance(
            p,
            padding_lo,
            padding_hi,
            max(input.rx - widths.wyyw, vec4<f32>(0.0)),
            max(input.ry - widths.xxzz, vec4<f32>(0.0))
        );
    }

    let coverage = edge_coverage(outer);
    let border = border_fraction(outer, inner);
    var color = fill;
    if (border > 0.0) {
        // The side whose border the point is the least deep in, and the next.
        var depth = array<f32, 4>(p.y - lo.y, hi.x - p.x, hi.y - p.y, p.x - lo.x);
        var side = -1;
        var other = -1;
        for (var i = 0; i < 4; i++) {
            if (widths[i] > 0.0) {
                depth[i] = depth[i] / widths[i];
                if (side < 0 || depth[i] < depth[side]) {
                    other = side;
                    side = i;
                } else if (other < 0 || depth[i] < depth[other]) {
                    other = i;
                }
            }
        }

        // Away from a curve each side keeps to its own width.
        var deep = vec2<f32>(-outer, inner);
        let left = vec2<bool>(p.x - lo.x < input.rx.x && p.y - lo.y < input.ry.x, p.x - lo.x < input.rx.w && hi.y - p.y < input.ry.w);
        let right = vec2<bool>(hi.x - p.x < input.rx.y && p.y - lo.y < input.ry.y, hi.x - p.x < input.rx.z && hi.y - p.y < input.ry.z);
        let in_corner = any(left) || any(right);
        if (!in_corner) {
            deep = vec2<f32>(depth[side], 1.0 - depth[side]) * widths[side];
        }
        var line = side_color(side, p, deep.x, deep.y, input);
        if (other >= 0) {
            let away = (depth[other] - depth[side])
                / length(vec2<f32>(1.0 / widths[side], 1.0 / widths[other]));
            if (away < 0.5) {
                if (!in_corner) {
                    deep = vec2<f32>(depth[other], 1.0 - depth[other]) * widths[other];
                }
                line = mix(side_color(other, p, deep.x, deep.y, input), line, 0.5 + away);
            }
        }
        color = line * border + fill * (1.0 - line.a * border);
    }

    return color * coverage * layer_clip_alpha(p);
}
