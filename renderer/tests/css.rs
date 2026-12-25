//! Draws the same scenes with both renderers and compares them.
//!
//! The GPU half needs an adapter, so it is ignored by default. Run it on a
//! software driver, which draws the same everywhere:
//!
//! ```sh
//! VK_DRIVER_FILES=<lvp_icd.json> WGPU_BACKEND=vulkan \
//!     cargo test -p iced_renderer --features css --test css -- --ignored
//! ```
//!
//! With `ICED_CSS_OUT` set to a directory, each scene is written there as it
//! was drawn, next to the HTML that draws it in a browser.
//!
//! Each renderer is also held to what Firefox draws of the same pages, in
//! shape and position (`css/firefox/capture.py` says how those pictures are
//! made and refreshed; `css/firefox/pull.sh` fetches them).
#![cfg(feature = "css")]
#[path = "css/firefox.rs"]
mod firefox;
#[path = "css/glass.rs"]
mod glass;
#[path = "css/grids.rs"]
mod grids;
#[path = "css/scenes.rs"]
mod scenes;

use iced_graphics::core::renderer::{Group, Headless, Panel, Quad};
use iced_graphics::core::{
    Background, Color, Degrees, Font, Gradient, Matrix, Pixels, Point, Radians, Rectangle, Size,
    Vector, border, gradient,
};
use scenes::{Scene, Target};

const SIZE: Size<u32> = Size::new(320, 200);
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

fn physical_size(scale: f32) -> Size<u32> {
    Size::new(
        (SIZE.width as f32 * scale) as u32,
        (SIZE.height as f32 * scale) as u32,
    )
}

fn load_font() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut fonts = iced_graphics::text::font_system()
            .write()
            .expect("Write font system");
        // The system may have another version of it.
        let db = fonts.raw().db_mut();
        for id in db.faces().map(|face| face.id).collect::<Vec<_>>() {
            db.remove_face(id);
        }
        fonts.load_font(std::borrow::Cow::Borrowed(scenes::FONT));
    });
}

/// Mesa's software Vulkan driver can crash when two tests make devices at
/// once, so the scenes draw one at a time.
static DRAWING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn paint<R: Target + Headless>(name: &str, scale: f32, scene: impl FnOnce(&mut R)) -> Vec<u8> {
    let _drawing = DRAWING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    load_font();
    scenes::SCALE.set(scale);
    let mut renderer = futures::executor::block_on(<R as Headless>::new(
        Font::with_name("Fira Sans"),
        Pixels(16.0),
        Some(name),
    ))
    .expect("a renderer");
    let frame = Rectangle::with_size(Size::new(SIZE.width as f32, SIZE.height as f32));

    renderer.hint(scale);
    renderer.reset(frame);
    renderer.start_layer(frame);
    scene(&mut renderer);
    renderer.end_layer();

    renderer.screenshot(physical_size(scale), scale, Color::WHITE)
}

fn draw<R: Target + Headless>(scene: &Scene, name: &str, scale: f32) -> Vec<u8> {
    let pixels = paint::<R>(name, scale, |renderer| {
        // A scene is a page: its boxes are CSS boxes.
        renderer.with_css(|renderer| scenes::draw(scene.name, renderer));
    });
    let size = physical_size(scale);

    if let Some(out) = std::env::var_os("ICED_CSS_OUT") {
        let out = std::path::Path::new(&out);
        image::save_buffer(
            out.join(format!("{}@{scale}-{name}.png", scene.name)),
            &pixels,
            size.width,
            size.height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write the picture");
        let (picture, width, height) = scenes::picture();
        image::save_buffer(
            out.join("picture.png"),
            &picture,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write the picture");
        std::fs::write(
            out.join(format!("{}.html", scene.name)),
            format!("{}{}", scenes::HEAD, scene.html),
        )
        .expect("write the page");
    }

    pixels
}

/// The share of pixels that differ by more than `by` in any channel.
fn differing(a: &[u8], b: &[u8], by: u8) -> f32 {
    let differing = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > by))
        .count();

    differing as f32 * 4.0 / a.len() as f32
}

#[test]
fn every_scene_draws() {
    for scene in &scenes::all() {
        let pixels = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", 2.0);
        assert!(
            pixels.chunks(4).any(|pixel| pixel != [255; 4]),
            "{} is blank",
            scene.name
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn both_renderers_draw_the_same() {
    let mut failed = Vec::new();

    for scene in &scenes::all() {
        let software = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", 2.0);
        let gpu = draw::<iced_wgpu::Renderer>(scene, "wgpu", 2.0);
        let some = differing(&software, &gpu, 24);
        let most = differing(&software, &gpu, 96);
        println!(
            "{}: {:.2}% differ, {:.2}% by much",
            scene.name,
            some * 100.0,
            most * 100.0
        );
        if some > scene.tolerance || most > scene.tolerance / 4.0 {
            failed.push(scene.name);
        }
    }

    assert!(failed.is_empty(), "differ: {failed:?}");
}

/// Draws every scene at every scale without letters and compares it with
/// Firefox's picture. With `ICED_FIREFOX_ALLOW` set, records what it found as
/// what each scene may still differ by instead.
fn matches_firefox<R: Target + Headless>(renderer: &str) {
    scenes::NO_TEXT.set(true);
    let allowed = firefox::allowed(renderer);
    let record = std::env::var_os("ICED_FIREFOX_ALLOW").is_some();
    let (mut found, mut failed) = (Vec::new(), Vec::new());

    for scene in &scenes::all() {
        for scale in SCALES {
            let capture = format!("{}@{scale}", scene.name);
            let reference = match firefox::picture(scene.name, scale) {
                Ok(reference) => reference,
                Err(error) => {
                    failed.push(error);
                    continue;
                }
            };
            let size = physical_size(scale);
            let ours = draw::<R>(scene, renderer, scale);
            let pixels =
                firefox::shape(&ours, &reference, size.width as usize, size.height as usize);
            let limit = allowed
                .iter()
                .find(|(name, _)| *name == capture)
                .map(|(_, allowed)| *allowed);

            match limit {
                Some(limit) if pixels > limit + firefox::slack(limit) => failed.push(format!(
                    "{capture}: {pixels} pixels off Firefox, {limit} allowed"
                )),
                Some(limit) if pixels + firefox::slack(limit) < limit => {
                    println!("{capture}: {pixels} pixels off Firefox, {limit} allowed: lower it");
                }
                None if !record => failed.push(format!("{capture}: nothing allowed yet")),
                _ => {}
            }
            found.push(format!("{capture} {pixels}"));
        }
    }

    // What this machine found, for CI to show beside what is allowed.
    std::fs::write(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("firefox-{renderer}.txt")),
        found.join("\n") + "\n",
    )
    .expect("write what was found");

    if record {
        std::fs::write(firefox::allowed_path(renderer), found.join("\n") + "\n")
            .expect("record what is allowed");
        return;
    }
    assert!(
        failed.is_empty(),
        "{renderer} drifted from Firefox:\n{}",
        failed.join("\n")
    );
}

#[test]
fn tiny_skia_matches_firefox() {
    matches_firefox::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn wgpu_matches_firefox() {
    matches_firefox::<iced_wgpu::Renderer>("wgpu");
}

/// Far more groups than fit in memory, side by side and inside one another.
fn crowd(renderer: &mut impl Target) {
    let bounds = scenes::rect(-500.0, -500.0, 2000.0, 2000.0);
    let group = Group {
        transform: Matrix::rotate(Degrees(1.0)),
        opacity: 0.9,
        ..Group::default()
    };
    for _ in 0..1500 {
        renderer.start_group(bounds, &group);
        renderer.end_group();
    }
    for _ in 0..300 {
        renderer.start_group(bounds, &group);
        scenes::fill(renderer, bounds, scenes::hex(0xff0000));
    }
    for _ in 0..300 {
        renderer.end_group();
    }
    scenes::fill(
        renderer,
        scenes::rect(0.0, 0.0, 10.0, 10.0),
        scenes::hex(0x0000ff),
    );
}

#[test]
fn too_many_groups_still_draw() {
    let pixels = paint::<iced_tiny_skia::Renderer>("tiny-skia", 2.0, crowd);
    assert_eq!(pixels[..4], [0, 0, 255, 255]);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn too_many_groups_still_draw_on_a_gpu() {
    let pixels = paint::<iced_wgpu::Renderer>("wgpu", 2.0, crowd);
    assert_eq!(pixels[..4], [0, 0, 255, 255]);
}

fn turned(bounds: Rectangle, degrees: f32) -> Group {
    Group::from(Matrix::rotate(Degrees(degrees)).around(bounds.center()))
}

/// A red box in a turned picture in another.
fn turned_twice(renderer: &mut impl Target, bounds: Rectangle) {
    renderer.start_group(bounds, &turned(bounds, 10.0));
    renderer.start_group(bounds, &turned(bounds, 10.0));
    scenes::fill(renderer, bounds, scenes::hex(0xff0000));
    renderer.end_group();
    renderer.end_group();
}

/// Turned pictures inside one that shows nothing: squeezed to a line, or past
/// the clip around it, on the page or in a faded picture. Only what comes
/// after them draws.
fn hidden(renderer: &mut impl Target, squeezed: bool, faded: bool) {
    if faded {
        let page = scenes::rect(0.0, 0.0, 320.0, 200.0);
        let fade = Group {
            opacity: 0.5,
            ..Group::default()
        };
        renderer.start_group(page, &fade);
        scenes::fill(renderer, page, Color::WHITE);
    }
    if squeezed {
        let bounds = scenes::rect(100.0, 50.0, 80.0, 80.0);
        let line = Group::from(Matrix::scale(0.0, 1.0).around(bounds.center()));
        renderer.start_group(bounds, &line);
        turned_twice(renderer, bounds);
        renderer.end_group();
    } else {
        // A corner of the turned square lands above the clip.
        let clip = scenes::rect(1.0, 30.0, 100.0, 100.0);
        let square = scenes::rect(-149.0, -120.0, 400.0, 400.0);
        renderer.start_layer(clip);
        renderer.start_group(square, &turned(square, 20.0));
        let corner = scenes::rect(-13.0, 16.0, 16.0, 16.0);
        renderer.start_layer(corner);
        turned_twice(renderer, corner);
        renderer.end_layer();
        renderer.end_group();
        renderer.end_layer();
    }
    if faded {
        renderer.end_group();
    }
    scenes::fill(
        renderer,
        scenes::rect(200.0, 100.0, 10.0, 10.0),
        scenes::hex(0x0000ff),
    );
}

fn pictures_in_a_hidden_one_draw_nothing<R: Target + Headless>(renderer: &str) {
    for (squeezed, faded) in [(true, false), (false, false), (true, true), (false, true)] {
        for scale in SCALES {
            let pixels = paint::<R>(renderer, scale, |renderer| {
                hidden(renderer, squeezed, faded);
            });
            let case = format!("squeezed: {squeezed}, faded: {faded}, at {scale}");
            let red = pixels.chunks(4).filter(|pixel| pixel[2] < 200);
            assert_eq!(red.count(), 0, "{case}");
            let blue = pixels.chunks(4).filter(|pixel| pixel[..3] == [0, 0, 255]);
            assert!(blue.count() > 0, "{case}");
        }
    }
}

#[test]
fn a_picture_in_a_hidden_one_draws_nothing() {
    pictures_in_a_hidden_one_draw_nothing::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_picture_in_a_hidden_one_draws_nothing_on_a_gpu() {
    pictures_in_a_hidden_one_draw_nothing::<iced_wgpu::Renderer>("wgpu");
}

/// Text turns a box with perspective into a picture; its far edge stays as
/// smooth as the box's without text, which a browser draws the same way.
fn text_keeps_the_outline<R: Target + Headless>(renderer: &str) {
    let scenes = scenes::all();
    let scene = scenes
        .iter()
        .find(|scene| scene.name == "perspective")
        .expect("the perspective scene");
    let [plain, text] = [false, true].map(|text| {
        scenes::NO_TEXT.set(!text);
        draw::<R>(scene, renderer, 1.0)
    });
    scenes::NO_TEXT.set(false);
    let width = physical_size(1.0).width as usize;
    // What is past the door's far border, away from its corners.
    for y in 75..120 {
        for x in 104..110 {
            let at = (y * width + x) * 4;
            for (a, b) in plain[at..at + 4].iter().zip(&text[at..at + 4]) {
                assert!(
                    a.abs_diff(*b) <= 8,
                    "({x}, {y}): {a} without text, {b} with"
                );
            }
        }
    }
}

#[test]
fn text_keeps_a_perspective_box_outline() {
    text_keeps_the_outline::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn text_keeps_a_perspective_box_outline_on_a_gpu() {
    text_keeps_the_outline::<iced_wgpu::Renderer>("wgpu");
}

/// A `clip-path` drawn as a panel in a turned box lands where the same shape
/// drawn as a quad lands: off the pixel grid, as a browser draws it.
fn turned_panel_lands_like_a_quad<R: Target + Headless>(renderer: &str) {
    let bounds = scenes::rect(225.0, 20.0, 80.0, 60.0);
    let shape = bounds.shrink(10.0);
    let turned = Matrix::rotate(Degrees(20.0)).around(bounds.center());
    for scale in SCALES {
        let [quad, panel] = [false, true].map(|panel| {
            paint::<R>(renderer, scale, |renderer| {
                renderer.with_group(bounds, &turned.into(), |renderer| {
                    renderer.with_mask(
                        bounds,
                        |renderer| scenes::fill(renderer, bounds, Color::BLACK),
                        |renderer| {
                            if panel {
                                renderer.fill_panel(Panel {
                                    bounds: shape,
                                    radii: [Size::new(15.0, 15.0); 4],
                                    color: Color::BLACK,
                                    exact: true,
                                    ..Panel::default()
                                });
                            } else {
                                renderer.fill_quad(
                                    Quad {
                                        bounds: shape,
                                        border: border::rounded(15.0),
                                        snap: true,
                                        ..Quad::default()
                                    },
                                    Color::BLACK,
                                );
                            }
                        },
                    );
                });
            })
        });
        let worst = quad
            .iter()
            .zip(&panel)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        println!("@{scale}: {worst}");
        assert!(
            worst <= 40,
            "@{scale}: the panel is {worst} levels off the quad"
        );
    }
}

#[test]
fn a_turned_panel_lands_like_a_quad() {
    turned_panel_lands_like_a_quad::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_turned_panel_lands_like_a_quad_on_a_gpu() {
    turned_panel_lands_like_a_quad::<iced_wgpu::Renderer>("wgpu");
}

/// How many whole pixels of black a picture on white holds, from the pixels it
/// partly covers too.
fn covered(pixels: &[u8]) -> f32 {
    pixels
        .chunks(4)
        .map(|pixel| f32::from(255 - pixel[1]) / 255.0)
        .sum()
}

/// A face of a cube seen almost from its edge covers as much as it is wide,
/// even where that is a part of a pixel, whatever is drawn on it.
fn thin_face_covers_its_width<R: Target + Headless>(renderer: &str) {
    let bounds = scenes::rect(110.0, 50.0, 100.0, 100.0);
    let black = Color::BLACK;
    let gradient = Gradient::Linear(
        gradient::Linear::new(Radians::from(Degrees(90.0)))
            .add_stop(0.0, black)
            .add_stop(1.0, black),
    );
    for scale in SCALES {
        for degrees in [60.0, 80.0, 87.0, 88.5, 89.2, 89.6, 89.9] {
            let map = (Matrix::perspective(400.0)
                * Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(degrees)))
            .around(bounds.center());
            let corners = [
                bounds.position(),
                Point::new(bounds.x + bounds.width, bounds.y),
                bounds.position() + Vector::new(bounds.width, bounds.height),
                Point::new(bounds.x, bounds.y + bounds.height),
            ]
            .map(|corner| map.project(corner).expect("in front of the eye"));
            let twice: f32 = (0..4)
                .map(|i| {
                    let (a, b) = (corners[i], corners[(i + 1) % 4]);
                    a.x * b.y - b.x * a.y
                })
                .sum();
            let area = twice.abs() / 2.0 * scale * scale;
            let height = bounds.height * scale;
            // tiny-skia fills a plain shape itself, by a few samples in each pixel.
            let plain = (renderer != "tiny-skia").then_some(("a colour", black.into()));
            for (kind, background) in plain
                .into_iter()
                .chain([("a gradient", Background::Gradient(gradient))])
            {
                let found = covered(&paint::<R>(renderer, scale, |renderer| {
                    renderer.with_css(|renderer| {
                        renderer.with_group(bounds, &map.into(), |renderer| {
                            scenes::fill(renderer, bounds, background);
                        });
                    });
                }));
                println!("{renderer} {kind} {degrees}@{scale}: {found:.1} of {area:.1}");
                assert!(
                    (found - area).abs() <= area * 0.02 + height * 0.06,
                    "{kind} at {degrees} degrees @{scale}: {found} pixels covered, {area} wanted"
                );
            }
        }
    }
}

#[test]
fn a_thin_face_covers_its_width() {
    thin_face_covers_its_width::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_thin_face_covers_its_width_on_a_gpu() {
    thin_face_covers_its_width::<iced_wgpu::Renderer>("wgpu");
}

/// The outline that eight shapes share, drawn in a `fine` group, stays closer
/// to the outline of one shape than without the group.
fn shared_edges_stay_smooth<R: Target + Headless>(renderer: &str) {
    let page = scenes::rect(0.0, 0.0, 320.0, 200.0);
    let bounds = scenes::rect(130.0, 70.0, 50.0, 50.0);
    // Twice this fits the page.
    let around = bounds.expand(10.0);
    let turn = |renderer: &mut R| {
        renderer.with_group(bounds, &turned(bounds, 20.0), |renderer| {
            scenes::fill(renderer, bounds, Color::BLACK);
        });
    };
    for scale in SCALES {
        let once = paint::<R>(renderer, scale, |renderer| turn(renderer));
        let [plain, fine] = [false, true].map(|fine| {
            let group = Group {
                fine,
                ..Group::default()
            };
            paint::<R>(renderer, scale, |renderer| {
                renderer.with_group(around, &group, |renderer| {
                    for _ in 0..8 {
                        turn(renderer);
                    }
                });
            })
        });
        let more = |pixels: &[u8]| covered(pixels) - covered(&once);
        let (plain, fine) = (more(&plain), more(&fine));
        println!("{renderer}@{scale}: {plain:.0} pixels more, {fine:.0} in a fine group");
        assert!(plain > 60.0, "@{scale}: {plain}");
        assert!(fine < plain * 0.6, "@{scale}: {fine} against {plain}");
    }

    // What lies on whole pixels is the same.
    for scale in [1.0, 2.0] {
        let [plain, fine] = [false, true].map(|fine| {
            let group = Group {
                fine,
                ..Group::default()
            };
            paint::<R>(renderer, scale, |renderer| {
                renderer.with_group(around, &group, |renderer| {
                    scenes::fill(renderer, bounds, scenes::hex(0x3478f6));
                });
                // Too large to draw at twice the size: as it is.
                renderer.with_group(page, &group, |renderer| {
                    scenes::label(renderer, "Same", Point::new(20.0, 20.0), 16.0, Color::BLACK);
                });
            })
        });
        assert_eq!(differing(&plain, &fine, 0), 0.0, "@{scale}");
    }
}

#[test]
fn an_edge_shapes_share_stays_smooth() {
    shared_edges_stay_smooth::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn an_edge_shapes_share_stays_smooth_on_a_gpu() {
    shared_edges_stay_smooth::<iced_wgpu::Renderer>("wgpu");
}

/// A clip along a picture's edge shows nothing past it, wherever a box around both was moved.
fn clip_along_a_picture_shows_no_more<R: Target + Headless>(renderer: &str) {
    use iced_graphics::core::image::{FilterMethod, Handle, Image};

    let (blue, red) = ([0, 0, 255, 255], [255, 0, 0, 255]);
    let pixels: Vec<u8> = (0..88 * 24)
        .flat_map(|i| if i % 88 < 44 { blue } else { red })
        .collect();
    // Not blurred where it is drawn larger, which would mix the two.
    let image = Image::new(Handle::from_rgba(88, 24, pixels)).filter_method(FilterMethod::Nearest);
    for scale in SCALES {
        for step in 0..10 {
            let by = Vector::new(10.0 + 0.1 * step as f32, 20.33);
            let drawn = paint::<R>(renderer, scale, |renderer| {
                renderer.with_css(|renderer| {
                    renderer.with_translation(by, |renderer| {
                        renderer.with_layer(scenes::rect(0.0, 0.0, 44.0, 24.0), |renderer| {
                            let bounds = scenes::rect(0.0, 0.0, 88.0, 24.0);
                            renderer.draw_image(image.clone(), bounds, bounds);
                        });
                    });
                });
            });
            let count = |is: fn(&[u8]) -> bool| drawn.chunks(4).filter(|pixel| is(pixel)).count();
            let (blue, red) = (count(|p| p[0] < 200), count(|p| p[2] < 250));
            assert_eq!(red, 0, "moved by {by:?} @{scale}");
            let whole = (44.0 * 24.0 * scale * scale) as usize;
            assert!(
                blue.abs_diff(whole) <= whole / 10,
                "{blue} of {whole} @{scale}"
            );
        }
    }
}

#[test]
fn a_clip_along_a_picture_shows_no_more() {
    clip_along_a_picture_shows_no_more::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_clip_along_a_picture_shows_no_more_on_a_gpu() {
    clip_along_a_picture_shows_no_more::<iced_wgpu::Renderer>("wgpu");
}

/// Writes what both renderers draw of every scene at every scale.
#[test]
#[ignore = "needs a GPU adapter"]
fn write_pictures() {
    scenes::NO_TEXT.set(std::env::var_os("ICED_CSS_NO_TEXT").is_some());
    let only = std::env::var("ICED_CSS_ONLY").unwrap_or_default();
    for scene in scenes::all()
        .iter()
        .filter(|scene| scene.name.contains(&only))
    {
        for scale in SCALES {
            let _ = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", scale);
            let _ = draw::<iced_wgpu::Renderer>(scene, "wgpu", scale);
        }
    }
}
