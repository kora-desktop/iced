//! Writes the launch resources for an SVG mark and a colour: `write <svg> <rrggbb> <out>`.
//! Android's go to `<out>/res`, iOS's to `<out>/Assets.xcassets`.
use std::path::Path;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [svg, colour, out] = args.as_slice() else {
        eprintln!("usage: write <svg> <rrggbb> <out>");
        std::process::exit(2);
    };
    let colour = u32::from_str_radix(colour.trim_start_matches('#'), 16).expect("Colour as rrggbb");
    let [_, red, green, blue] = colour.to_be_bytes();
    let launch = iced_mobile::Launch {
        icon: &std::fs::read(svg)?,
        background: [red, green, blue],
    };
    launch.write_android(&Path::new(out).join("res"))?;
    launch.write_ios(&Path::new(out).join("Assets.xcassets"))
}
