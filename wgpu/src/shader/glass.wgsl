// Glass: what is below it, filtered, in its own shape.

struct Uniforms {
    // The rows of the map from a pixel of the target to one of the source.
    source: mat3x4<f32>,
    // The glass, in pixels of the source: x, y, width, height, and the radii
    // of its corners, clockwise from the top left.
    shape: vec4<f32>,
    shape_radii: vec4<f32>,
    // What cuts it: the rows of the map from a pixel of the target to where
    // each clip is, with the size of a pixel of the target there, and its
    // rounded rectangle there.
    backs: array<mat3x4<f32>, 4>,
    clips: array<vec4<f32>, 4>,
    clip_radii: array<vec4<f32>, 4>,
    // xy: the size of what the source holds, in pixels. z: how many clips
    // count.
    params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var u_sampler: sampler;
@group(0) @binding(2) var u_source: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// How much of a pixel `size` wide is inside a rounded rectangle.
fn coverage(position: vec2<f32>, bounds: vec4<f32>, radii: vec4<f32>, size: f32) -> f32 {
    let half_size = bounds.zw * 0.5;
    let from_center = position - bounds.xy - half_size;
    let left = from_center.x < 0.0;
    let top = from_center.y < 0.0;
    let radius = select(
        select(radii.z, radii.w, left),
        select(radii.y, radii.x, left),
        top
    );
    let q = abs(from_center) - half_size + vec2<f32>(radius);
    let distance = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    return clamp(0.5 - distance / size, 0.0, 1.0);
}

fn through(map: mat3x4<f32>, position: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(position, 1.0) * mat3x3<f32>(map[0].xyz, map[1].xyz, map[2].xyz);
}

fn clip_at(position: vec2<f32>) -> f32 {
    var covered = 1.0;
    for (var i = 0; i < i32(u.params.z); i++) {
        let at = through(u.backs[i], position);
        if (at.z <= 1.0e-4) {
            return 0.0;
        }
        covered *= coverage(at.xy / at.z, u.clips[i], u.clip_radii[i], u.backs[i][0].w);
    }
    return covered;
}

// Where a pixel of the target is in the source, for glass.
fn glass_at(position: vec2<f32>) -> vec2<f32> {
    let at = through(u.source, position);
    return at.xy / max(at.z, 1.0e-4);
}

fn sampled(at: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(u_source));
    return textureSampleLevel(u_source, u_sampler, at / size, 0.0);
}

// One of the targets the glass sees, as the glass sees it.
@fragment
fn fs_look(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = through(u.source, position.xy);
    if (at.z <= 1.0e-4) {
        return vec4<f32>(0.0);
    }
    let pixel = at.xy / at.z;
    let held = all(pixel > vec2<f32>(0.0)) && all(pixel < u.params.xy);
    return select(vec4<f32>(0.0), sampled(pixel), held) * clip_at(position.xy);
}

// The room the glass takes from what is there.
@fragment
fn fs_cut(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = glass_at(position.xy);
    return vec4<f32>(coverage(at, u.shape, u.shape_radii, u.source[0].w) * clip_at(position.xy));
}

// The glass, in that room.
@fragment
fn fs_fill(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = glass_at(position.xy);
    // Past its last pixels the texture holds something else.
    let held = clamp(at, vec2<f32>(0.5), u.params.xy - 0.5);
    return sampled(held) * coverage(at, u.shape, u.shape_radii, u.source[0].w) * clip_at(position.xy);
}
