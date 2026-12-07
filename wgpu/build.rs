//! Parses every WGSL shader of the renderer at build time.
//!
//! The parsed naga module ships in the binary, so a phone does not spend tens of milliseconds of
//! its launch parsing WGSL. The joined WGSL ships too, for WebGPU and as a fallback.
//!
//! On an iOS device it also lists the Metal libraries in `metal/` (see `src/metal.rs`).

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

/// Each shader module: the name of its constant and the files joined, in order, into its source.
const SHADERS: &[(&str, &[&str])] = &[
    ("BLIT", &["blit.wgsl"]),
    ("BLUR", &["blur.wgsl"]),
    ("CACHED_DRAW", &["cached_draw.wgsl"]),
    ("CACHED_SCALE", &["cached_scale.wgsl"]),
    ("GRADIENT_FADE", &["gradient_fade.wgsl"]),
    ("FILTER", &["filter.wgsl"]),
    ("GROUP", &["group.wgsl"]),
    ("IMAGE", &["vertex.wgsl", "color.wgsl", "image.wgsl"]),
    (
        "QUAD_SOLID",
        &["color.wgsl", "quad.wgsl", "vertex.wgsl", "quad/solid.wgsl"],
    ),
    (
        "QUAD_GRADIENT",
        &[
            "quad.wgsl",
            "vertex.wgsl",
            "quad/gradient.wgsl",
            "color.wgsl",
            "color/linear_rgb.wgsl",
        ],
    ),
    (
        "QUAD_PANEL",
        &["color.wgsl", "quad.wgsl", "vertex.wgsl", "quad/panel.wgsl"],
    ),
    (
        "QUAD_GRADIENT_CSS",
        &[
            "quad.wgsl",
            "vertex.wgsl",
            "quad/gradient.wgsl",
            "quad/gradient_css.wgsl",
            "color.wgsl",
            "color/linear_rgb.wgsl",
        ],
    ),
    (
        "TRIANGLE_SOLID",
        &["triangle.wgsl", "triangle/solid.wgsl", "color.wgsl"],
    ),
    (
        "TRIANGLE_GRADIENT",
        &[
            "triangle.wgsl",
            "triangle/gradient.wgsl",
            "color.wgsl",
            "color/linear_rgb.wgsl",
        ],
    ),
];

fn main() {
    let shader_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/shader");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    // WebGPU takes WGSL as it is, and WebGL gets fewer inter-stage varyings.
    let web = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");

    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={}", shader_dir.display());

    let mut code = String::new();

    for (name, files) in SHADERS {
        let mut source = String::new();

        for file in *files {
            let file = match *file {
                "quad/gradient.wgsl" if web => "quad/gradient_webgl.wgsl",
                file => file,
            };
            let path = shader_dir.join(file);
            println!("cargo::rerun-if-changed={}", path.display());
            source.push_str(&fs::read_to_string(&path).expect("read the shader"));
            source.push('\n');
        }

        if *name == "QUAD_GRADIENT_CSS" && !web {
            let plain = "gradient_linear(input.position.xy, input.direction,";
            for (plain, css) in [
                (
                    plain,
                    "gradient_css(input, input.direction, input.gradient_type,",
                ),
                (
                    "out.direction = input.direction * globals.scale;",
                    "out.direction = snapped_direction(input, box_pos, box_size, pos_snap, scale_snap);",
                ),
                (
                    "out.gradient_type = input.gradient_type;",
                    "out.gradient_type = smoothed_type(input);",
                ),
                (
                    "out.shadow_offset = input.shadow.xy * globals.scale;",
                    "out.shadow_offset = tile_corner(input, input.shadow.xy * globals.scale);",
                ),
                (
                    "out.shadow_inset = input.flags.x;",
                    "out.shadow_blur_spread_dash = tile_size(input, out.shadow_blur_spread_dash);
    out.shadow_inset = input.flags.x;",
                ),
            ] {
                assert!(
                    source.contains(plain),
                    "nothing to replace in {name}: {plain}"
                );
                source = source.replace(plain, css);
            }
        }

        let stem = name.to_lowercase();
        let wgsl = out_dir.join(format!("{stem}.wgsl"));
        fs::write(&wgsl, &source).expect("write the WGSL");

        let naga = if web {
            "&[]".to_owned()
        } else {
            let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|error| {
                panic!("{name} does not parse:\n{}", error.emit_to_string(&source))
            });
            let path = out_dir.join(format!("{stem}.naga"));
            fs::write(
                &path,
                bincode::serialize(&module).expect("serialize the module"),
            )
            .expect("write the module");
            format!("include_bytes!({:?})", path.display().to_string())
        };

        writeln!(
            code,
            "pub(crate) const {name}: Prepared = Prepared {{ \
             wgsl: include_str!({:?}), naga: {naga} }};",
            wgsl.display().to_string(),
        )
        .unwrap();
    }

    fs::write(out_dir.join("shaders.rs"), code).expect("write the shader table");

    let ios_device = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios")
        && env::var("CARGO_CFG_TARGET_ABI").as_deref() != Ok("sim");
    if ios_device {
        write_metal_libraries(&out_dir);
    }
}

/// Lists every `metal/<key>.metallib` for `src/metal.rs`.
fn write_metal_libraries(out_dir: &std::path::Path) {
    let metal_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("metal");
    println!("cargo::rerun-if-changed={}", metal_dir.display());

    let mut libraries: Vec<(u64, PathBuf)> = fs::read_dir(&metal_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| {
                    let path = entry.ok()?.path();
                    let key = path.file_name()?.to_str()?.strip_suffix(".metallib")?;
                    Some((u64::from_str_radix(key, 16).ok()?, path))
                })
                .collect()
        })
        .unwrap_or_default();
    libraries.sort();

    let mut code = String::from(
        "const LIBRARIES: &[wgpu::hal::metal::precompiled::PrecompiledLibrary] = &[\n",
    );
    for (key, path) in libraries {
        writeln!(
            code,
            "    wgpu::hal::metal::precompiled::PrecompiledLibrary {{ \
             key: {key:#018x}, metallib: include_bytes!({:?}) }},",
            path.display().to_string(),
        )
        .unwrap();
    }
    code.push_str("];\n");

    fs::write(out_dir.join("metal_libraries.rs"), code).expect("write the Metal library table");
}
