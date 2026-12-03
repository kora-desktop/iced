// Cached draw compositor shader
// Renders a cached texture at a given opacity within specified bounds,
// optionally through Android 12's overscroll stretch.

struct Uniforms {
    // Bounds in normalized coordinates (x, y, width, height)
    bounds: vec4<f32>,
    // params.x = opacity (0.0 to 1.0)
    // params.yz = the size of one texel in normalized coordinates
    // params.w = unused
    params: vec4<f32>,
    // The stretched bounds in normalized coordinates (x, y, width, height)
    stretch_bounds: vec4<f32>,
    // stretch.xy = the stretch intensity on each axis, zero for none
    // stretch.zw = unused
    stretch: vec4<f32>,
}

@group(0) @binding(0) var u_sampler: sampler;
@group(0) @binding(1) var<uniform> u_uniforms: Uniforms;
@group(1) @binding(0) var u_texture: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0)
    );

    let uv = uvs[vertex_index];

    // Map UV to the bounds region
    let x = u_uniforms.bounds.x + uv.x * u_uniforms.bounds.z;
    let y = u_uniforms.bounds.y + uv.y * u_uniforms.bounds.w;

    // Convert to clip space (-1 to 1)
    let clip_x = x * 2.0 - 1.0;
    let clip_y = 1.0 - y * 2.0;

    var output: VertexOutput;
    output.position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    output.uv = uv;
    return output;
}

// AOSP's INTERPOLATION_STRENGTH_VALUE in libs/hwui/effects/StretchEffect.cpp.
const INTERPOLATION_STRENGTH: f32 = 0.7;

// Where a pixel `position` from the start of an axis `extent` long samples
// the content: AOSP's computeOverscroll with the stretch affecting the whole
// extent (Apache License 2.0, The Android Open Source Project).
fn stretch_source(position: f32, extent: f32, intensity: f32) -> f32 {
    let stretched = extent / (1.0 + abs(intensity));
    let before = extent - position;
    let from_start = stretched
        - before / (1.0 + intensity * mix(1.0, before / extent, INTERPOLATION_STRENGTH));
    let from_end = extent
        - (stretched - position / (1.0 - intensity * mix(1.0, position / extent, INTERPOLATION_STRENGTH)));
    let moved = select(from_end, from_start, intensity > 0.0);
    return select(moved, position, intensity == 0.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // Sample from the bounds region of the texture
    var tex_coord = vec2<f32>(
        u_uniforms.bounds.x + input.uv.x * u_uniforms.bounds.z,
        u_uniforms.bounds.y + input.uv.y * u_uniforms.bounds.w
    );

    let intensity = u_uniforms.stretch.xy;
    if (any(intensity != vec2<f32>(0.0))) {
        let origin = u_uniforms.stretch_bounds.xy;
        let size = u_uniforms.stretch_bounds.zw;
        let local = tex_coord - origin;
        let moved = origin + vec2<f32>(
            stretch_source(local.x, size.x, intensity.x),
            stretch_source(local.y, size.y, intensity.y)
        );
        // Inside the bounds, sample only the bounds, as AOSP clamps its snapshot.
        let half = u_uniforms.params.yz * 0.5;
        let clamped = clamp(moved, origin + half, origin + size - half);
        let inside = all(local >= vec2<f32>(0.0)) && all(local <= size);
        tex_coord = select(tex_coord, clamped, inside);
    }

    // No mipmaps, so the level is explicit and the sample needs no uniform flow.
    let color = textureSampleLevel(u_texture, u_sampler, tex_coord, 0.0);
    let opacity = u_uniforms.params.x;

    // Premultiplied alpha: multiply all channels by opacity
    return color * opacity;
}
