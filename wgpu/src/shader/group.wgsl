// Composites a group's picture through its matrix.

struct Uniforms {
    // From the unit square to where the picture lands, in clip space.
    matrix: mat4x4<f32>,
    // The clip on the target, in pixels: x, y, width, height.
    clip: vec4<f32>,
    // The radii of the clip's corners, clockwise from the top left.
    radii: vec4<f32>,
    // xy: the part of the texture the picture fills. z: the opacity.
    params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var u_sampler: sampler;
@group(0) @binding(2) var u_texture: texture_2d<f32>;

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
    return clamp(0.5 - distance, 0.0, 1.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(u_texture, u_sampler, input.uv, 0.0);
    return color * u.params.z * inside_clip(input.position.xy);
}
