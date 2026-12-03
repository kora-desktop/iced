//! Parses every WGSL shader of the renderer at build time.
//!
//! The parsed naga module ships in the binary, so a phone does not spend tens of milliseconds of
//! its launch parsing WGSL. The joined WGSL ships too, for WebGPU and as a fallback.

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
}
