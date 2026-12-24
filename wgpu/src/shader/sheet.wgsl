// Composites a picture that shares its texture with others, pixel for pixel.

@group(0) @binding(0) var u_texture: texture_2d<f32>;

struct Instance {
    @builtin(vertex_index) index: u32,
    // Where the picture lands on the target, in pixels: left, top, right and
    // bottom.
    @location(0) landing: vec4<f32>,
    // xy: from a pixel of the target to its pixel on the texture. zw: the size
    // of the target.
    @location(1) place: vec4<f32>,
    @location(2) opacity: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shift: vec2<f32>,
    @location(1) @interpolate(flat) opacity: f32,
}

@vertex
fn vs_main(input: Instance) -> VertexOutput {
    let corner = vec2<f32>(f32(input.index & 1u), f32(input.index >> 1u));
    let at = mix(input.landing.xy, input.landing.zw, corner) / input.place.zw;

    var out: VertexOutput;
    out.position = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.shift = input.place.xy;
    out.opacity = input.opacity;
    return out;
}

// A part of a target to fill, in its clip space: left, top, right and bottom.
@vertex
fn vs_part(
    @builtin(vertex_index) index: u32,
    @location(0) part: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return vec4<f32>(mix(part.xy, part.zw, corner), 0.0, 1.0);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return textureLoad(u_texture, vec2<i32>(floor(input.position.xy) + input.shift), 0)
        * input.opacity;
}
