//! Scenes drawn from data, which makes their HTML too.
use super::scenes::{SCALE, Scene, Target, across, fill, fill_tiled, hex, rect, stops};
use iced_graphics::core::border;
use iced_graphics::core::renderer::{
    Blend, Filter, Group, Line, LineStyle, Panel, Quad, Renderer, Side, SideStyle as Style, Tile,
};
use iced_graphics::core::{
    Background, Color, Degrees, Gradient, Matrix, Point, Rectangle, Size, Vector, gradient,
};

const RED: u32 = 0xff2d55;
const GREEN: u32 = 0x34c759;
const BLUE: u32 = 0x3478f6;
const YELLOW: u32 = 0xffcc00;
const BLACK: u32 = 0x1c1c1e;

const STYLES: [(&str, Style); 8] = [
    ("solid", Style::Solid),
    ("double", Style::Double),
    ("dashed", Style::Dashed),
    ("dotted", Style::Dotted),
    ("groove", Style::Groove),
    ("ridge", Style::Ridge),
    ("inset", Style::Inset),
    ("outset", Style::Outset),
];

fn style_name(style: Style) -> &'static str {
    STYLES
        .iter()
        .find(|(_, other)| *other == style)
        .expect("a border style")
        .0
}

fn css(color: Color) -> String {
    let [r, g, b, _] = color.into_rgba8();
    format!("rgba({r},{g},{b},{})", color.a)
}

fn place(bounds: Rectangle) -> String {
    format!(
        "left:{}px;top:{}px;width:{}px;height:{}px;",
        bounds.x, bounds.y, bounds.width, bounds.height
    )
}

fn panel_html(panel: &Panel) -> String {
    let join = |values: Vec<String>| values.join(" ");
    let px = |values: &[f32]| join(values.iter().map(|value| format!("{value}px")).collect());
    let sides = &panel.sides;
    format!(
        "<div style='{}border-style:{};border-color:{};border-width:{};border-radius:{}/{};background:{}'></div>",
        place(panel.bounds),
        join(
            sides
                .iter()
                .map(|side| style_name(side.style).to_owned())
                .collect()
        ),
        join(sides.iter().map(|side| css(side.color)).collect()),
        px(&sides.map(|side| side.width)),
        px(&panel.radii.map(|radius| radius.width)),
        px(&panel.radii.map(|radius| radius.height)),
        css(panel.color),
    )
}

/// Every width from 1 to 12, with square corners and then with every radius.
fn every_width(style: Style) -> Vec<Panel> {
    const RADII: [f32; 12] = [1., 2., 3., 4., 6., 8., 10., 12., 14., 16., 18., 20.];
    let color = match style {
        Style::Groove | Style::Ridge => hex(0x8e8e93),
        Style::Inset => Color::BLACK,
        Style::Outset => hex(YELLOW),
        _ => hex(BLUE),
    };
    (0..24_u8)
        .map(|index| {
            let (column, row) = (f32::from(index % 6), f32::from(index / 6));
            let radius = if index < 12 {
                0.0
            } else {
                RADII[usize::from(index) - 12]
            };
            Panel {
                bounds: rect(4.3 + column * 53.0, 3.6 + row * 49.2, 46.0, 42.0),
                ..Panel::default()
            }
            .rounded(Size::new(radius, radius))
            .border((f32::from(index % 12) + 1.0, style, color))
        })
        .collect()
}

/// Every radius with the same width.
fn every_radius(width: f32) -> Vec<Panel> {
    let size = Size::new;
    let corners = [
        [size(5.0, 5.0); 4],
        [size(12.0, 12.0); 4],
        [size(40.0, 40.0); 4],
        [size(30.0, 12.0); 4],
        [
            size(20.0, 20.0),
            size(0.0, 0.0),
            size(8.0, 14.0),
            size(0.0, 0.0),
        ],
    ];
    let styles = [Style::Solid, Style::Double, Style::Dashed, Style::Dotted];
    let mut panels = Vec::new();
    for (row, style) in styles.into_iter().enumerate() {
        for (column, radii) in corners.into_iter().enumerate() {
            let side = (width, style, hex(if row % 2 == 0 { BLUE } else { RED }));
            panels.push(
                Panel {
                    bounds: rect(
                        5.0 + column as f32 * 63.0,
                        5.0 + row as f32 * 49.0,
                        56.0,
                        43.0,
                    ),
                    radii,
                    ..Panel::default()
                }
                .border(side),
            );
        }
    }
    panels
}

const LINES: [(&str, LineStyle); 5] = [
    ("solid", LineStyle::Solid),
    ("double", LineStyle::Double),
    ("dashed", LineStyle::Dashed),
    ("dotted", LineStyle::Dotted),
    ("wavy", LineStyle::Wavy),
];

/// Lines under text of every size, thickness and distance from it.
fn every_line() -> impl Iterator<Item = UnderLine> {
    const THICKNESS: [f32; 5] = [1.0, 2.0, 3.0, 4.5, 7.0];
    const SIZES: [f32; 4] = [12.0, 16.0, 21.0, 24.0];
    const OFFSETS: [f32; 3] = [0.0, 1.5, 4.0];
    (0..15).map(|index| UnderLine {
        left: 8.0 + (index % 3) as f32 * 103.4,
        top: 2.0 + (index / 3) as f32 * 33.3,
        size: SIZES[index % 4],
        thickness: THICKNESS[index / 3],
        offset: OFFSETS[index % 3],
    })
}

/// A line under a space that is followed by [`UnderLine::SPACING`].
struct UnderLine {
    left: f32,
    top: f32,
    size: f32,
    thickness: f32,
    offset: f32,
}

impl UnderLine {
    const HEIGHT: f32 = 24.0;
    const SPACING: f32 = 80.0;

    fn html(&self, style: &str) -> String {
        let Self {
            left,
            top,
            size,
            thickness,
            offset,
        } = self;
        format!(
            "<div style='left:{left}px;top:{top}px;font:{size}px/{}px F;letter-spacing:{}px;white-space:pre;text-decoration:underline {style} {thickness}px #ff2d55;text-underline-offset:{offset}px'> </div>",
            Self::HEIGHT,
            Self::SPACING,
        )
    }

    /// The line, as far down as Firefox puts it: it rounds what a font measures,
    /// and the offset.
    fn line(&self, style: LineStyle, scale: f32) -> Line {
        let size = self.size * scale;
        let (ascent, descent) = ((size * 0.935).round(), (size * 0.265).round());
        let baseline = (Self::HEIGHT * scale - ascent - descent) * 0.5 + ascent;
        Line {
            position: Point::new(
                self.left,
                self.top + (baseline + (self.offset * scale - 0.5).ceil()) / scale,
            ),
            length: self.size * 0.265 + Self::SPACING,
            thickness: self.thickness,
            style,
            color: hex(RED),
        }
    }
}

/// Sides that differ, in pairs and all at once.
fn mixed_sides() -> Vec<Panel> {
    use Style::*;
    let clear = |color| Color {
        a: 0.5,
        ..hex(color)
    };
    let side = |width, style, color| Side {
        width,
        style,
        color,
    };
    let (r, g, b, y) = (hex(RED), hex(GREEN), hex(BLUE), hex(YELLOW));
    let none = side(0.0, Solid, r);
    let round = Size::new(14.0, 14.0);
    let all = [
        (
            [
                side(2., Solid, r),
                side(8., Solid, g),
                side(5., Solid, b),
                side(12., Solid, y),
            ],
            0.0,
        ),
        (
            [
                side(2., Solid, r),
                side(8., Solid, g),
                side(5., Solid, b),
                side(12., Solid, y),
            ],
            1.0,
        ),
        (
            [
                side(6., Dotted, r),
                side(3., Dotted, g),
                side(6., Dotted, b),
                side(9., Dotted, y),
            ],
            0.0,
        ),
        (
            [
                side(6., Dotted, r),
                side(3., Dotted, g),
                side(6., Dotted, b),
                side(9., Dotted, y),
            ],
            1.0,
        ),
        (
            [
                side(4., Dashed, r),
                side(2., Dashed, g),
                side(7., Dashed, b),
                side(5., Dashed, y),
            ],
            0.0,
        ),
        (
            [
                side(4., Dashed, r),
                side(2., Dashed, g),
                side(7., Dashed, b),
                side(5., Dashed, y),
            ],
            1.0,
        ),
        (
            [
                side(5., Dotted, r),
                side(5., Dashed, g),
                side(5., Solid, b),
                side(5., Double, y),
            ],
            0.0,
        ),
        (
            [
                side(5., Dotted, r),
                side(5., Dashed, g),
                side(5., Solid, b),
                side(5., Double, y),
            ],
            1.0,
        ),
        (
            [
                side(6., Solid, clear(RED)),
                side(6., Solid, clear(RED)),
                side(6., Solid, clear(BLUE)),
                side(6., Solid, clear(BLUE)),
            ],
            0.0,
        ),
        (
            [
                side(6., Solid, clear(RED)),
                side(6., Solid, clear(RED)),
                side(6., Solid, clear(BLUE)),
                side(6., Solid, clear(BLUE)),
            ],
            1.0,
        ),
        ([side(6., Double, b), none, side(6., Dotted, b), none], 0.0),
        ([none, side(6., Dashed, b), none, side(6., Solid, r)], 1.0),
        (
            [
                side(5., Groove, g),
                side(9., Ridge, g),
                side(5., Inset, g),
                side(9., Outset, g),
            ],
            0.0,
        ),
        (
            [
                side(5., Groove, g),
                side(9., Ridge, g),
                side(5., Inset, g),
                side(9., Outset, g),
            ],
            1.0,
        ),
        ([side(4., Dashed, b), none, none, none], 0.0),
        ([side(4., Dotted, b), side(4., Dotted, b), none, none], 1.0),
    ];
    all.into_iter()
        .enumerate()
        .map(|(index, (sides, rounded))| {
            let (column, row) = ((index % 4) as f32, (index / 4) as f32);
            Panel {
                bounds: rect(6.0 + column * 79.0, 5.0 + row * 49.0, 70.0, 42.0),
                sides,
                color: if index % 3 == 0 {
                    hex(0xe5e5ea)
                } else {
                    Color::TRANSPARENT
                },
                ..Panel::default()
            }
            .rounded(round * rounded)
        })
        .collect()
}

/// The angle in degrees of a linear gradient, then its stops; or else its CSS.
fn every_gradient() -> Vec<(Gradient, String)> {
    let (r, b, y) = (hex(RED), hex(BLUE), hex(YELLOW));
    let clear = Color { a: 0.0, ..r };
    let mut all: Vec<(Gradient, String)> = [0.0, 33.0, 90.0, 135.0, 200.0, 270.0]
        .into_iter()
        .map(|angle| {
            (
                gradient::Linear::new(Degrees(angle))
                    .add_stop(0.0, b)
                    .add_stop(0.35, y)
                    .add_stop(1.0, r)
                    .into(),
                format!(
                    "linear-gradient({angle}deg,{},{} 35%,{})",
                    css(b),
                    css(y),
                    css(r)
                ),
            )
        })
        .collect();
    let mut hard = gradient::Linear::new(Degrees(60.0));
    hard.stops = stops([(0.0, r), (0.5, r), (0.5, b), (1.0, b)]);
    all.push((
        hard.into(),
        format!("linear-gradient(60deg,{0} 50%,{1} 50%)", css(r), css(b)),
    ));
    all.push((
        gradient::Linear::new(Degrees(90.0))
            .add_stop(0.0, r)
            .add_stop(1.0, Color::TRANSPARENT)
            .into(),
        format!("linear-gradient(90deg,{},transparent)", css(r)),
    ));
    all.push((
        gradient::Linear::new(Degrees(90.0))
            .add_stop(0.2, clear)
            .add_stop(0.8, b)
            .into(),
        format!("linear-gradient(90deg,{} 20%,{} 80%)", css(clear), css(b)),
    ));
    all.push((
        gradient::Radial::elliptical(Point::new(0.5, 0.5), 0.5, 0.5)
            .add_stop(0.0, y)
            .add_stop(1.0, b)
            .into(),
        format!("radial-gradient(closest-side,{},{})", css(y), css(b)),
    ));
    all.push((
        gradient::Radial::elliptical(Point::new(0.25, 0.4), 0.4, 0.8)
            .add_stop(0.0, y)
            .add_stop(0.5, r)
            .add_stop(1.0, b)
            .into(),
        format!(
            "radial-gradient(40% 80% at 25% 40%,{},{},{})",
            css(y),
            css(r),
            css(b)
        ),
    ));
    let mut ring = gradient::Radial::elliptical(Point::new(0.5, 0.5), 0.5, 0.5);
    ring.stops = stops([(0.0, y), (0.6, y), (0.6, b), (1.0, b)]);
    all.push((
        ring.into(),
        format!(
            "radial-gradient(closest-side,{0} 60%,{1} 60%)",
            css(y),
            css(b)
        ),
    ));
    all.push((
        gradient::Conic::new(Point::new(0.5, 0.5), Degrees(-90.0))
            .clockwise()
            .add_stop(0.0, r)
            .add_stop(0.5, b)
            .add_stop(1.0, r)
            .into(),
        format!("conic-gradient({0},{1},{0})", css(r), css(b)),
    ));
    let mut pie = gradient::Conic::new(Point::new(0.3, 0.6), Degrees(-50.0)).clockwise();
    pie.stops = stops([(0.0, r), (0.4, r), (0.4, b), (1.0, b)]);
    all.push((
        pie.into(),
        format!(
            "conic-gradient(from 40deg at 30% 60%,{0} 40%,{1} 40%)",
            css(r),
            css(b)
        ),
    ));
    all.push((
        gradient::Linear::new(Degrees(120.0))
            .add_stop(0.0, b)
            .add_stop(0.15, y)
            .repeating()
            .into(),
        format!(
            "repeating-linear-gradient(120deg,{},{} 15%)",
            css(b),
            css(y)
        ),
    ));
    all.push((
        gradient::Linear::new(Degrees(90.0))
            .add_stop(0.0, r)
            .add_stop(1.0, b)
            .mix(gradient::Mix::Oklab)
            .into(),
        format!("linear-gradient(90deg in oklab,{},{})", css(r), css(b)),
    ));
    all
}

fn cell(index: usize) -> Rectangle {
    rect(
        4.4 + (index % 4) as f32 * 79.0,
        4.7 + (index / 4) as f32 * 49.0,
        72.0,
        42.0,
    )
}

fn every_filter() -> Vec<(Vec<Filter>, String)> {
    let shadow = |x, y, blur| Filter::DropShadow {
        color: Color {
            a: 0.6,
            ..hex(BLUE)
        },
        offset: Vector::new(x, y),
        blur,
    };
    let cast = |x: f32, y: f32, blur: f32| {
        (
            vec![shadow(x, y, blur)],
            format!("drop-shadow({x}px {y}px {blur}px rgba(52,120,246,.6))"),
        )
    };
    let mut all: Vec<_> = [0.4, 1.0, 1.7, 2.5, 4.0, 6.0]
        .into_iter()
        .map(|blur: f32| (vec![Filter::Blur(blur)], format!("blur({blur}px)")))
        .collect();
    all.extend([
        cast(3.0, 4.0, 0.0),
        cast(0.5, 1.3, 1.0),
        cast(4.0, 4.0, 3.0),
        cast(-3.0, 2.0, 6.0),
        cast(0.0, 0.0, 10.0),
    ]);
    all.push((
        vec![Filter::Blur(1.5), Filter::Saturate(0.3)],
        "blur(1.5px) saturate(.3)".to_owned(),
    ));
    all
}

fn every_transform() -> Vec<(Matrix, String)> {
    let turn = |degrees: f32| {
        (
            Matrix::rotate(Degrees(degrees)),
            format!("rotate({degrees}deg)"),
        )
    };
    vec![
        turn(3.0),
        turn(45.0),
        turn(-70.0),
        (Matrix::scale(0.63, 0.63), "scale(.63)".to_owned()),
        (Matrix::scale(1.17, 0.9), "scale(1.17,.9)".to_owned()),
        (
            Matrix::skew(Degrees(12.0), Degrees(0.0)),
            "skewX(12deg)".to_owned(),
        ),
        (
            Matrix::translate(2.3, -1.7),
            "translate(2.3px,-1.7px)".to_owned(),
        ),
        (
            Matrix::translate(0.5, 0.5) * Matrix::scale(1.1, 1.1),
            "translate(.5px,.5px) scale(1.1)".to_owned(),
        ),
        (
            Matrix::perspective(150.0) * Matrix::rotate_3d(1.0, 0.0, 0.0, Degrees(40.0)),
            "perspective(150px) rotateX(40deg)".to_owned(),
        ),
    ]
}

const BLENDS: [(&str, Blend); 16] = [
    ("normal", Blend::Normal),
    ("multiply", Blend::Multiply),
    ("screen", Blend::Screen),
    ("overlay", Blend::Overlay),
    ("darken", Blend::Darken),
    ("lighten", Blend::Lighten),
    ("color-dodge", Blend::ColorDodge),
    ("color-burn", Blend::ColorBurn),
    ("hard-light", Blend::HardLight),
    ("soft-light", Blend::SoftLight),
    ("difference", Blend::Difference),
    ("exclusion", Blend::Exclusion),
    ("hue", Blend::Hue),
    ("saturation", Blend::Saturation),
    ("color", Blend::Color),
    ("luminosity", Blend::Luminosity),
];

/// What tile `index` repeats.
fn tile_picture(index: usize) -> Gradient {
    if index.is_multiple_of(2) {
        let mut linear = gradient::Linear::new(Degrees(90.0));
        linear.stops = stops([
            (0.0, hex(BLUE)),
            (0.5, hex(BLUE)),
            (0.5, hex(YELLOW)),
            (1.0, hex(YELLOW)),
        ]);
        linear.into()
    } else {
        gradient::Radial::elliptical(Point::new(0.5, 0.5), 0.5, 0.5)
            .add_stop(0.6, hex(RED))
            .add_stop(0.8, Color::TRANSPARENT)
            .into()
    }
}

/// Where the first tile is.
fn every_tile() -> Vec<Rectangle> {
    (0..12_u8)
        .map(|index| {
            let area = cell(usize::from(index));
            let n = f32::from(index);
            let size = Size::new(7.0 + n * 1.3, 6.0 + n * 0.7);
            let at = Point::new(area.x + n * 0.9 - 3.0, area.y + n * 0.6);
            Rectangle::new(at, size)
        })
        .collect()
}

pub fn scenes() -> Vec<Scene> {
    let panels = |name: String, panels: Vec<Panel>| Scene {
        name: name.leak(),
        html: panels.iter().map(panel_html).collect::<String>().leak(),
        tolerance: 0.01,
    };
    let html = |name, html: String| Scene {
        name,
        html: html.leak(),
        tolerance: 0.01,
    };
    let mut all: Vec<Scene> = STYLES
        .iter()
        .map(|(name, style)| panels(format!("widths-{name}"), every_width(*style)))
        .collect();
    for width in RADII_WIDTHS {
        all.push(panels(format!("radii-{width}"), every_radius(width)));
    }
    all.push(panels("sides".to_owned(), mixed_sides()));
    for (name, _) in LINES {
        let lines = every_line().map(|line| line.html(name)).collect();
        all.push(html(format!("lines-{name}").leak(), lines));
    }
    all.push(html(
        "gradients-more",
        every_gradient()
            .iter()
            .enumerate()
            .map(|(i, (_, css))| format!("<div style='{}background:{css}'></div>", place(cell(i))))
            .collect(),
    ));
    all.push(html(
        "filters-more",
        every_filter()
            .iter()
            .enumerate()
            .map(|(i, (_, css))| {
                let bounds = cell(i).shrink(8.0);
                format!(
                    "<div style='{}background:#ff2d55;border-radius:6px;filter:{css}'></div>",
                    place(bounds)
                )
            })
            .collect(),
    ));
    all.push(html(
        "moves",
        MOVES
            .iter()
            .enumerate()
            .map(|(i, [x, y])| {
                format!(
                    "<div style='{}background:#e5e5ea;{}transform:translate({x}px,{y}px)'>{}</div>",
                    place(cell(i)),
                    if i >= 6 {
                        "border:3px solid #3478f6;border-radius:8px;box-sizing:border-box;"
                    } else {
                        ""
                    },
                    MOVED
                        .iter()
                        .map(|[x, y, w, h]| format!(
                            "<div style='left:{x}px;top:{y}px;width:{w}px;height:{h}px;background:#1c1c1e'></div>"
                        ))
                        .collect::<String>()
                )
            })
            .collect(),
    ));
    all.push(html(
        "transforms-more",
        every_transform()
            .iter()
            .enumerate()
            .map(|(i, (_, css))| {
                let bounds = transform_cell(i);
                format!("<div style='{}background:#e5e5ea;border:3px solid #3478f6;border-radius:8px;transform:{css}'><div style='left:20px;top:10px;width:30px;height:10px;background:#1c1c1e'></div></div>", place(bounds))
            })
            .collect(),
    ));
    all.push(html(
        "blends-more",
        BLENDS
            .iter()
            .enumerate()
            .map(|(i, (css, _))| {
                format!("<div style='{}background:#34a0c7'><div style='left:8.4px;top:9.3px;width:40.6px;height:20px;background:#ff9f2d;mix-blend-mode:{css}'></div><div style='left:30px;top:20px;width:30px;height:18px;background:rgba(175,82,222,.6);mix-blend-mode:{css}'></div></div>", place(cell(i)))
            })
            .collect(),
    ));
    let circle = "linear-gradient(90deg,#3478f6,#af52de)";
    all.push(html(
        "masks-more",
        [
            "clip-path:circle(20.3px at 30.2px 21.7px)".to_owned(),
            "clip-path:ellipse(30px 15px)".to_owned(),
            "clip-path:inset(5.5px 10px round 8px)".to_owned(),
            "mask:linear-gradient(45deg,black,transparent)".to_owned(),
            "mask:radial-gradient(closest-side,black 60%,transparent)".to_owned(),
            "mask:linear-gradient(90deg,rgba(0,0,0,.3) 50%,black 50%)".to_owned(),
        ]
        .iter()
        .enumerate()
        .map(|(i, css)| {
            format!(
                "<div style='{}background:{circle};{css}'></div>",
                place(cell(i))
            )
        })
        .collect(),
    ));
    all.push(html(
        "clips",
        every_clip()
            .iter()
            .enumerate()
            .map(|(i, (css, _))| {
                format!(
                    "<div style='{}background:#3478f6;clip-path:{css}'></div>",
                    place(cell(i))
                )
            })
            .collect(),
    ));
    let tiles: String = every_tile()
        .iter()
        .enumerate()
        .map(|(i, tile)| {
            let area = cell(i);
            let at = tile.position() - area.position();
            let picture = if i % 2 == 0 {
                "linear-gradient(90deg,#3478f6 50%,#ffcc00 50%)"
            } else {
                "radial-gradient(closest-side,#ff2d55 60%,transparent 80%)"
            };
            format!(
                "<div style='{}background:{picture} {}px {}px / {}px {}px'></div>",
                place(area),
                at.x,
                at.y,
                tile.width,
                tile.height
            )
        })
        .collect();
    all.push(html("tiles-more", tiles.clone()));
    // The same tiles through a group, the path pictures take.
    all.push(html("tiles-group", tiles));
    all
}

const RADII_WIDTHS: [f32; 4] = [1.0, 3.0, 6.0, 10.0];

/// A border's width as a browser lays the box out: whole device pixels.
fn snapped_border(width: f32) -> f32 {
    let scale = SCALE.get();
    (width * scale + 1.0e-3).floor() / scale
}

/// Translations of the cells of `moves`.
const MOVES: [[f32; 2]; 12] = [
    [1.0, 0.0],
    [2.3, -1.7],
    [0.5, 0.5],
    [-0.4, 0.4],
    [0.2, 0.6],
    [1.25, -0.75],
    [0.1, 0.1],
    [-0.3, -0.3],
    [0.45, 0.55],
    [3.7, 2.2],
    [-1.5, 1.5],
    [0.8, 0.9],
];

/// What is inside each cell of `moves`, from its corner.
const MOVED: [[f32; 4]; 3] = [
    [20.0, 10.0, 30.0, 10.0],
    [40.4, 25.7, 20.3, 7.6],
    [3.3, 30.1, 9.9, 9.9],
];

fn transform_cell(index: usize) -> Rectangle {
    rect(
        15.0 + (index % 3) as f32 * 105.0,
        12.0 + (index / 3) as f32 * 65.0,
        80.0,
        45.0,
    )
}

pub fn draw(name: &str, renderer: &mut impl Target) {
    let panels = if let Some(style) = name.strip_prefix("widths-") {
        every_width(
            STYLES
                .iter()
                .find(|(name, _)| *name == style)
                .expect("a style")
                .1,
        )
    } else if let Some(width) = name.strip_prefix("radii-") {
        every_radius(width.parse().expect("a width"))
    } else if let Some(name) = name.strip_prefix("lines-") {
        let style = LINES
            .iter()
            .find(|(other, _)| *other == name)
            .expect("a style")
            .1;
        let scale = SCALE.get();
        every_line()
            .map(|line| line.line(style, scale).panel(scale))
            .collect()
    } else if name == "sides" {
        mixed_sides()
    } else {
        match name {
            "gradients-more" => {
                for (i, (gradient, _)) in every_gradient().into_iter().enumerate() {
                    fill(renderer, cell(i), Background::Gradient(gradient));
                }
            }
            "filters-more" => {
                for (i, (filters, _)) in every_filter().into_iter().enumerate() {
                    let bounds = cell(i).shrink(8.0);
                    let group = Group {
                        filters,
                        ..Group::default()
                    };
                    renderer.with_group(bounds, &group, |renderer| {
                        round(renderer, bounds, 6.0, hex(RED));
                    });
                }
            }
            "moves" => {
                for (i, [x, y]) in MOVES.into_iter().enumerate() {
                    let bounds = cell(i);
                    renderer.with_group(bounds, &Matrix::translate(x, y).into(), |renderer| {
                        // The second half has a border, which the rest is inside of.
                        let border = if i >= 6 { 3.0 } else { 0.0 };
                        renderer.fill_panel(
                            Panel {
                                bounds,
                                color: hex(0xe5e5ea),
                                ..Panel::default()
                            }
                            .rounded(Size::new(border * 8.0 / 3.0, border * 8.0 / 3.0))
                            .border((border, Style::Solid, hex(BLUE))),
                        );
                        let inside = snapped_border(border);
                        for [x, y, w, h] in MOVED {
                            fill(
                                renderer,
                                rect(bounds.x + inside + x, bounds.y + inside + y, w, h),
                                hex(0x1c1c1e),
                            );
                        }
                    });
                }
            }
            "transforms-more" => {
                for (i, (matrix, _)) in every_transform().into_iter().enumerate() {
                    let bounds = transform_cell(i);
                    renderer.with_group(
                        bounds,
                        &matrix.around(bounds.center()).into(),
                        |renderer| {
                            renderer.fill_panel(
                                Panel {
                                    bounds,
                                    color: hex(0xe5e5ea),
                                    ..Panel::default()
                                }
                                .rounded(Size::new(8.0, 8.0))
                                .border((
                                    3.0,
                                    Style::Solid,
                                    hex(BLUE),
                                )),
                            );
                            fill(
                                renderer,
                                rect(
                                    bounds.x + 20.0 + snapped_border(3.0),
                                    bounds.y + 10.0 + snapped_border(3.0),
                                    30.0,
                                    10.0,
                                ),
                                hex(BLACK),
                            );
                        },
                    );
                }
            }
            "blends-more" => {
                for (i, (_, blend)) in BLENDS.into_iter().enumerate() {
                    let at = cell(i);
                    fill(renderer, at, hex(0x34a0c7));
                    for (x, y, w, h, color) in [
                        (8.4, 9.3, 40.6, 20.0, hex(0xff9f2d)),
                        (
                            30.0,
                            20.0,
                            30.0,
                            18.0,
                            Color {
                                a: 0.6,
                                ..hex(0xaf52de)
                            },
                        ),
                    ] {
                        let bounds = rect(at.x + x, at.y + y, w, h);
                        renderer.with_group(bounds, &blend.into(), |renderer| {
                            fill(renderer, bounds, color);
                        });
                    }
                }
            }
            "masks-more" => masks(renderer),
            "clips" => clips(renderer),
            "tiles-more" => {
                for (i, tile) in every_tile().into_iter().enumerate() {
                    fill_tiled(renderer, tile, cell(i), tile_picture(i));
                }
            }
            "tiles-group" => {
                for (i, tile) in every_tile().into_iter().enumerate() {
                    let group = Group {
                        tile: Some(Tile {
                            area: cell(i),
                            step: tile.size(),
                        }),
                        ..Group::default()
                    };
                    renderer.with_group(tile, &group, |renderer| {
                        fill(renderer, tile, tile_picture(i));
                    });
                }
            }
            _ => unreachable!("{name} is not drawn"),
        }
        return;
    };
    for panel in panels {
        renderer.fill_panel(panel);
    }
}

fn round(
    renderer: &mut impl Renderer,
    bounds: Rectangle,
    radius: f32,
    color: impl Into<Background>,
) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: border::rounded(radius),
            snap: true,
            ..Quad::default()
        },
        color,
    );
}

/// `clip-path` shapes at fractional places, and the panel each is in a cell.
fn every_clip() -> Vec<(&'static str, Panel)> {
    let circle = |[x, y]: [f32; 2], radius: f32| ([x, y], [radius; 2]);
    let ellipse = |[x, y]: [f32; 2], radii: [f32; 2]| ([x, y], radii);
    let oval = |([x, y], [rx, ry]): ([f32; 2], [f32; 2])| {
        Panel {
            bounds: rect(x - rx, y - ry, 2.0 * rx, 2.0 * ry),
            ..Panel::default()
        }
        .rounded(Size::new(rx, ry))
    };
    let inset = |[top, right, bottom, left]: [f32; 4], radii: [[f32; 2]; 4]| Panel {
        bounds: rect(left, top, 72.0 - left - right, 42.0 - top - bottom),
        radii: radii.map(|[x, y]| Size::new(x, y)),
        ..Panel::default()
    };
    // `circle(33%)` takes a share of the box's diagonal over the root of two.
    let share = 0.33 * ((72.0f32 * 72.0 + 42.0 * 42.0) / 2.0).sqrt();
    vec![
        (
            "circle(20.3px at 30.2px 21.7px)",
            oval(circle([30.2, 21.7], 20.3)),
        ),
        (
            "ellipse(30.4px 15.3px at 35.6px 20.9px)",
            oval(ellipse([35.6, 20.9], [30.4, 15.3])),
        ),
        (
            "inset(5.5px 10.3px 4.2px 7.7px round 8.4px)",
            inset([5.5, 10.3, 4.2, 7.7], [[8.4; 2]; 4]),
        ),
        (
            "inset(3.3px 6.6px 7.7px 2.2px)",
            inset([3.3, 6.6, 7.7, 2.2], [[0.0; 2]; 4]),
        ),
        (
            "inset(4.5px round 20px 6.5px 12.25px 3px / 10px 14px 6px 9.5px)",
            inset(
                [4.5; 4],
                [[20.0, 10.0], [6.5, 14.0], [12.25, 6.0], [3.0, 9.5]],
            ),
        ),
        ("circle(33%)", oval(circle([36.0, 21.0], share))),
        (
            "ellipse(40% 45% at 60% 40%)",
            oval(ellipse([43.2, 16.8], [28.8, 18.9])),
        ),
        // Its radii take shares of the box, then shrink to fit the inset.
        ("inset(1.3px round 50%)", inset([1.3; 4], [[36.0, 21.0]; 4])),
        (
            "circle(2.7px at 10.4px 9.6px)",
            oval(circle([10.4, 9.6], 2.7)),
        ),
        (
            "inset(10.25px 20.75px round 3.6px 0 7.2px 1px)",
            inset(
                [10.25, 20.75, 10.25, 20.75],
                [[3.6; 2], [0.0; 2], [7.2; 2], [1.0; 2]],
            ),
        ),
        (
            "ellipse(closest-side farthest-side at 40.3% 61.7%)",
            oval(ellipse([29.016, 25.914], [29.016, 25.914])),
        ),
        (
            "inset(-2px 5px 0 -3px round 12px)",
            inset([-2.0, 5.0, 0.0, -3.0], [[12.0; 2]; 4]),
        ),
    ]
}

fn clips(renderer: &mut impl Target) {
    for (i, (_, panel)) in every_clip().into_iter().enumerate() {
        let bounds = cell(i);
        renderer.with_mask(
            bounds,
            |renderer| fill(renderer, bounds, hex(BLUE)),
            |renderer| {
                renderer.fill_panel(
                    Panel {
                        bounds: panel.bounds + Vector::new(bounds.x, bounds.y),
                        color: Color::BLACK,
                        ..panel
                    }
                    .exact(),
                );
            },
        );
    }
}

fn masks(renderer: &mut impl Target) {
    let radial = gradient::Radial::elliptical(Point::new(0.5, 0.5), 0.5, 0.5)
        .add_stop(0.6, Color::BLACK)
        .add_stop(1.0, Color::TRANSPARENT);
    let third = Color {
        a: 0.3,
        ..Color::BLACK
    };
    let mut half = gradient::Linear::new(Degrees(90.0));
    half.stops = stops([
        (0.0, third),
        (0.5, third),
        (0.5, Color::BLACK),
        (1.0, Color::BLACK),
    ]);
    for i in 0..6 {
        let bounds = cell(i);
        renderer.with_mask(
            bounds,
            |renderer| fill(renderer, bounds, across(90.0, hex(BLUE), hex(0xaf52de))),
            |renderer| match i {
                0..=2 => {
                    let (shape, radius) = [
                        (
                            rect(30.2 - 20.3, 21.7 - 20.3, 40.6, 40.6),
                            Size::new(20.3, 20.3),
                        ),
                        (rect(6.0, 6.0, 60.0, 30.0), Size::new(30.0, 15.0)),
                        (rect(10.0, 5.5, 52.0, 31.0), Size::new(8.0, 8.0)),
                    ][i];
                    renderer.fill_panel(
                        Panel {
                            bounds: shape + Vector::new(bounds.x, bounds.y),
                            color: Color::BLACK,
                            ..Panel::default()
                        }
                        .rounded(radius)
                        .exact(),
                    );
                }
                3 => fill(
                    renderer,
                    bounds,
                    across(45.0, Color::BLACK, Color::TRANSPARENT),
                ),
                4 => fill(renderer, bounds, Background::Gradient(radial.into())),
                _ => fill(renderer, bounds, Background::Gradient(half.into())),
            },
        );
    }
}
