//! What the renderers draw, and the same thing as HTML.
use iced_graphics::core::alignment;
use iced_graphics::core::border::{self, Border};
use iced_graphics::core::image;
use iced_graphics::core::renderer::{Group, Quad, Renderer};
use iced_graphics::core::text::{self, LineHeight, Text};
use iced_graphics::core::{
    Background, Color, Degrees, Font, Gradient, Matrix, Point, Radians, Rectangle, Size, gradient,
};

pub const FONT: &[u8] = include_bytes!("../../../graphics/fonts/FiraSans-Regular.ttf");

pub struct Scene {
    pub name: &'static str,
    pub html: &'static str,
    /// The share of pixels the renderers may draw differently.
    pub tolerance: f32,
}

/// What a scene can draw with.
pub trait Target:
    Renderer + text::Renderer<Font = Font> + image::Renderer<Handle = image::Handle>
{
}

impl<T> Target for T where
    T: Renderer + text::Renderer<Font = Font> + image::Renderer<Handle = image::Handle>
{
}

pub const HEAD: &str = "<!DOCTYPE html><meta charset=utf-8><style>
@font-face { font-family: F; src: url(FiraSans-Regular.ttf) }
html { zoom: 2 }
* { margin: 0; box-sizing: border-box }
body { background: white; width: 320px; height: 200px; position: relative; overflow: hidden }
div { position: absolute }
.card { width: 80px; height: 60px; border-radius: 10px;
  background: linear-gradient(90deg, #3478f6, #af52de); border: 2px solid #1c1c1e }
.text { font: 16px/20px F; color: white; left: 10px; top: 16px }
.dot { width: 12px; height: 12px; border-radius: 6px; background: #ffcc00; left: 60px; top: 40px }
</style>";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "transforms",
        html: "<style>.card { margin: 0 }</style>
<div class=card style='left:15px;top:20px;transform:rotate(30deg)'><div class=text>Turn</div><div class=dot></div></div>
<div class=card style='left:120px;top:20px;transform:skew(20deg,-10deg)'><div class=text>Skew</div><div class=dot></div></div>
<div class=card style='left:225px;top:20px;transform:scale(1.2,.7)'><div class=text>Scale</div><div class=dot></div></div>
<div class=card style='left:15px;top:120px;transform:scaleX(-1)'><div class=text>Mirror</div><div class=dot></div></div>
<div class=card style='left:120px;top:120px;opacity:.5'><div class=text>Fade</div><div class=dot></div></div>
<div class=card style='left:225px;top:120px;transform:rotate(-15deg) scale(.6);opacity:.7'><div class=text>Both</div><div class=dot></div></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "nested",
        html: "<div style='left:40px;top:30px;width:120px;height:120px;background:#eee;overflow:hidden;border-radius:30px'>
<div class=card style='left:60px;top:50px;transform:rotate(45deg);overflow:hidden'>
<div style='left:28px;top:8px;width:60px;height:40px;background:#34c759;transform:rotate(-20deg)'></div></div></div>
<div style='left:190px;top:40px;width:110px;height:110px;background:#e8eefc;transform:rotate(10deg)'>
<div class=card style='left:-10px;top:25px;transform:rotate(-10deg)'><div class=text>Level</div></div></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "perspective",
        html: "<div class=card style='left:20px;top:50px;width:110px;height:90px;transform:perspective(200px) rotateY(50deg)'><div class=text>Door</div><div class=dot></div></div>
<div class=card style='left:180px;top:50px;width:110px;height:90px;transform:perspective(200px) rotateX(55deg) rotateZ(20deg)'><div class=text>Floor</div><div class=dot></div></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "pictures",
        html: "<img style='position:absolute;left:30px;top:50px;width:100px;height:80px;transform:rotate(20deg)' src=picture.png>
<img style='position:absolute;left:180px;top:50px;width:100px;height:80px;border-radius:20px;transform:skewX(-20deg) scale(1.2,.9);opacity:.8' src=picture.png>",
        tolerance: 0.01,
    },
];

pub fn draw<R: Target>(name: &str, renderer: &mut R) {
    match name {
        "transforms" => transforms(renderer),
        "nested" => nested(renderer),
        "perspective" => perspective(renderer),
        "pictures" => pictures(renderer),
        _ => unreachable!("{name} is not drawn"),
    }
}

pub fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

pub fn fill(renderer: &mut impl Renderer, bounds: Rectangle, background: impl Into<Background>) {
    renderer.fill_quad(
        Quad {
            bounds,
            ..Quad::default()
        },
        background,
    );
}

pub fn hex(color: u32) -> Color {
    let [_, r, g, b] = color.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

pub fn label(renderer: &mut impl Target, content: &str, at: Point, size: f32, color: Color) {
    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(400.0, 100.0),
            size: size.into(),
            line_height: LineHeight::Relative(1.25),
            font: Font::with_name("Fira Sans"),
            align_x: text::Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Basic,
            wrapping: text::Wrapping::None,
            ellipsis: text::Ellipsis::None,
            hint_factor: None,
            letter_spacing: None,
        },
        at,
        color,
        rect(-1000.0, -1000.0, 3000.0, 3000.0),
    );
}

pub fn card(renderer: &mut impl Target, bounds: Rectangle, content: &str) {
    let blue = hex(0x3478f6);
    let purple = hex(0xaf52de);
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                color: hex(0x1c1c1e),
                width: 2.0,
                radius: 10.0.into(),
                ..Border::default()
            },
            ..Quad::default()
        },
        Background::Gradient(Gradient::Linear(
            gradient::Linear::new(Radians::from(Degrees(90.0)))
                .add_stop(0.0, blue)
                .add_stop(1.0, purple),
        )),
    );
    let at = bounds.position();
    label(
        renderer,
        content,
        Point::new(at.x + 12.0, at.y + 18.0),
        16.0,
        Color::WHITE,
    );
}

pub fn dot(renderer: &mut impl Renderer, card: Rectangle) {
    renderer.fill_quad(
        Quad {
            bounds: rect(card.x + 62.0, card.y + 42.0, 12.0, 12.0),
            border: border::rounded(6.0),
            ..Quad::default()
        },
        hex(0xffcc00),
    );
}

fn transforms(renderer: &mut impl Target) {
    let turn = |degrees| Matrix::rotate(Degrees(degrees));
    for (x, y, content, transform, opacity) in [
        (15.0, 20.0, "Turn", turn(30.0), 1.0),
        (
            120.0,
            20.0,
            "Skew",
            Matrix::skew(Degrees(20.0), Degrees(-10.0)),
            1.0,
        ),
        (225.0, 20.0, "Scale", Matrix::scale(1.2, 0.7), 1.0),
        (15.0, 120.0, "Mirror", Matrix::scale(-1.0, 1.0), 1.0),
        (120.0, 120.0, "Fade", Matrix::IDENTITY, 0.5),
        (
            225.0,
            120.0,
            "Both",
            turn(-15.0) * Matrix::scale(0.6, 0.6),
            0.7,
        ),
    ] {
        let bounds = rect(x, y, 80.0, 60.0);
        renderer.with_group(
            bounds,
            &Group {
                transform: transform.around(bounds.center()),
                opacity,
            },
            |renderer| {
                card(renderer, bounds, content);
                dot(renderer, bounds);
            },
        );
    }
}

fn nested(renderer: &mut impl Target) {
    let round = rect(40.0, 30.0, 120.0, 120.0);
    renderer.with_layer_rounded(round, 30.0.into(), |renderer| {
        fill(renderer, round, hex(0xeeeeee));
        let bounds = rect(100.0, 80.0, 80.0, 60.0);
        let turned = Matrix::rotate(Degrees(45.0)).around(bounds.center());
        renderer.with_group(bounds, &turned.into(), |renderer| {
            card(renderer, bounds, "");
            let inside = rect(102.0, 82.0, 76.0, 56.0);
            renderer.with_layer_rounded(inside, 8.0.into(), |renderer| {
                let bounds = rect(130.0, 90.0, 60.0, 40.0);
                let back = Matrix::rotate(Degrees(-20.0)).around(bounds.center());
                renderer.with_group(bounds, &back.into(), |renderer| {
                    fill(renderer, bounds, hex(0x34c759));
                });
            });
        });
    });

    let outer = rect(190.0, 40.0, 110.0, 110.0);
    let turned = Matrix::rotate(Degrees(10.0)).around(outer.center());
    renderer.with_group(outer.expand(20.0), &turned.into(), |renderer| {
        fill(renderer, outer, hex(0xe8eefc));
        let bounds = rect(180.0, 65.0, 80.0, 60.0);
        let back = Matrix::rotate(Degrees(-10.0)).around(bounds.center());
        renderer.with_group(bounds, &back.into(), |renderer| {
            card(renderer, bounds, "Level");
        });
    });
}

fn perspective(renderer: &mut impl Target) {
    let eye = Matrix::perspective(200.0);
    for (x, content, transform) in [
        (
            20.0,
            "Door",
            eye * Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(50.0)),
        ),
        (
            180.0,
            "Floor",
            eye * Matrix::rotate_3d(1.0, 0.0, 0.0, Degrees(55.0)) * Matrix::rotate(Degrees(20.0)),
        ),
    ] {
        let bounds = rect(x, 50.0, 110.0, 90.0);
        let group = transform.around(bounds.center()).into();
        renderer.with_group(bounds, &group, |renderer| {
            card(renderer, bounds, content);
            dot(renderer, bounds);
        });
    }
}

/// A 10x8 picture as RGBA, with every pixel its own color.
pub fn picture() -> (Vec<u8>, u32, u32) {
    let pixels = (0..80_u8)
        .flat_map(|i| [(i % 10) * 28, (i / 10) * 36, 255 - (i % 10) * 20, 255])
        .collect();
    (pixels, 10, 8)
}

fn pictures(renderer: &mut impl Target) {
    let (pixels, width, height) = picture();
    let handle = image::Handle::from_rgba(width, height, pixels);

    for (x, transform, opacity, radius) in [
        (30.0, Matrix::rotate(Degrees(20.0)), 1.0, 0.0),
        (
            180.0,
            Matrix::skew(Degrees(-20.0), Degrees(0.0)) * Matrix::scale(1.2, 0.9),
            0.8,
            20.0,
        ),
    ] {
        let bounds = rect(x, 50.0, 100.0, 80.0);
        let group = Group {
            transform: transform.around(bounds.center()),
            opacity,
        };
        renderer.with_group(bounds, &group, |renderer| {
            renderer.draw_image(
                image::Image {
                    border_radius: radius.into(),
                    ..image::Image::new(handle.clone())
                },
                bounds,
                bounds,
            );
        });
    }
}
