struct Globals {
    transform: mat4x4<f32>,
    scale: f32,
    // css:begin
    // How much the layout of a layer drawn through a map stretches its
    // lengths: the map starts from lengths this much larger than its pixels.
    laid: f32,
    // The opacity of the groups folded into a layer drawn through a map:
    // every draw is multiplied by it. One otherwise.
    opacity: f32,
    // css:end
    // Rounded clip applied to the whole layer (physical px). `clip_bounds` is
    // [x, y, w, h]; `clip_radius` is per-corner. Ordinary layers pass a huge
    // rectangle with zero radius, so `layer_clip_alpha` stays 1.0 everywhere.
    clip_bounds: vec4<f32>,
    clip_radius: vec4<f32>,
    // css:begin
    // A layer drawn straight through a transformed group's matrix: from its
    // pixels to the target's, which may have perspective, and back. Identity
    // otherwise.
    forward: mat3x3<f32>,
    back: mat3x3<f32>,
    // How many of `clips` clip it, each in the pixels its map takes the
    // target's to.
    clip_count: u32,
    clips: array<WarpClip, 4>,
    // css:end
}

// css:begin
struct WarpClip {
    back: mat3x3<f32>,
    bounds: vec4<f32>,
    radius: vec4<f32>,
}
// css:end

@group(0) @binding(0) var<uniform> globals: Globals;

// Where a pixel of the target is in the layer's own pixels.
fn to_local(frag_pos: vec2<f32>) -> vec2<f32> {
    // css:begin
    let at = globals.back * vec3<f32>(frag_pos, 1.0);
    return at.xy / at.z;
    // css:end
    // css:off return frag_pos;
}

// css:begin
// Whether the layer is drawn through a map with perspective. A browser then
// draws it as a picture in its own pixels and smooths only the picture's
// outline, on the target's pixels.
fn projective() -> bool {
    let m = globals.forward;
    return m[0].z != 0.0 || m[1].z != 0.0;
}

// How the target's pixels move per pixel of the layer at `at`: the columns
// are the steps along its x and y.
fn steps(at: vec2<f32>) -> mat2x2<f32> {
    let m = globals.forward;
    let landed = m * vec3<f32>(at, 1.0);
    let on = landed.xy / landed.z;
    return mat2x2<f32>(
        (m[0].xy - on * m[0].z) / landed.z,
        (m[1].xy - on * m[1].z) / landed.z,
    );
}

// A distance `away` in the layer's pixels that changes by `slope` per pixel
// of the layer, measured in the target's pixels instead.
fn on_target(at: vec2<f32>, away: f32, slope: vec2<f32>) -> f32 {
    let j = steps(at);
    let det = j[0].x * j[1].y - j[1].x * j[0].y;
    let across = vec2(j[1].y * slope.x - j[0].y * slope.y, -j[1].x * slope.x + j[0].x * slope.y) / det;
    return away / max(length(across), 1e-4);
}

fn clip_away(clip: WarpClip, at: vec2<f32>) -> f32 {
    let middle = clip.bounds.xy + clip.bounds.zw * 0.5;
    return rounded_box_sdf(-(at - middle) * 2.0, clip.bounds.zw, clip.radius * 2.0) / 2.0;
}

// How far the point `on` of the target is inside the line `line` of what the
// map `back` takes the target to.
fn within_line(line: vec3<f32>, back: mat3x3<f32>, on: vec2<f32>) -> f32 {
    let there = line * back;
    return dot(there, vec3(on, 1.0)) / max(length(there.xy), 1.0e-12);
}

// How much of the pixel of the target at `on` a clip covers where it lands
// less than two pixels wide or tall, or a negative number where it does not.
// There both its edges reach a pixel, and cover no more than they are apart.
fn sliver(clip: WarpClip, on: vec2<f32>) -> f32 {
    let lo = clip.bounds.xy;
    let hi = clip.bounds.xy + clip.bounds.zw;
    let start = vec2(
        within_line(vec3(1.0, 0.0, -lo.x), clip.back, on),
        within_line(vec3(0.0, 1.0, -lo.y), clip.back, on),
    );
    let end = vec2(
        within_line(vec3(-1.0, 0.0, hi.x), clip.back, on),
        within_line(vec3(0.0, -1.0, hi.y), clip.back, on),
    );
    if all(start + end >= vec2(2.0)) {
        return -1.0;
    }
    let covered = clamp(start + 0.5, vec2(0.0), vec2(1.0)) + clamp(end + 0.5, vec2(0.0), vec2(1.0)) - 1.0;
    return max(covered.x, 0.0) * max(covered.y, 0.0);
}

// Where a pixel of the target takes its colour from in the layer's own
// pixels: under perspective, a pixel the picture's outline only partly
// covers takes the colour just inside it.
fn inside_layer(at: vec2<f32>) -> vec2<f32> {
    if globals.clip_count == 0u || !projective() {
        return at;
    }
    let bounds = globals.clips[0].bounds;
    let lo = bounds.xy + 0.5;
    return clamp(at, lo, max(lo, bounds.xy + bounds.zw - 0.5));
}

// The distance `inner` from `at` to the padding edge of a box at `pos` of
// `size`, measured so that under perspective the edge is smoothed over at
// least a pixel of the target where the box shrinks, as a browser smooths
// the picture it draws of the box.
fn padding_on_target(at: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>, inner: f32) -> f32 {
    if !projective() {
        return inner;
    }
    let x = vec2(0.25, 0.0);
    let y = vec2(0.0, 0.25);
    let device = on_target(at, inner, vec2(
        padding_edge_distance(at + x, pos, size, radius, widths) - padding_edge_distance(at - x, pos, size, radius, widths),
        padding_edge_distance(at + y, pos, size, radius, widths) - padding_edge_distance(at - y, pos, size, radius, widths),
    ) * 2.0);
    return sign(inner) * min(abs(inner), abs(device));
}

// A corner of a box at `pos` of `size`, grown outwards so that its pixels
// reach every pixel of the target it touches.
fn grown_corner(pos: vec2<f32>, size: vec2<f32>, corner: vec2<f32>) -> vec2<f32> {
    let at = pos + corner * size;
    var grow = vec2(0.5);
    // A picture sampled bilinearly reaches a pixel past its smoothed edge.
    let m = globals.forward;
    if globals.clip_count > 0u && (m[0].y != 0.0 || m[1].x != 0.0) {
        grow = vec2(1.5 / globals.laid);
    }
    if projective() {
        let j = steps(at);
        let det = j[0].x * j[1].y - j[1].x * j[0].y;
        // One pixel of the target, in the layer's pixels.
        let back = mat2x2<f32>(vec2(j[1].y, -j[0].y), vec2(-j[1].x, j[0].x)) * (1.0 / det);
        grow = max(grow, vec2(length(back[0]) + length(back[1])));
    }
    return at + (corner * 2.0 - 1.0) * grow;
}
// css:end

// Where a point in the layer's own pixels lands, in clip space.
fn to_clip(at: vec4<f32>) -> vec4<f32> {
    // css:begin
    let landed = globals.forward * vec3<f32>(at.xy, 1.0);
    return globals.transform * vec4<f32>(landed.xy, 0.0, landed.z);
    // css:end
    // css:off return globals.transform * at;
}

fn rounded_box_sdf(p: vec2<f32>, size: vec2<f32>, corners: vec4<f32>) -> f32 {
    var box_half = select(corners.yz, corners.xw, p.x > 0.0);
    var corner = select(box_half.y, box_half.x, p.y > 0.0);
    var q = abs(p) - size + corner;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - corner;
}

fn edge_coverage(distance: f32) -> f32 {
    return whole(clamp(0.5 - distance, 0.0, 1.0));
}

// `coverage`, or 1 where floats left it a hair below. Some GPUs round what they
// write down, so a hair would let a little of what is below show.
fn whole(coverage: f32) -> f32 {
    return select(coverage, 1.0, coverage > 0.999);
}

// The inner and outer edges partition a pixel; their coverages are correlated.
// Multiplying outer * (1 - inner) overcounts a subpixel stroke, changing its
// weight as a corner crosses the pixel grid. Normalize only for the material
// mix: the caller applies the outer shape's coverage exactly once afterwards.
fn stroke_coverage(outer_distance: f32, inner_distance: f32) -> f32 {
    return max(edge_coverage(outer_distance) - edge_coverage(inner_distance), 0.0);
}

// Border widths in physical pixels, snapped as CSS snaps a border width to
// device pixels: down to a whole pixel, but a border thinner than a pixel is
// one pixel wide rather than a faint anti-aliased line.
fn snap_border_widths(widths: vec4<f32>) -> vec4<f32> {
    // css:begin
    // A layer drawn through a matrix comes with its widths landed already.
    if globals.clip_count > 0u {
        return widths;
    }
    // css:end
    let hairline = widths > vec4(0.0) & widths < vec4(1.0);
    return select(floor(widths + vec4(1.0e-5)), vec4(1.0), hairline);
}

// The radii of a box's corners in pixels: a browser draws a corner between
// two drawn sides of a solid border at a whole pixel of radius.
fn corner_radii(radii: vec4<f32>, widths: vec4<f32>, color: vec4<f32>, dash: vec2<f32>) -> vec4<f32> {
    var out = radii;
    // css:begin
    if globals.clip_count == 0u && color.a > 0.0 && dash.x <= 0.0 {
        let drawn = widths > vec4(0.0); // [top, right, bottom, left]
        let between = vec4<bool>(
            drawn.x && drawn.w,
            drawn.x && drawn.y,
            drawn.z && drawn.y,
            drawn.z && drawn.w,
        );
        out = select(radii, floor(radii + vec4(1.0e-4)), between);
    }
    // css:end
    return out;
}

// Signed distance from `frag_pos` to the padding edge of the box at `pos` with
// `size`: inset by `widths` [top, right, bottom, left], each corner shrunk on
// each axis by the width of the side it meets, as CSS does, so a corner between
// sides of different widths is a quarter ellipse. Exact along the sides; at a
// corner, a first-order estimate that is exact on the curve itself.
fn padding_edge_distance(frag_pos: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>) -> f32 {
    return elliptical_padding_distance(frag_pos, pos, size, radius, radius, widths);
}

// `padding_edge_distance` for corners `across` wide and `down` tall.
fn elliptical_padding_distance(frag_pos: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, across: vec4<f32>, down: vec4<f32>, widths: vec4<f32>) -> f32 {
    let half = max(size - vec2(widths.w + widths.y, widths.x + widths.z), vec2(0.0)) * 0.5;
    let p = frag_pos - pos - vec2(widths.w, widths.x) - half;

    // The nearest corner's radii and the widths of the sides it joins.
    var corner: vec2<f32>;
    var sides: vec2<f32>;
    if p.x < 0.0 {
        corner = select(vec2(across.x, down.x), vec2(across.w, down.w), p.y > 0.0);
        sides = vec2(widths.w, select(widths.x, widths.z, p.y > 0.0));
    } else {
        corner = select(vec2(across.y, down.y), vec2(across.z, down.z), p.y > 0.0);
        sides = vec2(widths.y, select(widths.x, widths.z, p.y > 0.0));
    }

    let r = max(corner - sides, vec2(0.0));
    let q = abs(p) - half + r;

    if r.x > 0.0 && r.y > 0.0 && q.x > 0.0 && q.y > 0.0 {
        let k0 = length(q / r);
        let k1 = length(q / (r * r));
        return k0 * (k0 - 1.0) / k1;
    }

    let d = abs(p) - half;
    return min(max(d.x, d.y), 0.0) + length(max(d, vec2(0.0)));
}

// css:begin
// A corner's radius on one axis, as a browser draws a corner larger than the
// side it meets: on whole pixels of the target, at `scale` of them per pixel.
fn whole_radius(radius: vec4<f32>, widths: vec4<f32>, scale: f32) -> vec4<f32> {
    let whole = max(floor(radius * scale + vec4(1.0e-4)), widths * scale) / scale;
    return select(radius, whole, radius > widths & vec4(scale > 0.0));
}

// The distances to the outline and the padding edge of a box in a layer
// drawn through a flat matrix, its corners between two drawn sides of a
// solid border on whole pixels of the target on each axis, as a browser
// draws them; a stretched or skewed box gets quarter ellipses that way.
// `z` is zero when the layer takes another path.
fn warped_distances(frag_pos: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>, color: vec4<f32>, dash: vec2<f32>) -> vec3<f32> {
    let m = globals.forward;
    if m[0].z != 0.0 || m[1].z != 0.0 || color.a <= 0.0 || dash.x > 0.0 {
        return vec3(0.0);
    }
    let drawn = widths > vec4(0.0); // [top, right, bottom, left]
    let between = vec4<bool>(
        drawn.x && drawn.w,
        drawn.x && drawn.y,
        drawn.z && drawn.y,
        drawn.z && drawn.w,
    );
    // Radii [top-left, top-right, bottom-right, bottom-left] against the
    // sides each meets across and down.
    // How far each axis stretches, as WebRender measures it: the length the
    // first lands at, and the area kept over that.
    let major = length(m[0].xy);
    let minor = select(0.0, abs(m[0].x * m[1].y - m[0].y * m[1].x) / major, major > 0.0);
    let across = select(radius, whole_radius(radius, widths.wyyw, major), between);
    let down = select(radius, whole_radius(radius, widths.xxzz, minor), between);
    let outline = elliptical_padding_distance(frag_pos, pos, size, across, down, vec4(0.0));
    let padding = elliptical_padding_distance(frag_pos, pos, size, across, down, widths);
    return vec3(outline, padding, 1.0);
}

// A scale rounded to a power of two, up from one and down below one.
fn power_of_two(scale: f32) -> f32 {
    let inverse = scale < 1.0;
    let power = log2(select(scale, 1.0 / scale, inverse));
    var whole = select(ceil(power), floor(power), inverse);
    if abs(power - round(power)) < 1.0e-5 {
        whole = round(power);
    }
    return select(exp2(whole), exp2(-whole), inverse);
}

// How many times finer than the pixels of its layout a browser draws a box
// of `size` it puts down through the layer's flat map, at `scale` pixels per
// CSS pixel: WebRender caches it at the larger of the map's two scales, each
// a power of two, per CSS pixel, at most 2048 pixels across, and never
// coarser than the target.
fn upright_detail(size: vec2<f32>, scale: f32) -> f32 {
    let m = globals.forward;
    let major = length(m[0].xy) / globals.laid;
    let det = abs(m[0].x * m[1].y - m[0].y * m[1].x) / (globals.laid * globals.laid);
    if major <= 0.0 || det <= 0.0 {
        return 1.0;
    }
    let cached = max(power_of_two(major), power_of_two(det / major)) / scale;
    return max(min(cached, 2048.0 / (max(size.x, size.y) * globals.laid)), 1.0);
}

// Whether `at` falls in a corner piece of a box's rounded border, as wide and
// tall as its radius or the side it meets, whichever is more.
fn in_corner_piece(at: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>) -> bool {
    let p = at - pos;
    let right = p.x > size.x * 0.5;
    let bottom = p.y > size.y * 0.5;
    // Radii [top-left, top-right, bottom-right, bottom-left], widths [top, right, bottom, left].
    let r = select(select(radius.x, radius.y, right), select(radius.w, radius.z, right), bottom);
    let across = max(r, select(widths.w, widths.y, right));
    let down = max(r, select(widths.x, widths.z, bottom));
    let x = select(p.x, size.x - p.x, right);
    let y = select(p.y, size.y - p.y, bottom);
    return r > 0.0 && x < across && y < down;
}

// Whether a browser draws a box at `at` in a layer drawn through a map from a
// picture of it drawn upright in the pixels of its layout: a rounded border
// without a shadow, which the caller checks. Under a rotation, the whole box;
// under perspective, only its corner pieces, which it does not smooth apart.
// A map that stretches has its corners cached finer, which is not drawn here.
fn drawn_upright(at: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>) -> bool {
    if globals.clip_count == 0u || !any(radius > vec4(0.0)) || !any(widths > vec4(0.0)) {
        return false;
    }
    if projective() {
        return in_corner_piece(at, pos, size, radius, widths);
    }
    let m = globals.forward;
    return (m[0].y != 0.0 || m[1].x != 0.0) && upright_detail(size, 1.0) <= 1.0;
}

// The colour of a box drawn upright at `at`, smoothed over pixels of the
// picture `step` long rather than the target's.
fn upright_texel(at: vec2<f32>, step: f32, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>, fill: vec4<f32>, border: vec4<f32>, dash: vec2<f32>) -> vec4<f32> {
    var dist = rounded_box_sdf(-(at - pos - size * 0.5) * 2.0, size, radius * 2.0) / 2.0;
    var padding = padding_edge_distance(at, pos, size, radius, widths);
    let warped = warped_distances(at, pos, size, radius, widths, border, dash);
    if warped.z > 0.0 {
        dist = warped.x;
        padding = warped.y;
    }
    let dashed = dash_coverage(at, pos, size, radius, dash, max(max(widths.x, widths.y), max(widths.z, widths.w)) / 2.0);
    return border_over(fill, border, border_fraction(dist / step, padding / step) * dashed) * edge_coverage(dist / step);
}

// A box drawn upright into a picture of the pixels of its layout, a pixel
// larger all round, then put down through the layer's map with bilinear
// sampling, as a browser draws the rounded border of a rotated or skewed box.
fn upright_sampled(at: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, widths: vec4<f32>, fill: vec4<f32>, border: vec4<f32>, dash: vec2<f32>) -> vec4<f32> {
    let step = 1.0 / globals.laid;
    let corner = pos - vec2(step);
    let f = (at - corner) / step - vec2(0.5);
    let first = corner + (floor(f) + vec2(0.5)) * step;
    let t = fract(f);
    let a = upright_texel(first, step, pos, size, radius, widths, fill, border, dash);
    let b = upright_texel(first + vec2(step, 0.0), step, pos, size, radius, widths, fill, border, dash);
    let c = upright_texel(first + vec2(0.0, step), step, pos, size, radius, widths, fill, border, dash);
    let d = upright_texel(first + vec2(step, step), step, pos, size, radius, widths, fill, border, dash);
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}
// css:end

fn border_fraction(outer_distance: f32, inner_distance: f32) -> f32 {
    return stroke_coverage(outer_distance, inner_distance) / max(edge_coverage(outer_distance), 0.001);
}

// The fill with an inset shadow over it; the shadow's `band` is a share of the
// quad's coverage, so the quad's edge still masks the result exactly once.
fn inset_shadow_over(fill: vec4<f32>, shadow: vec4<f32>, band: f32) -> vec4<f32> {
    return fill + (shadow - fill * shadow.a) * band;
}

// The fill with the border painted over it, as CSS paints a border over its
// background; `coverage` is the border's share of the quad's coverage.
fn border_over(fill: vec4<f32>, border: vec4<f32>, coverage: f32) -> vec4<f32> {
    return fill + (border - fill * border.a) * coverage;
}

// The standard normal CDF, from Abramowitz and Stegun's erf 7.1.26 (error < 1.5e-7).
fn normal_cdf(x: f32) -> f32 {
    let z = abs(x) * 0.70710678;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let polynomial = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let erf = 1.0 - polynomial * exp(-z * z);
    return 0.5 + 0.5 * select(-erf, erf, x >= 0.0);
}

// How far in from its sides a corner of `radius` (horizontal, vertical) is at
// `depth` below (or above) its edge.
fn corner_inset(radius: vec2<f32>, depth: f32) -> f32 {
    if depth >= radius.y || radius.x <= 0.0 {
        return 0.0;
    }
    let t = 1.0 - depth / radius.y;
    return radius.x * (1.0 - sqrt(max(1.0 - t * t, 0.0)));
}

// The horizontal extent at height `y` of the box from `lo` to `hi`, whose corners
// have horizontal radii `rx` and vertical radii `ry` [tl, tr, br, bl].
fn box_span(y: f32, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>) -> vec2<f32> {
    let top = y - lo.y;
    let bottom = hi.y - y;
    let left = max(corner_inset(vec2(rx.x, ry.x), top), corner_inset(vec2(rx.w, ry.w), bottom));
    let right = max(corner_inset(vec2(rx.y, ry.y), top), corner_inset(vec2(rx.z, ry.z), bottom));
    return vec2(lo.x + left, hi.x - right);
}

// The share of the blurred box that rows `first`..`last` give `p`, summed over
// sixteen slices of the rows the Gaussian reaches (three deviations each way).
fn blurred_rows(p: vec2<f32>, first: f32, last: f32, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>, sigma: f32) -> f32 {
    let a = max(first, p.y - 3.0 * sigma);
    let b = min(last, p.y + 3.0 * sigma);
    if b <= a {
        return 0.0;
    }

    // Four deviations clear of every span's ends, each row gives all of its
    // Gaussian weight or none.
    let reach = 4.0 * sigma;
    let widest = max(max(rx.x, rx.w), max(rx.y, rx.z));
    if p.x < lo.x - reach || p.x > hi.x + reach {
        return 0.0;
    }
    if p.x > lo.x + widest + reach && p.x < hi.x - widest - reach {
        return normal_cdf((b - p.y) / sigma) - normal_cdf((a - p.y) / sigma);
    }

    let step = (b - a) / 16.0;
    var below = normal_cdf((a - p.y) / sigma);
    var alpha = 0.0;
    for (var i = 1; i <= 16; i++) {
        let above = normal_cdf((a + f32(i) * step - p.y) / sigma);
        let span = box_span(a + (f32(i) - 0.5) * step, lo, hi, rx, ry);
        alpha += (above - below) * (normal_cdf((span.y - p.x) / sigma) - normal_cdf((span.x - p.x) / sigma));
        below = above;
    }
    return alpha;
}

// Coverage at `p` of the box from `lo` to `hi` (corner radii `rx`, `ry`) blurred
// by a Gaussian of standard deviation `sigma`, as CSS blurs a box-shadow. Rows
// clear of the corners are integrated exactly, the rest in slices.
//
// The rows the corners reach are summed by one call to `blurred_rows` in a loop,
// and a shader calls this function once (see `shadow_coverage`): each call is a
// copy of the sliced loop, and old PowerVR Vulkan drivers run out of memory
// compiling four.
fn blurred_box(p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>, sigma: f32) -> f32 {
    if hi.x <= lo.x || hi.y <= lo.y {
        return 0.0;
    }
    let top = max(ry.x, ry.y);
    let bottom = max(ry.z, ry.w);
    // The top corners' rows and then the bottom corners', or every row when they meet.
    let meet = top + bottom >= hi.y - lo.y;
    var alpha = 0.0;
    if !meet {
        let a = max(lo.y + top, p.y - 3.0 * sigma);
        let b = min(hi.y - bottom, p.y + 3.0 * sigma);
        if b > a {
            alpha = (normal_cdf((b - p.y) / sigma) - normal_cdf((a - p.y) / sigma))
                * (normal_cdf((hi.x - p.x) / sigma) - normal_cdf((lo.x - p.x) / sigma));
        }
    }
    let bands = select(2, 1, meet);
    for (var band = 0; band < bands; band++) {
        let first = select(hi.y - bottom, lo.y, band == 0);
        let last = select(hi.y, select(lo.y + top, hi.y, meet), band == 0);
        alpha += blurred_rows(p, first, last, lo, hi, rx, ry, sigma);
    }
    return alpha;
}

// CSS's corner radii for a shadow whose box grows by `outset` (shrinks when
// negative): a corner tighter than the outset grows by less, so a square corner
// stays square.
fn spread_radii(radii: vec4<f32>, outset: f32) -> vec4<f32> {
    if outset <= 0.0 {
        return max(radii + vec4(outset), vec4(0.0));
    }
    let r = min(radii / outset, vec4(1.0)) - vec4(1.0);
    return radii + outset * (vec4(1.0) + r * r * r);
}

// How much of a quad's box-shadow shows at `p`.
//
// An outset shadow covers the box at `pos` with `size` and `radii`, moved by
// `offset`, grown by `spread` and blurred by a Gaussian of standard deviation
// half `blur`; it is only painted outside the box.
//
// An inset shadow fills the padding box (`padding_distance`; `lo` to `hi` with
// corner radii `rx`, `ry`) but for a hole: the padding box moved by `offset`,
// shrunk by `spread` and blurred by half `blur`. Its band is a share of the
// quad's coverage (`outer_distance`).
//
// One function for both keeps one copy of the blur in a shader.
fn shadow_coverage(p: vec2<f32>, inset: bool, outer_distance: f32, padding_distance: f32, pos: vec2<f32>, size: vec2<f32>, radii: vec4<f32>, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>, offset: vec2<f32>, blur: f32, spread: f32) -> f32 {
    var box_lo = pos + offset - vec2(spread);
    var box_hi = pos + size + offset + vec2(spread);
    var box_rx = spread_radii(radii, spread);
    var box_ry = box_rx;
    if inset {
        box_lo = lo + offset + vec2(spread);
        box_hi = hi + offset - vec2(spread);
        box_rx = spread_radii(rx, -spread);
        box_ry = spread_radii(ry, -spread);
    }

    // A deviation under a quarter pixel is too small to see: draw it sharp.
    if blur < 0.5 {
        let empty = box_hi.x <= box_lo.x || box_hi.y <= box_lo.y;
        if !inset {
            if empty {
                return 0.0;
            }
            return edge_coverage(rounded_box_sdf(-(p - (box_lo + box_hi) * 0.5) * 2.0, box_hi - box_lo, box_rx * 2.0) / 2.0);
        }
        // The padding box outside the hole, so coincident edges cancel rather
        // than casting a halo.
        var hole = 1.0e5;
        if !empty {
            hole = rounded_box_sdf(-(p - (box_lo + box_hi) * 0.5) * 2.0, box_hi - box_lo, min(box_rx, box_ry) * 2.0) / 2.0;
        }
        let band = stroke_coverage(padding_distance, hole);
        return min(band / max(edge_coverage(outer_distance), 0.001), 1.0);
    }

    let covered = blurred_box(p, box_lo, box_hi, box_rx, box_ry, blur * 0.5);
    if !inset {
        return covered;
    }
    let band = edge_coverage(padding_distance) * (1.0 - covered);
    return min(band / max(edge_coverage(outer_distance), 0.001), 1.0);
}

// What an outset box-shadow covers at `p` (see `shadow_coverage`).
fn outset_shadow_alpha(p: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radii: vec4<f32>, offset: vec2<f32>, blur: f32, spread: f32) -> f32 {
    return shadow_coverage(p, false, 0.0, 0.0, pos, size, radii, vec2(0.0), vec2(0.0), vec4(0.0), vec4(0.0), offset, blur, spread);
}

// How much of an inset box-shadow shows at `p` (see `shadow_coverage`).
fn inset_shadow_band(p: vec2<f32>, outer_distance: f32, padding_distance: f32, lo: vec2<f32>, hi: vec2<f32>, rx: vec4<f32>, ry: vec4<f32>, offset: vec2<f32>, blur: f32, spread: f32) -> f32 {
    return shadow_coverage(p, true, outer_distance, padding_distance, vec2(0.0), vec2(0.0), vec4(0.0), lo, hi, rx, ry, offset, blur, spread);
}

// Coverage (1 = keep, 0 = discard) of a fragment under the layer's rounded
// clip, with the same AA convention as the quad fill so trimmed corners stay
// smooth. `frag_pos` is the fragment's position in the layer's own pixels.
fn layer_clip_alpha(frag_pos: vec2<f32>) -> f32 {
    let center = globals.clip_bounds.xy + globals.clip_bounds.zw * 0.5;
    let dist = rounded_box_sdf(
        -(frag_pos - center) * 2.0,
        globals.clip_bounds.zw,
        globals.clip_radius * 2.0
    ) / 2.0;
    var alpha = clamp(0.5 - dist, 0.0, 1.0);
    // css:begin
    if globals.clip_count > 0u {
        let landed = globals.forward * vec3<f32>(frag_pos, 1.0);
        let target_pos = landed.xy / landed.z;
        for (var i = 0u; i < min(globals.clip_count, 4u); i++) {
            let clip = globals.clips[i];
            let mapped = clip.back * vec3<f32>(target_pos, 1.0);
            let at = mapped.xy / mapped.z;
            let middle = clip.bounds.xy + clip.bounds.zw * 0.5;
            var away = clip_away(clip, at);
            if i == 0u && projective() {
                away = on_target(at, away, vec2(
                    clip_away(clip, at + vec2(0.25, 0.0)) - clip_away(clip, at - vec2(0.25, 0.0)),
                    clip_away(clip, at + vec2(0.0, 0.25)) - clip_away(clip, at - vec2(0.0, 0.25)),
                ) * 2.0);
            }
            var covered = clamp(0.5 - away, 0.0, 1.0);
            if i == 0u && projective() {
                let thin = sliver(clip, target_pos);
                covered = select(covered, thin, thin >= 0.0);
            }
            alpha *= covered;
        }
    }
    // css:end
    return whole(alpha);
}

// How far along a rounded rectangle's outline a fragment sits, clockwise from
// the end of the top-left corner. `p` is the fragment relative to the top-left
// of a `size` box; `radius` is per-corner [tl, tr, br, bl]. Corners are
// measured `inset` inside the outline, on a border's centre line, where the
// browser strokes a dash.
fn outline_position(p: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, inset: f32) -> f32 {
    let quarter = 1.5707963;
    let arc = max(radius - vec4(inset), vec4(0.0)) * quarter;
    let top = size.x - radius.x - radius.y;
    let right = size.y - radius.y - radius.z;
    let bottom = size.x - radius.z - radius.w;
    let left = size.y - radius.w - radius.x;

    // Corner boxes first: the arc's angle, measured clockwise on screen.
    if p.x < radius.x && p.y < radius.x {
        var a = atan2(p.y - radius.x, p.x - radius.x);
        if a < 0.0 { a = a + 6.2831853; }
        let t = clamp((a - 3.1415927) / quarter, 0.0, 1.0);
        return top + arc.y + right + arc.z + bottom + arc.w + left + t * arc.x;
    }
    if p.x > size.x - radius.y && p.y < radius.y {
        let a = atan2(p.y - radius.y, p.x - (size.x - radius.y));
        let t = clamp((a + quarter) / quarter, 0.0, 1.0);
        return top + t * arc.y;
    }
    if p.x > size.x - radius.z && p.y > size.y - radius.z {
        let a = atan2(p.y - (size.y - radius.z), p.x - (size.x - radius.z));
        let t = clamp(a / quarter, 0.0, 1.0);
        return top + arc.y + right + t * arc.z;
    }
    if p.x < radius.w && p.y > size.y - radius.w {
        let a = atan2(p.y - (size.y - radius.w), p.x - radius.w);
        let t = clamp((a - quarter) / quarter, 0.0, 1.0);
        return top + arc.y + right + arc.z + bottom + t * arc.w;
    }

    // Otherwise the nearest straight edge.
    let d = vec4<f32>(p.y, size.x - p.x, size.y - p.y, p.x);
    let nearest = min(min(d.x, d.y), min(d.z, d.w));
    if nearest == d.x {
        return p.x - radius.x;
    }
    if nearest == d.y {
        return top + arc.y + (p.y - radius.y);
    }
    if nearest == d.z {
        return top + arc.y + right + arc.z + (size.x - radius.z - p.x);
    }
    return top + arc.y + right + arc.z + bottom + arc.w + (size.y - radius.w - p.y);
}

// Coverage of a dashed border at `frag_pos`: 1 on a dash, 0 in a gap, with a
// one-pixel ramp between. A zero pattern is solid.
fn dash_coverage(frag_pos: vec2<f32>, pos: vec2<f32>, size: vec2<f32>, radius: vec4<f32>, dash: vec2<f32>, inset: f32) -> f32 {
    let period = dash.x + dash.y;
    if dash.x <= 0.0 || period <= 0.0 {
        return 1.0;
    }
    let s = outline_position(frag_pos - pos, size, radius, inset);
    let u = s - floor(s / period) * period;
    return clamp(min(u, dash.x - u) + 0.5, 0.0, 1.0);
}
