// A linear gradient along one side of a plain box, as strips between its stops: the GPU blends
// the colors of a strip's ends across it, so a pixel costs about what one of a solid quad does.
// `gradient.wgsl` finds each pixel's color among all the stops instead.

struct FadeVertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) colors_1: vec4<u32>,
    @location(1) colors_2: vec4<u32>,
    @location(2) colors_3: vec4<u32>,
    @location(3) colors_4: vec4<u32>,
    @location(4) offsets: vec4<u32>,
    // The line it runs along: xy = start, zw = end
    @location(5) direction: vec4<f32>,
    @location(6) position_and_scale: vec4<f32>,
    @location(7) snap: u32,
}

struct FadeVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) @interpolate(flat) position_and_scale: vec4<f32>,
}

@vertex
fn fade_vs_main(input: FadeVertexInput) -> FadeVertexOutput {
    var colors = array<vec4<f32>, 8>(
        unpack_color(input.colors_1.xy),
        unpack_color(input.colors_1.zw),
        unpack_color(input.colors_2.xy),
        unpack_color(input.colors_2.zw),
        unpack_color(input.colors_3.xy),
        unpack_color(input.colors_3.zw),
        unpack_color(input.colors_4.xy),
        unpack_color(input.colors_4.zw),
    );
    let offsets_1 = unpack_u32(input.offsets.xy);
    let offsets_2 = unpack_u32(input.offsets.zw);
    var offsets = array<f32, 8>(
        offsets_1.x,
        offsets_1.y,
        offsets_1.z,
        offsets_1.w,
        offsets_2.x,
        offsets_2.y,
        offsets_2.z,
        offsets_2.w,
    );
    var last = 7;
    for (var i = 0; i <= 7; i++) {
        if offsets[i] > 1.0 {
            last = max(i - 1, 0);
            break;
        }
    }

    var pos = input.position_and_scale.xy * globals.scale;
    var size = input.position_and_scale.zw * globals.scale;
    if (input.snap & 1u) != 0u {
        let snapped = round(pos + vec2(0.001, 0.001));
        size = round(pos + size + vec2(0.001, 0.001)) - snapped;
        pos = snapped;
    }

    // Half a pixel past the box on each side, for its smoothed edges.
    let before = pos - vec2(0.5, 0.5);
    let after = pos + size + vec2(0.5, 0.5);
    let line = input.direction * globals.scale;
    let upright = abs(line.w - line.y) > abs(line.z - line.x);
    let start = select(line.x, line.y, upright);
    let reach = select(line.z, line.w, upright) - start;
    let low = select(before.x, before.y, upright);
    let high = select(after.x, after.y, upright);

    // Strip 0 ends at the first stop and strip `last + 1` starts at the last one; both keep that
    // stop's color. The ones past it are empty.
    let strip = i32(input.vertex_index / 6u);
    let corner = vertex_position(input.vertex_index % 6u);
    let far = select(corner.x, corner.y, upright) > 0.5;
    let from_ = clamp(strip - 1, 0, last);
    let to_ = clamp(strip, 0, last);

    var at = start + reach * offsets[select(from_, to_, far)];
    if strip == 0 && !far {
        at = select(high, low, reach > 0.0);
    } else if strip > last && (far || strip > last + 1) {
        at = select(low, high, reach > 0.0);
    }
    at = clamp(at, low, high);

    let range = offsets[to_] - offsets[from_];
    let share = select(0.0, ((at - start) / reach - offsets[from_]) / range, range > 0.0);
    let across = mix(before, after, corner);

    var out: FadeVertexOutput;
    out.position = to_clip(vec4<f32>(select(vec2(at, across.y), vec2(across.x, at), upright), 0.0, 1.0));
    out.color = interpolate_color(colors[from_], colors[to_], clamp(share, 0.0, 1.0));
    out.position_and_scale = vec4<f32>(pos, size);
    return out;
}

fn random(coords: vec2<f32>) -> f32 {
    return fract(sin(dot(coords, vec2(12.9898,78.233))) * 43758.5453);
}

// The noise `gradient.wgsl` hides bands with.
fn dithered(color: vec4<f32>, position: vec2<f32>) -> vec4<f32> {
    let granularity = 0.3 / 255.0;
    let noise = mix(-granularity, granularity, random(position));
    return color + vec4<f32>(vec3<f32>(noise), select(noise, 0.0, color.a > 0.9999));
}

@fragment
fn fade_fs_main(input: FadeVertexOutput) -> @location(0) vec4<f32> {
    let local_pos = to_local(input.position.xy);
    let pos = input.position_and_scale.xy;
    let size = input.position_and_scale.zw;
    let dist = rounded_box_sdf(-(local_pos - pos - size / 2.0) * 2.0, size, vec4(0.0)) / 2.0;

    return dithered(input.color, local_pos) * edge_coverage(dist);
}
