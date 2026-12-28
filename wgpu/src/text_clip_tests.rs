//! Text drawn with `fill_text` stays inside its clip bounds, even when those sit
//! inside the layer, as a pick list's value inside a scrollable does. The twin of
//! tiny-skia's `text_clip_tests`; these draw on a GPU, so they are ignored by default:
//! `cargo test -p iced_wgpu -- --ignored text_clip_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::Headless;
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, alignment};
use crate::graphics::Viewport;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 72;

/// About 190px of text at 20px, wider than the screen.
const WIDE: &str = "WWWWWWWWWW";

fn renderer() -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen());
    renderer
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

/// One line of `content`, whatever `width` says.
fn text(
    renderer: &mut Renderer,
    content: &str,
    position: Point,
    width: f32,
    clip_bounds: Rectangle,
) {
    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(width, 24.0),
            size: Pixels(20.0),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::default(),
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        },
        position,
        Color::BLACK,
        clip_bounds,
    );
}

fn render(renderer: &mut Renderer) -> Vec<u8> {
    renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::TRANSPARENT,
    )
}

/// Whether any pixel in columns `from..to` was drawn.
fn inked(pixels: &[u8], from: u32, to: u32) -> bool {
    (0..HEIGHT).any(|y| (from..to).any(|x| pixels[((y * WIDTH + x) * 4 + 3) as usize] > 0))
}

#[test]
#[ignore = "needs a GPU adapter"]
fn text_past_a_clip_inside_its_layer_is_clipped() {
    let mut renderer = renderer();
    renderer.with_layer(
        Rectangle::new(Point::ORIGIN, Size::new(140.0, HEIGHT as f32)),
        |renderer| {
            text(
                renderer,
                WIDE,
                Point::new(0.0, 24.0),
                WIDTH as f32,
                Rectangle::new(Point::ORIGIN, Size::new(50.0, HEIGHT as f32)),
            );
        },
    );
    let pixels = render(&mut renderer);

    assert!(inked(&pixels, 0, 50), "the text inside the clip is drawn");
    assert!(!inked(&pixels, 50, WIDTH), "the text past the clip is not");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn text_past_its_own_bounds_is_clipped() {
    let mut renderer = renderer();
    text(
        &mut renderer,
        WIDE,
        Point::new(20.0, 24.0),
        15.0,
        Rectangle::new(Point::ORIGIN, Size::new(60.0, HEIGHT as f32)),
    );
    let pixels = render(&mut renderer);

    assert!(
        inked(&pixels, 40, 60),
        "the overflow inside the clip is drawn"
    );
    assert!(
        !inked(&pixels, 60, WIDTH),
        "the overflow past the clip is not"
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn text_inside_its_clip_is_drawn_whole() {
    let draw = |clip_bounds: Rectangle| {
        let mut renderer = renderer();
        text(
            &mut renderer,
            "Wi",
            Point::new(4.0, 24.0),
            40.0,
            clip_bounds,
        );
        render(&mut renderer)
    };

    assert_eq!(
        draw(Rectangle::new(
            Point::new(2.0, 0.0),
            Size::new(56.0, HEIGHT as f32)
        )),
        draw(Rectangle::INFINITE),
    );
}

/// A clip that lies off the window shows nothing, also of a letter that reaches from it onto the
/// window, as on a page that slides out.
#[test]
#[ignore = "needs a GPU adapter"]
fn text_whose_clip_is_off_the_window_is_not_drawn() {
    let corner = Point::new(-95.0, -95.0);
    let page = Rectangle::new(corner, Size::new(200.0, 160.0));

    // Both clips end five pixels before the window.
    for (position, clip) in [
        (Point::new(-15.0, 24.0), Size::new(90.0, 200.0)),
        (Point::new(24.0, -17.0), Size::new(200.0, 90.0)),
    ] {
        let clip = Rectangle::new(corner, clip);
        let draw = |clip_bounds: Rectangle| {
            let mut renderer = renderer();
            renderer.with_layer(page, |renderer| {
                text(renderer, "W", position, 24.0, clip_bounds);
            });
            render(&mut renderer)
        };

        assert!(inked(&draw(Rectangle::INFINITE), 0, WIDTH), "{position:?}");
        assert!(!inked(&draw(clip), 0, WIDTH), "{position:?} in {clip:?}");
    }
}

/// A line of letters that reach below it, as a label in a box that clips to its line. The
/// clip cuts the line where it runs out of the box, never the letters below it. The twin of
/// tiny-skia's test of the same name.
#[test]
#[ignore = "needs a GPU adapter"]
fn letters_below_a_line_at_the_edge_of_its_clip_are_drawn_whole() {
    use crate::core::text::Paragraph as _;
    use crate::graphics::text::Paragraph;

    let paragraph = Paragraph::with_text(Text {
        content: "jgyp jgyp jgyp",
        bounds: Size::INFINITE,
        size: Pixels(16.0),
        line_height: LineHeight::Relative(0.8),
        font: Font::DEFAULT,
        align_x: Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
        ellipsis: Ellipsis::None,
        hint_factor: None,
        letter_spacing: None,
    });
    let position = Point::new(10.0, 20.0);
    let clip = Rectangle::new(position, Size::new(40.0, paragraph.min_bounds().height));

    for scale in [1.0, 2.0] {
        let size = Size::new(
            (WIDTH as f32 * scale) as u32,
            (HEIGHT as f32 * scale) as u32,
        );
        let mut renderer = renderer();
        renderer.fill_paragraph(&paragraph, position, Color::BLACK, clip);
        let pixels = renderer.screenshot(
            &Viewport::with_physical_size(size, scale),
            Color::TRANSPARENT,
        );
        let inked = |rows: std::ops::Range<u32>, columns: std::ops::Range<u32>| {
            rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
                .filter(|(x, y)| pixels[((y * size.width + x) * 4 + 3) as usize] > 0)
                .count()
        };
        let physical = clip * scale;
        let bottom = (physical.y + physical.height).ceil() as u32 + 1;
        let right = (physical.x + physical.width).ceil() as u32 + 1;

        assert!(
            inked(bottom..size.height, 0..size.width) > 0,
            "the letters below the line are drawn at scale {scale}"
        );
        assert_eq!(
            inked(0..size.height, right..size.width),
            0,
            "the line is cut where it runs out of its box at scale {scale}"
        );
    }
}
