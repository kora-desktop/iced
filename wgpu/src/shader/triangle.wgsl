struct Globals {
    transform: mat4x4<f32>,
    grid: vec2<f32>,
}

@group(0) @binding(0) var<uniform> globals: Globals;

/// Where a corner lands, on the grid the rasterizer rounds it to, so that a mesh drawn
/// elsewhere on its page covers the same samples.
fn place(position: vec2<f32>) -> vec4<f32> {
    let placed = globals.transform * vec4<f32>(position, 0.0, 1.0);

    return vec4<f32>(round(placed.xy * globals.grid) / globals.grid, placed.zw);
}
