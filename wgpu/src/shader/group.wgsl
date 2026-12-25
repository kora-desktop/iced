// Composites a group's picture through its matrix.

struct Uniforms {
    // From the unit square to where the picture lands, in clip space.
    matrix: mat4x4<f32>,
    // From the target to the unit square, in pixels.
    inverse: mat4x4<f32>,
    // The clip on the target, in pixels: x, y, width, height.
    clip: vec4<f32>,
    // The radii of the clip's corners, clockwise from the top left.
    radii: vec4<f32>,
    // xy: the part of the texture the picture fills. z: the opacity. w: how it
    // is blended.
    params: vec4<f32>,
    // Where the tiles show: left, top, right and bottom, in tiles.
    area: vec4<f32>,
    // xy: how far a tile is from the next, in tiles. zw: half a pixel.
    step: vec4<f32>,
    // The lines the outline lands between on the target, in pixels: a x + b y
    // + c is how far outside each one a point is.
    sides: array<vec4<f32>, 4>,
    // Where the texture is sampled within the outline: left, top, right and
    // bottom.
    inside: vec4<f32>,
    // The box around a smoothed outline and the pixels it partly covers, in
    // clip space: left, top, right and bottom.
    around: vec4<f32>,
    // x: 1 when the outline is smoothed.
    outlined: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var u_sampler: sampler;
@group(0) @binding(2) var u_texture: texture_2d<f32>;
@group(0) @binding(3) var u_below: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0)
    );
    let corner = corners[index];

    var out: VertexOutput;
    if (u.outlined.x > 0.5) {
        // The picture's own corners leave out pixels it partly covers: seen
        // almost from its edge, its margin lands on less than a pixel.
        out.position = vec4<f32>(mix(u.around.xy, u.around.zw, corner), 0.0, 1.0);
        out.uv = corner;
        return out;
    }
    out.position = u.matrix * vec4<f32>(corner, 0.0, 1.0);
    out.uv = corner * u.params.xy;
    return out;
}

// How much of the pixel at `position` is inside the rounded clip.
fn inside_clip(position: vec2<f32>) -> f32 {
    if (all(u.radii == vec4<f32>(0.0))) {
        return 1.0;
    }
    let half_size = u.clip.zw * 0.5;
    let from_center = position - u.clip.xy - half_size;
    let left = from_center.x < 0.0;
    let top = from_center.y < 0.0;
    let radius = select(
        select(u.radii.z, u.radii.w, left),
        select(u.radii.y, u.radii.x, left),
        top
    );
    let q = abs(from_center) - half_size + vec2<f32>(radius);
    let distance = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    let inside = clamp(0.5 - distance, 0.0, 1.0);
    // As `whole` in quad.wgsl.
    return select(inside, 1.0, inside > 0.999);
}

// Under perspective, a browser smooths only the outline of what the picture
// holds, and takes the colour of a pixel it only partly covers from just
// inside it.
fn picture(input: VertexOutput) -> vec4<f32> {
    var uv = input.uv;
    var cover = 1.0;
    if (u.outlined.x > 0.5) {
        let at = input.position.xy;
        var within = at;
        for (var i = 0; i < 2; i++) {
            // Two opposite sides less than a pixel apart cover no more than that.
            let one = u.sides[i];
            let other = u.sides[i + 2];
            let first = clamp(0.5 - (one.x * at.x + one.y * at.y + one.z), 0.0, 1.0);
            let last = clamp(0.5 - (other.x * at.x + other.y * at.y + other.z), 0.0, 1.0);
            cover *= max(min(first, last) - (1.0 - max(first, last)), 0.0);
        }
        // Past the outline the plane can lie behind the eye: such a pixel
        // takes its colour from the nearest point within.
        for (var i = 0; i < 4; i++) {
            let side = u.sides[i];
            within -= side.xy * max(side.x * within.x + side.y * within.y + side.z, 0.0);
        }
        let there = u.inverse * vec4<f32>(within, 0.0, 1.0);
        uv = max(min(there.xy / there.w * u.params.xy, u.inside.zw), u.inside.xy);
    }
    let color = textureSampleLevel(u_texture, u_sampler, uv, 0.0);
    return color * u.params.z * inside_clip(input.position.xy) * cover;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return picture(input);
}

// Keeps what is below only as far as the picture is opaque. It covers the
// whole clip, as nothing is left around the picture.
@vertex
fn vs_mask(@builtin(vertex_index) index: u32) -> VertexOutput {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));

    var out: VertexOutput;
    out.position = vec4<f32>(corner * 2.0 - 1.0, 0.0, select(0.0, 1.0, index < 3u));
    out.uv = corner;
    return out;
}

@fragment
fn fs_mask(input: VertexOutput) -> @location(0) vec4<f32> {
    let at = u.inverse * vec4<f32>(input.position.xy, 0.0, 1.0);
    var uv = vec2<f32>(-1.0);
    if (at.w > 0.0) {
        uv = at.xy / at.w;
    }
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    let color = textureSampleLevel(u_texture, u_sampler, uv * u.params.xy, 0.0);
    let kept = select(0.0, color.a * u.params.z, inside);
    // Outside a rounded clip, nothing is masked. The pipeline erases by alpha, so this
    // returns how much goes.
    return vec4<f32>(0.0, 0.0, 0.0, 1.0 - mix(1.0, kept, inside_clip(input.position.xy)));
}

// Repeats the picture all over its area.
@fragment
fn fs_tiles(input: VertexOutput) -> @location(0) vec4<f32> {
    let at = u.inverse * vec4<f32>(input.position.xy, 0.0, 1.0);
    let uv = at.xy / at.w;
    // A pixel centred on a seam belongs to the next tile, whatever floats do.
    let tile = uv - u.step.xy * floor(uv / u.step.xy + 1.0e-4);
    let shows = at.w > 0.0
        && all(uv >= u.area.xy)
        && all(uv < u.area.zw)
        && all(tile < vec2<f32>(1.0));
    // A tile's edge does not fade into the next one.
    let inside = clamp(tile, u.step.zw, max(1.0 - u.step.zw, u.step.zw));
    let color = textureSampleLevel(u_texture, u_sampler, inside * u.params.xy, 0.0);
    return select(vec4<f32>(0.0), color, shows) * u.params.z * inside_clip(input.position.xy);
}

fn luminosity(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.3, 0.59, 0.11));
}

fn least(color: vec3<f32>) -> f32 {
    return min(color.r, min(color.g, color.b));
}

fn most(color: vec3<f32>) -> f32 {
    return max(color.r, max(color.g, color.b));
}

fn with_luminosity(color: vec3<f32>, wanted: f32) -> vec3<f32> {
    let moved = color + (wanted - luminosity(color));
    let low = least(moved);
    let high = most(moved);
    if (low < 0.0) {
        return wanted + (moved - wanted) * wanted / (wanted - low);
    }
    if (high > 1.0) {
        return wanted + (moved - wanted) * (1.0 - wanted) / (high - wanted);
    }
    return moved;
}

fn with_saturation(color: vec3<f32>, wanted: f32) -> vec3<f32> {
    let low = least(color);
    let range = most(color) - low;
    if (range <= 0.0) {
        return vec3<f32>(0.0);
    }
    return (color - low) * wanted / range;
}

fn hard_light(b: f32, s: f32) -> f32 {
    let t = 2.0 * s - 1.0;
    return select(b + t - b * t, b * 2.0 * s, s <= 0.5);
}

fn soft_light(b: f32, s: f32) -> f32 {
    if (s <= 0.5) {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    let d = select(sqrt(b), ((16.0 * b - 12.0) * b + 4.0) * b, b <= 0.25);
    return b + (2.0 * s - 1.0) * (d - b);
}

fn color_dodge(b: f32, s: f32) -> f32 {
    if (b <= 0.0) { return 0.0; }
    if (s >= 1.0) { return 1.0; }
    return min(b / (1.0 - s), 1.0);
}

fn color_burn(b: f32, s: f32) -> f32 {
    if (b >= 1.0) { return 1.0; }
    if (s <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - b) / s, 1.0);
}

// The modes of core's `Blend`, in order.
fn mix_colors(b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    switch (u32(u.params.w + 0.5)) {
        case 1u: { return b * s; }
        case 2u: { return b + s - b * s; }
        case 3u: { return vec3<f32>(hard_light(s.r, b.r), hard_light(s.g, b.g), hard_light(s.b, b.b)); }
        case 4u: { return min(b, s); }
        case 5u: { return max(b, s); }
        case 6u: { return vec3<f32>(color_dodge(b.r, s.r), color_dodge(b.g, s.g), color_dodge(b.b, s.b)); }
        case 7u: { return vec3<f32>(color_burn(b.r, s.r), color_burn(b.g, s.g), color_burn(b.b, s.b)); }
        case 8u: { return vec3<f32>(hard_light(b.r, s.r), hard_light(b.g, s.g), hard_light(b.b, s.b)); }
        case 9u: { return vec3<f32>(soft_light(b.r, s.r), soft_light(b.g, s.g), soft_light(b.b, s.b)); }
        case 10u: { return abs(b - s); }
        case 11u: { return b + s - 2.0 * b * s; }
        case 12u: { return with_luminosity(with_saturation(s, most(b) - least(b)), luminosity(b)); }
        case 13u: { return with_luminosity(with_saturation(b, most(s) - least(s)), luminosity(b)); }
        case 14u: { return with_luminosity(s, luminosity(b)); }
        case 15u: { return with_luminosity(b, luminosity(s)); }
        default: { return s; }
    }
}

@fragment
fn fs_blend(input: VertexOutput) -> @location(0) vec4<f32> {
    let above = picture(input);
    let below = textureLoad(u_below, vec2<i32>(input.position.xy), 0);
    var mixed = vec3<f32>(0.0);
    if (above.a > 0.0 && below.a > 0.0) {
        mixed = mix_colors(
            min(below.rgb / below.a, vec3<f32>(1.0)),
            min(above.rgb / above.a, vec3<f32>(1.0))
        );
    }
    let color = above.rgb * (1.0 - below.a)
        + below.rgb * (1.0 - above.a)
        + mixed * above.a * below.a;
    return vec4<f32>(color, above.a + below.a * (1.0 - above.a));
}
