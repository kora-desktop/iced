// One pass of a group's filters.

struct Uniforms {
    // The rows of the color matrix, and what it adds.
    red: vec4<f32>,
    green: vec4<f32>,
    blue: vec4<f32>,
    alpha: vec4<f32>,
    add: vec4<f32>,
    // The color of the shadow, premultiplied.
    color: vec4<f32>,
    // xy: the size of the source, in pixels. zw: how far the shadow is moved,
    // or which way to blur.
    source: vec4<f32>,
    // x: what to do. y: source pixels to a target pixel. z: the standard
    // deviation. w: whether the colors are linear.
    params: vec4<f32>,
    // The box, left top right bottom, a sharp shadow moved part of a pixel is
    // resampled in; empty for any other.
    within: vec4<f32>,
    // x: 1 to find the edge pixels repeated past the source, rather than
    // nothing.
    edge: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var u_sampler: sampler;
@group(0) @binding(2) var u_source: texture_2d<f32>;
@group(0) @binding(3) var u_shadow: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// Whether a pixel of the source is inside it.
fn inside(position: vec2<f32>) -> f32 {
    return select(0.0, 1.0, all(position > vec2<f32>(0.0)) && all(position < u.source.xy));
}

fn held(position: vec2<f32>) -> vec2<f32> {
    return select(position, clamp(position, vec2<f32>(0.5), u.source.xy - 0.5), u.edge.x > 0.5);
}

fn source(wanted: vec2<f32>) -> vec4<f32> {
    let position = held(wanted);
    let size = vec2<f32>(textureDimensions(u_source));
    return textureSampleLevel(u_source, u_sampler, position / size, 0.0) * inside(position);
}

fn shadow(wanted: vec2<f32>) -> f32 {
    let position = held(wanted);
    let size = vec2<f32>(textureDimensions(u_shadow));
    return textureSampleLevel(u_shadow, u_sampler, position / size, 0.0).a * inside(position);
}

fn encode(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(max(linear, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}

fn decode(srgb: vec3<f32>) -> vec3<f32> {
    let low = srgb / 12.92;
    let high = pow((srgb + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, srgb <= vec3<f32>(0.04045));
}

fn recolor(color: vec4<f32>) -> vec4<f32> {
    if (color.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    var plain = vec4<f32>(color.rgb / color.a, color.a);
    if (u.params.w > 0.5) {
        plain = vec4<f32>(encode(plain.rgb), plain.a);
    }
    var out = vec4<f32>(
        dot(u.red, plain),
        dot(u.green, plain),
        dot(u.blue, plain),
        dot(u.alpha, plain)
    );
    out = clamp(out + u.add, vec4<f32>(0.0), vec4<f32>(1.0));
    if (u.params.w > 0.5) {
        out = vec4<f32>(decode(out.rgb), out.a);
    }
    return vec4<f32>(out.rgb * out.a, out.a);
}

fn blur(position: vec2<f32>) -> vec4<f32> {
    let sigma = u.params.z;
    let reach = i32(ceil(3.0 * sigma));
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    for (var i = -reach; i <= reach; i++) {
        let at = f32(i) / sigma;
        let weight = exp(-0.5 * at * at);
        sum += source(position + u.source.zw * f32(i)) * weight;
        total += weight;
    }
    return sum / total;
}

@fragment
fn fs_main(@builtin(position) target_position: vec4<f32>) -> @location(0) vec4<f32> {
    let position = target_position.xy * u.params.y;
    if (u.params.x < 0.5) {
        return source(position);
    }
    if (u.params.x < 1.5) {
        return recolor(source(position));
    }
    if (u.params.x < 2.5) {
        return blur(position);
    }
    let color = source(position);
    return color + u.color * under(position) * (1.0 - color.a);
}

// The shadow under a pixel. A sharp one moved part of a pixel fills its box
// moved by whole pixels, sampled back and held at the box's edge pixels.
fn under(position: vec2<f32>) -> f32 {
    let within = u.within;
    if (within.z <= within.x) {
        return shadow(position - u.source.zw);
    }
    let back = position - floor(u.source.zw + 0.5);
    if (any(back < within.xy) || any(back > within.zw)) {
        return 0.0;
    }
    return shadow(clamp(position - u.source.zw, within.xy + 0.5, within.zw - 0.5));
}
