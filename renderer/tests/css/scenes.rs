//! What the renderers draw, and the same thing as HTML.
use iced_graphics::core::alignment;
use iced_graphics::core::border::{self, Border};
use iced_graphics::core::image;
use iced_graphics::core::renderer::{
    BackdropFilter, Blend, Filter, Group, Line, LineStyle, Panel, Quad, Renderer, Side, SideStyle,
    Tile,
};
use iced_graphics::core::text::{self, LineHeight, Text};
use iced_graphics::core::{
    Background, Color, Degrees, Font, Gradient, Matrix, Point, Radians, Rectangle, Size, Vector,
    gradient, svg,
};

pub const FONT: &[u8] = include_bytes!("../../../graphics/fonts/FiraSans-Regular.ttf");

#[derive(Clone)]
pub struct Scene {
    pub name: &'static str,
    pub html: &'static str,
    /// The share of pixels the renderers may draw differently.
    pub tolerance: f32,
}

/// What a scene can draw with.
pub trait Target:
    Renderer + text::Renderer<Font = Font> + image::Renderer<Handle = image::Handle> + svg::Renderer
{
}

impl<T> Target for T where
    T: Renderer
        + text::Renderer<Font = Font>
        + image::Renderer<Handle = image::Handle>
        + svg::Renderer
{
}

pub const HEAD: &str = "<!DOCTYPE html><meta charset=utf-8><style>
@font-face { font-family: F; src: url(FiraSans-Regular.ttf) }
* { margin: 0; box-sizing: border-box }
body { background: white; width: 320px; height: 200px; position: relative; overflow: hidden }
div { position: absolute }
.card { width: 80px; height: 60px; border-radius: 10px;
  background: linear-gradient(90deg, #3478f6, #af52de); background-origin: border-box; border: 2px solid #1c1c1e }
.text { font: 16px/20px F; color: white; left: 10px; top: 16px }
.dot { width: 12px; height: 12px; border-radius: 6px; background: #ffcc00; left: 60px; top: 40px }
</style>";

/// Every scene.
pub fn all() -> Vec<Scene> {
    let mut all = SCENES.to_vec();
    all.extend(crate::grids::scenes());
    all
}

const SCENES: &[Scene] = &[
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
    Scene {
        name: "filters",
        html: "<div style='left:10px;top:15px' class=card><div class=text>None</div><div class=dot></div></div>
<style>.f{top:15px;filter:var(--f)}</style>
<div style='left:120px;--f:blur(3px)' class='card f'><div class=text>Blur</div><div class=dot></div></div>
<div style='left:230px;--f:drop-shadow(6px 8px 5px rgba(0,0,0,.5))' class='card f'><div class=text>Cast</div><div class=dot></div></div>
<div style='left:10px;top:120px;transform:rotate(10deg);filter:blur(2px) drop-shadow(0 0 4px red)' class=card><div class=text>Two</div></div>
<div style='left:170px;top:110px;font:40px/50px F;color:#1c1c1e;text-shadow:3px 4px 4px #3478f6'>Shade</div>",
        tolerance: 0.01,
    },
    Scene {
        name: "colors",
        html: "<style>.card{transform:none}</style>
<div style='left:5px;top:5px;filter:grayscale(1)' class=card><div class=text>Gray</div><div class=dot></div></div>
<div style='left:110px;top:5px;filter:sepia(.8)' class=card><div class=text>Sepia</div><div class=dot></div></div>
<div style='left:215px;top:5px;filter:hue-rotate(90deg)' class=card><div class=text>Hue</div><div class=dot></div></div>
<div style='left:5px;top:70px;filter:invert(1)' class=card><div class=text>Invert</div><div class=dot></div></div>
<div style='left:110px;top:70px;filter:brightness(1.5)' class=card><div class=text>Bright</div><div class=dot></div></div>
<div style='left:215px;top:70px;filter:contrast(.5)' class=card><div class=text>Flat</div><div class=dot></div></div>
<div style='left:5px;top:135px;filter:saturate(3)' class=card><div class=text>Vivid</div><div class=dot></div></div>
<div style='left:110px;top:135px;filter:opacity(.4) contrast(2)' class=card><div class=text>Fade</div><div class=dot></div></div>
<div style='left:215px;top:135px;filter:brightness(3) saturate(.3) invert(.8)' class=card><div class=text>Many</div><div class=dot></div></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "large-blur",
        html: "<div style='left:60px;top:50px;width:200px;height:100px;background:#af52de;border-radius:20px;filter:blur(25px)'></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "blends",
        html: "<style>.s{width:46px;height:54px;background:linear-gradient(90deg,#3478f6,#ffcc00)}.m{left:4px;top:12px;width:38px;height:30px;background:linear-gradient(180deg,#34c759,rgba(255,45,85,.6))}</style>
<div style='left:0;top:0;width:320px;height:200px;isolation:isolate'><div class=s style='left:10px;top:10px'><div class=m style='mix-blend-mode:normal'></div></div><div class=s style='left:62px;top:10px'><div class=m style='mix-blend-mode:multiply'></div></div><div class=s style='left:114px;top:10px'><div class=m style='mix-blend-mode:screen'></div></div><div class=s style='left:166px;top:10px'><div class=m style='mix-blend-mode:overlay'></div></div><div class=s style='left:218px;top:10px'><div class=m style='mix-blend-mode:darken'></div></div><div class=s style='left:270px;top:10px'><div class=m style='mix-blend-mode:lighten'></div></div><div class=s style='left:10px;top:72px'><div class=m style='mix-blend-mode:color-dodge'></div></div><div class=s style='left:62px;top:72px'><div class=m style='mix-blend-mode:color-burn'></div></div><div class=s style='left:114px;top:72px'><div class=m style='mix-blend-mode:hard-light'></div></div><div class=s style='left:166px;top:72px'><div class=m style='mix-blend-mode:soft-light'></div></div><div class=s style='left:218px;top:72px'><div class=m style='mix-blend-mode:difference'></div></div><div class=s style='left:270px;top:72px'><div class=m style='mix-blend-mode:exclusion'></div></div><div class=s style='left:10px;top:134px'><div class=m style='mix-blend-mode:hue'></div></div><div class=s style='left:62px;top:134px'><div class=m style='mix-blend-mode:saturation'></div></div><div class=s style='left:114px;top:134px'><div class=m style='mix-blend-mode:color'></div></div><div class=s style='left:166px;top:134px'><div class=m style='mix-blend-mode:luminosity'></div></div></div>",
        // Their gradients step apart, and some modes make more of it.
        tolerance: 0.02,
    },
    Scene {
        name: "masks",
        html: "<div class=card style='left:15px;top:20px;width:90px;height:70px;clip-path:circle(30px)'><div class=text>Circle</div></div>
<div class=card style='left:120px;top:20px;width:90px;height:70px;mask:linear-gradient(90deg,black,transparent)'><div class=text>Fade out</div></div>
<div class=card style='left:225px;top:20px;width:80px;height:60px;transform:rotate(20deg);clip-path:inset(10px round 15px)'><div class=text>Turned</div></div>
<div class=t style='left:20px;top:110px;font:60px/75px F;background:linear-gradient(90deg,#ff2d55,#3478f6);background-clip:text;color:transparent;width:280px;height:75px'>Clip text</div>",
        tolerance: 0.01,
    },
    Scene {
        name: "tiles",
        html: "<div style='left:10px;top:10px;width:90px;height:80px;background:radial-gradient(circle closest-side,#8e8e93 0 40%,transparent 50%) 0 0 / 10px 10px'></div>
<div style='left:110px;top:10px;width:90px;height:80px;background:url(picture.png) 5px 5px / 30px 24px'></div>
<div style='left:210px;top:10px;width:100px;height:80px;background:url(picture.png) 0 0 / 25px 20px space;'></div>
<div style='left:10px;top:110px;width:90px;height:80px;background:linear-gradient(90deg,#3478f6,#af52de) 0 0 / 30px 20px repeat-x;'></div>
<div style='left:125px;top:110px;width:80px;height:70px;border-radius:20px;background:linear-gradient(180deg,#ffcc00,#ff2d55) 0 0 / 20px 14px;transform:rotate(15deg)'></div>
<div style='left:220px;top:110px;width:90px;height:80px;background:linear-gradient(90deg,#34c75980 50%,transparent 50%) 0 0 / 16px 16px,linear-gradient(180deg,#3478f680 50%,transparent 50%) 0 0 / 16px 16px'></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "gradients",
        html: "<style>.g{width:90px;height:80px;border-radius:12px}</style>
<div class=g style='left:10px;top:10px;background:conic-gradient(from 30deg,#ff2d55,#ffcc00 30%,#34c759 60%,#3478f6)'></div>
<div class=g style='left:115px;top:10px;background:repeating-linear-gradient(45deg,#1c1c1e 0 5%,#ffcc00 5% 10%)'></div>
<div class=g style='left:220px;top:10px;background:repeating-radial-gradient(45px 40px,#3478f6 10%,white 30%)'></div>
<div class=g style='left:10px;top:110px;background:linear-gradient(90deg in oklch,#ff2d55,#3478f6)'></div>
<div class=g style='left:115px;top:110px;background:linear-gradient(90deg in oklab,#ffcc00,#3478f6 70%,transparent)'></div>
<div class=g style='left:220px;top:110px;background:repeating-conic-gradient(#8e8e93 0 12.5%,#e5e5ea 12.5% 25%)'></div>",
        // A pixel on a sharp edge may fall on either side.
        tolerance: 0.02,
    },
    Scene {
        name: "borders",
        html: "<style>.b{box-sizing:border-box;width:90px;height:50px}</style>
<div class=b style='left:10px;top:10px;border-radius:45px 20px / 25px 40px;background:#e5e5ea;border:4px solid #3478f6'></div>
<div class=b style='left:115px;top:10px;border-radius:16px;border:solid;border-width:3px 8px 6px 12px;border-color:#ff2d55 #34c759 #3478f6 #ffcc00'></div>
<div class=b style='left:220px;top:10px;border-radius:16px;border:9px double #af52de'></div>
<div class=b style='left:10px;top:75px;border:8px groove #8e8e93'></div>
<div class=b style='left:115px;top:75px;border-radius:14px;border:8px ridge #ffcc00'></div>
<div class=b style='left:220px;top:75px;border:6px inset #3478f6;border-style:outset outset inset inset'></div>
<div class=b style='left:10px;top:140px;border-radius:16px;border:4px dotted #ff2d55'></div>
<div class=b style='left:115px;top:140px;border-radius:16px;border:4px dashed #34c759'></div>
<div class=b style='left:220px;top:140px;border:4px dotted #3478f6;border-style:dotted dashed double solid;background:#e5e5ea'></div>",
        tolerance: 0.01,
    },
    Scene {
        name: "lines",
        html: "<style>p{position:absolute;font-family:F;margin:0;font-size:24px;line-height:40px;left:20px;text-decoration:underline 3px #ff2d55;text-underline-offset:4px;white-space:pre}</style>
<p style='top:10px;text-decoration-style:dotted'>Dotted line</p>
<p style='top:60px;text-decoration-style:dashed'>Dashed line</p>
<p style='top:110px;text-decoration-style:double'>Double line</p>
<p style='top:150px;text-decoration-style:wavy'>Waves</p>",
        tolerance: 0.01,
    },
    Scene {
        name: "backdrop",
        html: "<div style='left:20px;top:20px;width:280px;height:160px;background:conic-gradient(from 90deg,#ff2d55 0 25%,#ffcc00 25% 50%,#34c759 50% 75%,#3478f6 75%)'></div>
<div style='left:60px;top:50px;width:200px;height:100px;border-radius:20px;background:#ffffff40;backdrop-filter:blur(8px) saturate(1.5)'></div>",
        tolerance: 0.01,
    },
];

pub fn draw<R: Target>(name: &str, renderer: &mut R) {
    match name {
        "transforms" => transforms(renderer),
        "nested" => nested(renderer),
        "perspective" => perspective(renderer),
        "pictures" => pictures(renderer),
        "filters" => filters(renderer),
        "colors" => colors(renderer),
        "large-blur" => large_blur(renderer),
        "blends" => blends(renderer),
        "masks" => masks(renderer),
        "tiles" => tiles(renderer),
        "gradients" => gradients(renderer),
        "borders" => borders(renderer),
        "lines" => lines(renderer),
        "backdrop" => backdrop(renderer),
        _ => crate::grids::draw(name, renderer),
    }
}

pub fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

pub fn fill(renderer: &mut impl Renderer, bounds: Rectangle, background: impl Into<Background>) {
    let background = match background.into() {
        Background::Gradient(gradient) => Background::Gradient(gradient.premultiplied().rounded()),
        color @ Background::Color(_) => color,
    };
    renderer.fill_quad(
        Quad {
            bounds,
            snap: true,
            ..Quad::default()
        },
        background,
    );
}

pub fn hex(color: u32) -> Color {
    let [_, r, g, b] = color.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

thread_local! {
    /// Whether to leave letters out, whose edges no two renderers draw alike.
    pub static NO_TEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn text(content: &str, size: f32) -> Text<&str> {
    Text {
        content,
        bounds: Size::new(400.0, 100.0),
        size: size.into(),
        line_height: LineHeight::Relative(1.25),
        font: Font::with_name("Fira Sans"),
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
        ellipsis: text::Ellipsis::None,
        hint_factor: None,
        letter_spacing: None,
    }
}

/// How wide some text is, in whole sixtieths of a pixel as Firefox measures it.
fn width(content: &str, size: f32) -> f32 {
    use iced_graphics::core::text::Paragraph as _;
    let text = iced_graphics::text::Paragraph::with_text(text(content, size));
    (text.min_bounds().width * 60.0).ceil() / 60.0
}

pub fn label(renderer: &mut impl Target, content: &str, at: Point, size: f32, color: Color) {
    if NO_TEXT.get() {
        return;
    }
    renderer.fill_text(
        text(content, size).with_content(content.to_owned()),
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
            snap: true,
            ..Quad::default()
        },
        Background::Gradient(Gradient::Linear(
            gradient::Linear::new(Radians::from(Degrees(90.0)))
                .add_stop(0.0, blue)
                .add_stop(1.0, purple),
        )),
    );
    let at = inside(bounds);
    label(
        renderer,
        content,
        Point::new(at.x + 10.0, at.y + 16.0),
        16.0,
        Color::WHITE,
    );
}

/// The corner of a card's padding box. A browser lays a border out as wide
/// as it is drawn: whole device pixels, at least one.
fn inside(card: Rectangle) -> Point {
    let scale = SCALE.get();
    let border = (2.0 * scale).floor().max(1.0) / scale;
    Point::new(card.x + border, card.y + border)
}

pub fn dot(renderer: &mut impl Renderer, card: Rectangle) {
    renderer.fill_quad(
        Quad {
            bounds: rect(inside(card).x + 60.0, inside(card).y + 40.0, 12.0, 12.0),
            border: border::rounded(6.0),
            snap: true,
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
                ..Group::default()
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
            // The card clips to its padding box, inside its whole-pixel border.
            let at = inside(bounds);
            let border = at.x - bounds.x;
            let size = Size::new(bounds.width - 2.0 * border, bounds.height - 2.0 * border);
            let padding = Rectangle::new(at, size);
            renderer.with_layer_rounded(padding, (10.0 - border).into(), |renderer| {
                let bounds = rect(at.x + 28.0, at.y + 8.0, 60.0, 40.0);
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
            ..Group::default()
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

fn filters(renderer: &mut impl Target) {
    let shadow = |color: Color, x, y, blur| Filter::DropShadow {
        color,
        offset: Vector::new(x, y),
        blur,
    };
    let half_black = Color::from_rgba(0.0, 0.0, 0.0, 0.5);

    for (x, content, filters) in [
        (10.0, "None", vec![]),
        (120.0, "Blur", vec![Filter::Blur(3.0)]),
        (230.0, "Cast", vec![shadow(half_black, 6.0, 8.0, 5.0)]),
    ] {
        let bounds = rect(x, 15.0, 80.0, 60.0);
        let group = Group {
            filters,
            ..Group::default()
        };
        renderer.with_group(bounds, &group, |renderer| {
            card(renderer, bounds, content);
            dot(renderer, bounds);
        });
    }

    let bounds = rect(10.0, 120.0, 80.0, 60.0);
    let group = Group {
        transform: Matrix::rotate(Degrees(10.0)).around(bounds.center()),
        filters: vec![Filter::Blur(2.0), shadow(hex(0xff0000), 0.0, 0.0, 4.0)],
        ..Group::default()
    };
    renderer.with_group(bounds, &group, |renderer| card(renderer, bounds, "Two"));

    // A text shadow is the text itself, blurred, under the text.
    let at = Point::new(170.0, 110.0);
    let blurred = Group::from(Filter::Blur(2.0));
    renderer.with_group(rect(173.0, 114.0, 140.0, 50.0), &blurred, |renderer| {
        label(
            renderer,
            "Shade",
            at + Vector::new(3.0, 4.0),
            40.0,
            hex(0x3478f6),
        );
    });
    label(renderer, "Shade", at, 40.0, hex(0x1c1c1e));
}

fn colors(renderer: &mut impl Target) {
    for (index, (content, filters)) in [
        ("Gray", vec![Filter::Grayscale(1.0)]),
        ("Sepia", vec![Filter::Sepia(0.8)]),
        ("Hue", vec![Filter::HueRotate(Degrees(90.0).into())]),
        ("Invert", vec![Filter::Invert(1.0)]),
        ("Bright", vec![Filter::Brightness(1.5)]),
        ("Flat", vec![Filter::Contrast(0.5)]),
        ("Vivid", vec![Filter::Saturate(3.0)]),
        ("Fade", vec![Filter::Opacity(0.4), Filter::Contrast(2.0)]),
        (
            "Many",
            vec![
                Filter::Brightness(3.0),
                Filter::Saturate(0.3),
                Filter::Invert(0.8),
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let (column, row) = ((index % 3) as f32, (index / 3) as f32);
        let bounds = rect(5.0 + column * 105.0, 5.0 + row * 65.0, 80.0, 60.0);
        let group = Group {
            filters,
            ..Group::default()
        };
        renderer.with_group(bounds, &group, |renderer| {
            card(renderer, bounds, content);
            dot(renderer, bounds);
        });
    }
}

fn large_blur(renderer: &mut impl Target) {
    let bounds = rect(60.0, 50.0, 200.0, 100.0);
    renderer.with_group(bounds, &Filter::Blur(25.0).into(), |renderer| {
        renderer.fill_quad(
            Quad {
                bounds,
                border: border::rounded(20.0),
                snap: true,
                ..Quad::default()
            },
            hex(0xaf52de),
        );
    });
}

pub fn between(degrees: f32, from: Color, to: Color) -> Gradient {
    gradient::Linear::new(Degrees(degrees))
        .add_stop(0.0, from)
        .add_stop(1.0, to)
        .into()
}

pub fn across(degrees: f32, from: Color, to: Color) -> Background {
    between(degrees, from, to).into()
}

fn blends(renderer: &mut impl Target) {
    for (index, blend) in [
        Blend::Normal,
        Blend::Multiply,
        Blend::Screen,
        Blend::Overlay,
        Blend::Darken,
        Blend::Lighten,
        Blend::ColorDodge,
        Blend::ColorBurn,
        Blend::HardLight,
        Blend::SoftLight,
        Blend::Difference,
        Blend::Exclusion,
        Blend::Hue,
        Blend::Saturation,
        Blend::Color,
        Blend::Luminosity,
    ]
    .into_iter()
    .enumerate()
    {
        let x = 10.0 + (index % 6) as f32 * 52.0;
        let y = 10.0 + (index / 6) as f32 * 62.0;
        fill(
            renderer,
            rect(x, y, 46.0, 54.0),
            across(90.0, hex(0x3478f6), hex(0xffcc00)),
        );
        // Every other one with the window itself.
        let around = rect(x, y, 46.0, 54.0);
        let group = Group {
            isolated: index % 2 == 1,
            ..Group::default()
        };
        renderer.with_group(around, &group, |renderer| {
            if index % 2 == 1 {
                fill(renderer, around, across(90.0, hex(0x3478f6), hex(0xffcc00)));
            }
            let bounds = rect(x + 4.0, y + 12.0, 38.0, 30.0);
            renderer.with_group(bounds, &blend.into(), |renderer| {
                let faded = Color {
                    a: 0.6,
                    ..hex(0xff2d55)
                };
                fill(renderer, bounds, across(180.0, hex(0x34c759), faded));
            });
        });
    }
}

fn masks(renderer: &mut impl Target) {
    let bounds = rect(15.0, 20.0, 90.0, 70.0);
    renderer.with_mask(
        bounds,
        |renderer| card(renderer, bounds, "Circle"),
        |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds: rect(30.0, 25.0, 60.0, 60.0),
                    border: border::rounded(30.0),
                    snap: true,
                    ..Quad::default()
                },
                Color::BLACK,
            );
        },
    );

    let bounds = rect(120.0, 20.0, 90.0, 70.0);
    renderer.with_mask(
        bounds,
        |renderer| card(renderer, bounds, "Fade out"),
        |renderer| {
            // A mask is painted like a background: inside the rounded border box.
            let Background::Gradient(fade) = across(90.0, Color::BLACK, Color::TRANSPARENT) else {
                unreachable!()
            };
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: border::rounded(10.0),
                    snap: true,
                    ..Quad::default()
                },
                Background::Gradient(fade.premultiplied().rounded()),
            );
        },
    );

    let bounds = rect(225.0, 20.0, 80.0, 60.0);
    let turned = Matrix::rotate(Degrees(20.0)).around(bounds.center());
    renderer.with_group(bounds, &turned.into(), |renderer| {
        renderer.with_mask(
            bounds,
            |renderer| card(renderer, bounds, "Turned"),
            |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: bounds.shrink(10.0),
                        border: border::rounded(15.0),
                        snap: true,
                        ..Quad::default()
                    },
                    Color::BLACK,
                );
            },
        );
    });

    let bounds = rect(20.0, 110.0, 280.0, 75.0);
    if NO_TEXT.get() {
        return;
    }
    renderer.with_mask(
        bounds,
        |renderer| {
            fill(renderer, bounds, across(90.0, hex(0xff2d55), hex(0x3478f6)));
        },
        |renderer| label(renderer, "Clip text", bounds.position(), 60.0, Color::BLACK),
    );
}

fn tiled<R: Renderer>(
    renderer: &mut R,
    tile: Rectangle,
    area: Rectangle,
    step: Size,
    draw: impl FnOnce(&mut R),
) {
    let group = Group {
        tile: Some(Tile { area, step }),
        ..Group::default()
    };
    renderer.with_group(tile, &group, draw);
}

/// Fills `area` with a gradient that repeats.
pub fn fill_tiled(
    renderer: &mut impl Renderer,
    tile: Rectangle,
    area: Rectangle,
    picture: impl Into<Gradient>,
) {
    let tile = gradient::Tile {
        bounds: tile,
        step: tile.size(),
    };
    fill(renderer, area, picture.into().tiled(tile));
}

fn tiles(renderer: &mut impl Target) {
    let gray = hex(0x8e8e93);
    let tile = rect(10.0, 10.0, 10.0, 10.0);
    fill_tiled(
        renderer,
        tile,
        rect(10.0, 10.0, 90.0, 80.0),
        gradient::Radial::new(Point::new(0.5, 0.5), 0.5)
            .add_stop(0.0, gray)
            .add_stop(0.4, gray)
            .add_stop(0.5, Color { a: 0.0, ..gray }),
    );

    let (pixels, width, height) = picture();
    let handle = image::Handle::from_rgba(width, height, pixels);
    for (tile, area, step) in [
        (
            rect(115.0, 15.0, 30.0, 24.0),
            rect(110.0, 10.0, 90.0, 80.0),
            Size::new(30.0, 24.0),
        ),
        (
            rect(210.0, 10.0, 25.0, 20.0),
            rect(210.0, 10.0, 100.0, 80.0),
            Size::new(25.0, 20.0),
        ),
    ] {
        tiled(renderer, tile, area, step, |renderer| {
            renderer.draw_image(image::Image::new(handle.clone()), tile, tile);
        });
    }

    let tile = rect(10.0, 110.0, 30.0, 20.0);
    let row = rect(10.0, 110.0, 90.0, 20.0);
    let picture = between(90.0, hex(0x3478f6), hex(0xaf52de));
    fill_tiled(renderer, tile, row, picture);

    let bounds = rect(125.0, 110.0, 80.0, 70.0);
    let turned = Matrix::rotate(Degrees(15.0)).around(bounds.center());
    renderer.with_group(bounds, &turned.into(), |renderer| {
        renderer.with_layer_rounded(bounds, 20.0.into(), |renderer| {
            let tile = rect(125.0, 110.0, 20.0, 14.0);
            let picture = between(180.0, hex(0xffcc00), hex(0xff2d55));
            fill_tiled(renderer, tile, bounds, picture);
        });
    });

    let area = rect(220.0, 110.0, 90.0, 80.0);
    let tile = rect(220.0, 110.0, 16.0, 16.0);
    for (degrees, color) in [(180.0, hex(0x3478f6)), (90.0, hex(0x34c759))] {
        let color = Color {
            a: f32::from(0x80_u8) / 255.0,
            ..color
        };
        let mut linear = gradient::Linear::new(Degrees(degrees));
        linear.stops = stops([
            (0.0, color),
            (0.5, color),
            (0.5, Color::TRANSPARENT),
            (1.0, Color::TRANSPARENT),
        ]);
        fill_tiled(renderer, tile, area, linear);
    }
}

/// Stops that may share an offset, for a sharp edge.
pub fn stops<const N: usize>(stops: [(f32, Color); N]) -> [Option<gradient::ColorStop>; 8] {
    let mut all = [None; 8];
    for (slot, (offset, color)) in all.iter_mut().zip(stops) {
        *slot = Some(gradient::ColorStop { offset, color });
    }
    all
}

fn gradients(renderer: &mut impl Target) {
    let center = Point::new(0.5, 0.5);
    let quarter = std::f32::consts::FRAC_PI_2;
    let (red, yellow, green, blue) = (hex(0xff2d55), hex(0xffcc00), hex(0x34c759), hex(0x3478f6));
    let (dark, light) = (hex(0x8e8e93), hex(0xe5e5ea));
    let black = hex(0x1c1c1e);

    let mut striped = gradient::Linear::new(Degrees(45.0)).repeating();
    striped.stops = stops([(0.0, black), (0.05, black), (0.05, yellow), (0.1, yellow)]);
    let mut pie = gradient::Conic::new(center, -quarter)
        .clockwise()
        .repeating();
    pie.stops = stops([(0.0, dark), (0.125, dark), (0.125, light), (0.25, light)]);

    let gradients: [Gradient; 6] = [
        gradient::Conic::new(center, Radians::from(Degrees(30.0 - 90.0)))
            .clockwise()
            .add_stop(0.0, red)
            .add_stop(0.3, yellow)
            .add_stop(0.6, green)
            .add_stop(1.0, blue)
            .into(),
        striped.into(),
        gradient::Radial::new(center, 0.5)
            .add_stop(0.1, blue)
            .add_stop(0.3, Color::WHITE)
            .repeating()
            .into(),
        gradient::Linear::new(Degrees(90.0))
            .add_stop(0.0, red)
            .add_stop(1.0, blue)
            .mix(gradient::Mix::Oklch)
            .into(),
        gradient::Linear::new(Degrees(90.0))
            .add_stop(0.0, yellow)
            .add_stop(0.7, blue)
            .add_stop(1.0, Color::TRANSPARENT)
            .mix(gradient::Mix::Oklab)
            .into(),
        pie.into(),
    ];

    for (index, gradient) in gradients.into_iter().enumerate() {
        let (column, row) = ((index % 3) as f32, (index / 3) as f32);
        renderer.fill_quad(
            Quad {
                bounds: rect(10.0 + column * 105.0, 10.0 + row * 100.0, 90.0, 80.0),
                border: border::rounded(12.0),
                snap: true,
                ..Quad::default()
            },
            Background::Gradient(gradient),
        );
    }
}

fn borders(renderer: &mut impl Target) {
    use SideStyle::*;

    let (red, yellow, green, blue) = (hex(0xff2d55), hex(0xffcc00), hex(0x34c759), hex(0x3478f6));
    let (gray, light, purple) = (hex(0x8e8e93), hex(0xe5e5ea), hex(0xaf52de));
    let side = |width, style, color| Side {
        width,
        style,
        color,
    };
    let circle = |radius| Size::new(radius, radius);
    let (wide, tall) = (Size::new(45.0, 25.0), Size::new(20.0, 40.0));

    let panels = [
        Panel {
            radii: [wide, tall, wide, tall],
            color: light,
            ..Panel::default()
        }
        .border((4.0, Solid, blue)),
        Panel {
            sides: [
                side(3.0, Solid, red),
                side(8.0, Solid, green),
                side(6.0, Solid, blue),
                side(12.0, Solid, yellow),
            ],
            ..Panel::default()
        }
        .rounded(circle(16.0)),
        Panel::default()
            .rounded(circle(16.0))
            .border((9.0, Double, purple)),
        Panel::default().border((8.0, Groove, gray)),
        Panel::default()
            .rounded(circle(14.0))
            .border((8.0, Ridge, yellow)),
        Panel {
            sides: [Outset, Outset, Inset, Inset].map(|style| side(6.0, style, blue)),
            ..Panel::default()
        },
        Panel::default()
            .rounded(circle(16.0))
            .border((4.0, Dotted, red)),
        Panel::default()
            .rounded(circle(16.0))
            .border((4.0, Dashed, green)),
        Panel {
            sides: [Dotted, Dashed, Double, Solid].map(|style| side(4.0, style, blue)),
            color: light,
            ..Panel::default()
        },
    ];

    for (index, panel) in panels.into_iter().enumerate() {
        let (column, row) = ((index % 3) as f32, (index / 3) as f32);
        renderer.fill_panel(Panel {
            bounds: rect(10.0 + column * 105.0, 10.0 + row * 65.0, 90.0, 50.0),
            ..panel
        });
    }
}

thread_local! {
    /// The scale factor of the picture.
    pub static SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// Lines under text.
fn lines(renderer: &mut impl Target) {
    let lines = [
        ("Dotted line", 10.0, LineStyle::Dotted),
        ("Dashed line", 60.0, LineStyle::Dashed),
        ("Double line", 110.0, LineStyle::Double),
        ("Waves", 150.0, LineStyle::Wavy),
    ];
    for (content, top, style) in lines {
        let line = Line {
            position: Point::new(20.0, top + 32.0),
            length: width(content, 24.0),
            thickness: 3.0,
            style,
            color: hex(0xff2d55),
        };
        renderer.fill_panel(line.panel(SCALE.get()));
        label(
            renderer,
            content,
            Point::new(20.0, top + 5.0),
            24.0,
            Color::BLACK,
        );
    }
}

fn backdrop(renderer: &mut impl Target) {
    let squares = [
        (1, 1, 0xff2d55),
        (0, 1, 0xffcc00),
        (0, 0, 0x34c759),
        (1, 0, 0x3478f6),
    ];
    for (column, row, color) in squares {
        fill(
            renderer,
            rect(
                20.0 + column as f32 * 140.0,
                20.0 + row as f32 * 80.0,
                140.0,
                80.0,
            ),
            hex(color),
        );
    }
    let bounds = rect(60.0, 50.0, 200.0, 100.0);
    renderer.draw_backdrop_filter(BackdropFilter {
        bounds,
        radius: 8.0,
        border_radius: [20.0; 4],
        fade_direction: 0,
        fade_start: 1.0,
        fade_end: 1.0,
        saturation: 1.5,
        software: true,
        snap: true,
    });
    renderer.with_post_blur_layer(bounds, |renderer| {
        renderer.fill_quad(
            Quad {
                bounds,
                border: border::rounded(20.0),
                snap: true,
                ..Quad::default()
            },
            Color::from_rgba8(255, 255, 255, 0.25),
        );
    });
}
