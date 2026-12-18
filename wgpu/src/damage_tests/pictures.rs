//! Images and icons that stay are left alone, and still there when they are drawn again.
use super::*;
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::svg::{self, Renderer as _, Svg};

const ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="red"/></svg>"#;

fn picture() -> Image {
    let pixels = (0..64 * 64u32).flat_map(|i| [(i % 251) as u8, (i % 17 * 15) as u8, 90, 255]);
    Image::new(Handle::from_rgba(64, 64, pixels.collect::<Vec<_>>()))
}

fn icon(renderer: &mut Renderer, at: Point, side: f32) {
    let bounds = Rectangle::new(at, Size::new(side, side));
    renderer.draw_svg(Svg::new(svg::Handle::from_memory(ICON)), bounds, bounds);
}

/// A page with a picture, an icon, and an icon in a faded button; a caret blinks at `caret`.
fn page_with(renderer: &mut Renderer, picture: &Image, caret: Option<Point>) {
    page(renderer, 0);
    let bounds = Rectangle::new([300.0, 20.0].into(), Size::new(64.0, 64.0));
    renderer.draw_image(picture.clone(), bounds, bounds);
    icon(renderer, Point::new(300.0, 120.0), 24.0);
    let button = Rectangle::new([210.0, 220.0].into(), Size::new(150.0, 40.0));
    renderer.with_opacity(button, 0.5, |renderer| {
        card(renderer, button);
        icon(renderer, Point::new(216.0, 226.0), 20.0);
    });
    if let Some(at) = caret {
        let caret = Rectangle::new(at, Size::new(1.0, 18.0));
        quad(renderer, caret, 0.0, Color::BLACK);
    }
}

/// Draws `draw` in both until nothing is left to draw again: the picture has landed.
fn land(kept: &mut Renderer, whole: &mut Renderer, draw: impl Fn(&mut Renderer)) {
    for _ in 0..200 {
        let apart = differs(kept, whole, &viewport(1.0), Color::WHITE, &draw);
        if apart.is_none() && kept.drawn_region.is_some_and(|region| region.area() < 1.0) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("a picture that stays is drawn again forever");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_caret_beside_pictures_is_drawn_again_alone() {
    let (mut kept, mut whole) = (renderer(), renderer());
    let picture = picture();
    land(&mut kept, &mut whole, |renderer| {
        page_with(renderer, &picture, None);
    });

    let beside = Point::new(20.0, 180.0);
    let over = Point::new(320.0, 40.0);
    for caret in [Some(beside), None, Some(over), None, Some(beside)] {
        let apart = differs(
            &mut kept,
            &mut whole,
            &viewport(1.0),
            Color::WHITE,
            |renderer| page_with(renderer, &picture, caret),
        );
        assert_eq!(apart, None, "{caret:?}");
        let area = kept.drawn_region.map(|region| region.area());
        assert!(area.is_some_and(|area| area < 400.0), "{caret:?}: {area:?}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_picture_left_alone_for_long_is_still_there() {
    let (mut kept, mut whole) = (renderer(), renderer());
    let picture = picture();
    land(&mut kept, &mut whole, |renderer| {
        page_with(renderer, &picture, None);
    });

    // Each frame brings an icon of a new size, after which unused ones are let go.
    let over = Point::new(320.0, 40.0);
    for frame in 0..400 {
        let caret = (frame == 399).then_some(over);
        let apart = differs(
            &mut kept,
            &mut whole,
            &viewport(1.0),
            Color::WHITE,
            |renderer| {
                page_with(renderer, &picture, caret);
                icon(
                    renderer,
                    Point::new(20.0, 180.0),
                    10.0 + (frame % 97) as f32,
                );
            },
        );
        assert_eq!(apart, None, "frame {frame}");
        assert!(partial(&kept.drawn_region), "frame {frame}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_picture_that_changes_or_moves_leaves_nothing_behind() {
    let (mut kept, mut whole) = (renderer(), renderer());
    let picture = picture();
    let draw = |renderer: &mut Renderer, x: f32, opacity: f32| {
        page(renderer, 0);
        let bounds = Rectangle::new([x, 20.0].into(), Size::new(64.0, 64.0));
        let mut picture = picture.clone();
        picture.opacity = opacity;
        renderer.draw_image(picture, bounds, bounds);
        icon(renderer, Point::new(x, 120.0), 24.0);
    };
    land(&mut kept, &mut whole, |renderer| draw(renderer, 300.0, 1.0));
    for (x, opacity) in [(301.0, 1.0), (301.0, 0.5), (280.5, 0.5), (300.0, 1.0)] {
        let apart = differs(
            &mut kept,
            &mut whole,
            &viewport(1.0),
            Color::WHITE,
            |renderer| draw(renderer, x, opacity),
        );
        assert_eq!(apart, None, "{x} {opacity}");
        assert!(partial(&kept.drawn_region), "{x} {opacity}");
    }
}

/// What an app animates with pictures: a turning icon, one that is recolored or fades, and a
/// film, whose every frame is a picture of its own. None of them stands still.
#[test]
#[ignore = "needs a GPU adapter"]
fn pictures_that_animate_go_on() {
    let film: Vec<_> = (0..8u8)
        .map(|frame| Handle::from_rgba(32, 32, [frame * 30, 80, 200, 255].repeat(32 * 32)))
        .collect();
    let draw = |renderer: &mut Renderer, step: usize| {
        page(renderer, 0);
        let at = |x: f32| Rectangle::new([x, 180.0].into(), Size::new(24.0, 24.0));
        let svg = || Svg::new(svg::Handle::from_memory(SPINNER));
        let part = step as f32 / 8.0;
        renderer.draw_svg(svg().rotation(part * 6.0), at(20.0), screen());
        let color = Color::from_rgb(part, 0.2, 1.0 - part);
        renderer.draw_svg(svg().color(color), at(60.0), screen());
        renderer.draw_svg(svg().opacity(part), at(100.0), screen());
        renderer.draw_image(Image::new(film[step].clone()), at(140.0), screen());
    };

    let (mut kept, mut whole) = (renderer(), renderer());
    let mut last = Vec::new();
    for step in 0..8 {
        // A film's frame lands after it is first drawn.
        land(&mut kept, &mut whole, |renderer| draw(renderer, step));
        let now = kept.screenshot_kept(&viewport(1.0), Color::WHITE);
        for x in [20, 60, 100, 140] {
            let block = |pixels: &[u8]| -> Vec<u8> {
                (180..204u32)
                    .flat_map(|y| {
                        let start = ((y * WIDTH + x) * 4) as usize;
                        pixels[start..start + 24 * 4].to_vec()
                    })
                    .collect()
            };
            assert!(
                last.is_empty() || block(&now) != block(&last),
                "the picture at {x} stands still at step {step}"
            );
        }
        last = now;
    }
}

const SPINNER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2a10 10 0 0 1 10 10h-4a6 6 0 0 0-6-6z" fill="black"/></svg>"#;
