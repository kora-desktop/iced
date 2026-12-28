use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<Box<dyn compositor::Display>, Box<dyn compositor::Window>>,
    clip_mask: tiny_skia::Mask,
    frames: VecDeque<Frame>,
    max_age: u8,
}

#[derive(Clone)]
struct Frame {
    background: Color,
    layers: Vec<Layer>,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => Ok(new(settings.into(), display)),
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn layout_renderer(settings: graphics::Settings) -> Option<Self::Renderer> {
        let settings = Settings::from(settings);

        Some(Renderer::for_layout(
            settings.default_font,
            settings.default_text_size,
        ))
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(self.settings.default_font, self.settings.default_text_size)
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let mut window = softbuffer::Surface::new(&self.context, Box::new(window.clone()) as _)
            .expect("Create softbuffer surface for window");

        // The pixels already carry premultiplied alpha, as wgpu presents them. Wayland and
        // Android show it; elsewhere the alpha byte stays ignored.
        let alpha = softbuffer::AlphaMode::Premultiplied;
        if window.supports_alpha_mode(alpha) {
            window
                .set_alpha_mode(alpha)
                .expect("Present premultiplied alpha");
        }

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            frames: VecDeque::new(),
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask = tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.frames.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(settings: Settings, display: impl compositor::Display) -> Compositor {
    #[allow(unsafe_code)]
    let context =
        softbuffer::Context::new(Box::new(display) as _).expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let acquire_start = crate::core::time::Instant::now();
    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;
    crate::graphics::frame_stats::set(0, acquire_start.elapsed());
    let record_start = crate::core::time::Instant::now();

    renderer.measure(viewport.scale_factor());

    let last_frame = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.frames.truncate(surface.max_age as usize);

        if age > 0 {
            surface.frames.get(age as usize - 1)
        } else {
            None
        }
    };

    let damage = last_frame
        .and_then(|last_frame| {
            (last_frame.background == background).then(|| {
                damage::diff(
                    &last_frame.layers,
                    renderer.layers(),
                    |layer| layer.drawn_area().into_iter().collect(),
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        renderer.trim_captures();
        if let Some(last_frame) = last_frame {
            surface.frames.push_front(last_frame.clone());
        }
    } else {
        surface.frames.push_front(Frame {
            background,
            layers: renderer.layers().to_vec(),
        });

        let damage = damage::group(damage, Rectangle::with_size(viewport.logical_size()));
        let damage = crate::with_glass(renderer.layers(), damage);

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        renderer.draw(
            &mut pixels,
            &mut surface.clip_mask,
            viewport,
            &damage,
            background,
        );
    }

    crate::graphics::frame_stats::set(1, record_start.elapsed());
    on_pre_present();
    let swap_start = crate::core::time::Instant::now();
    let presented = buffer.present().map_err(|_| compositor::SurfaceError::Lost);
    crate::graphics::frame_stats::set(2, swap_start.elapsed());
    presented
}

/// A screenshot kept for the next: its pixels, and what drew them.
pub(crate) struct Shot {
    size: Size<u32>,
    scale_factor: f32,
    background: Color,
    layers: Vec<Layer>,
    pixels: Vec<u32>,
    clip_mask: tiny_skia::Mask,
}

/// What to draw for `damage`: itself, the one rectangle around it, or the whole frame,
/// whichever costs least. Drawing a rectangle costs about its share of a full redraw, plus a
/// walk over every layer, so one rectangle always pays (90% of a page took 85% of the time).
/// Several do not once they cover most of the frame: from about 80% they took as long as a
/// full redraw, at 70% 80-90% of it. Many are drawn as the one rectangle around them.
fn drawn_as(damage: Vec<Rectangle>, full: Rectangle) -> Vec<Rectangle> {
    const MANY: usize = 4;
    const MOST: f32 = 0.7;

    if damage.len() < 2 {
        return damage;
    }

    let area: f32 = damage
        .iter()
        .filter_map(|rectangle| rectangle.intersection(&full))
        .map(|rectangle| rectangle.area())
        .sum();

    if area >= full.area() * MOST {
        vec![full]
    } else if damage.len() > MANY {
        damage
            .into_iter()
            .reduce(|all, rectangle| all.union(&rectangle))
            .into_iter()
            .collect()
    } else {
        damage
    }
}

impl std::fmt::Debug for Shot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shot")
            .field("size", &self.size)
            .field("layers", &self.layers.len())
            .finish_non_exhaustive()
    }
}

/// The frame's pixels as RGBA. Only what changed since the renderer's last screenshot of
/// the same size and background is drawn again, as a window's frame does.
pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();
    let full = Rectangle::with_size(viewport.logical_size());

    let last = renderer.shot.take().filter(|shot| {
        shot.size == size
            && shot.scale_factor == viewport.scale_factor()
            && shot.background == background_color
    });
    renderer.measure(viewport.scale_factor());
    let damage = match &last {
        Some(last) => damage::diff(
            &last.layers,
            renderer.layers(),
            |layer| layer.drawn_area().into_iter().collect(),
            Layer::damage,
        ),
        None => vec![full],
    };
    let mut shot = match last {
        Some(last) => last,
        None => Shot {
            size,
            scale_factor: viewport.scale_factor(),
            background: background_color,
            layers: Vec::new(),
            pixels: vec![0; size.width as usize * size.height as usize],
            clip_mask: tiny_skia::Mask::new(size.width, size.height).expect("Create clip mask"),
        },
    };

    if !damage.is_empty() {
        shot.layers = renderer.layers().to_vec();
        let damage = drawn_as(damage::group(damage, full), full);
        let damage = crate::with_glass(renderer.layers(), damage);
        renderer.draw(
            &mut tiny_skia::PixmapMut::from_bytes(
                bytemuck::cast_slice_mut(&mut shot.pixels),
                size.width,
                size.height,
            )
            .expect("Create offscreen pixel map"),
            &mut shot.clip_mask,
            viewport,
            &damage,
            background_color,
        );
    }

    let rgba = shot.pixels.iter().fold(
        Vec::with_capacity(shot.pixels.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    );
    renderer.shot = Some(shot);
    rgba
}

#[cfg(test)]
mod tests {
    use crate::Renderer;
    use crate::core::renderer::Quad;
    use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size, border};
    use crate::graphics::Viewport;

    fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle::new([x, y].into(), Size::new(width, height))
    }

    #[test]
    fn damage_is_drawn_as_whatever_costs_least() {
        let full = rectangle(0.0, 0.0, 100.0, 100.0);

        // One rectangle is cheaper than the frame however much of it it covers.
        let most = vec![rectangle(0.0, 0.0, 95.0, 95.0)];
        assert_eq!(super::drawn_as(most.clone(), full), most);

        // Several covering most of the frame cost more than drawing all of it.
        let halves = vec![
            rectangle(0.0, 0.0, 100.0, 40.0),
            rectangle(0.0, 55.0, 100.0, 40.0),
        ];
        assert_eq!(super::drawn_as(halves, full), vec![full]);

        // Several small ones stay apart; many are drawn as the one around them.
        let two = vec![
            rectangle(0.0, 0.0, 10.0, 10.0),
            rectangle(80.0, 80.0, 10.0, 10.0),
        ];
        assert_eq!(super::drawn_as(two.clone(), full), two);
        let many = (0..6)
            .map(|i| rectangle(i as f32 * 10.0, 0.0, 5.0, 5.0))
            .collect();
        assert_eq!(
            super::drawn_as(many, full),
            vec![rectangle(0.0, 0.0, 55.0, 5.0)]
        );
    }

    /// `present` hands Wayland these words as ARGB8888, which it reads as premultiplied.
    #[test]
    fn presented_words_are_premultiplied_argb() {
        const SIZE: u32 = 40;
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
        renderer.reset(bounds);
        renderer.fill_quad(
            Quad {
                bounds,
                border: border::rounded(12.0),
                ..Quad::default()
            },
            Color::from_rgba(1.0, 0.0, 0.0, 0.5),
        );
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new([15.0, 15.0].into(), Size::new(10.0, 10.0)),
                ..Quad::default()
            },
            Color::from_rgb(0.0, 0.0, 1.0),
        );

        let mut words = vec![0xDEAD_BEEF_u32; (SIZE * SIZE) as usize];
        let mut pixels =
            tiny_skia::PixmapMut::from_bytes(bytemuck::cast_slice_mut(&mut words), SIZE, SIZE)
                .expect("Create pixel map");
        renderer.draw(
            &mut pixels,
            &mut tiny_skia::Mask::new(SIZE, SIZE).expect("Create clip mask"),
            &Viewport::with_physical_size(Size::new(SIZE, SIZE), 1.0),
            &[bounds],
            Color::TRANSPARENT,
        );
        let at = |x: u32, y: u32| words[(y * SIZE + x) as usize];

        // Outside the rounded corner: cleared to transparent, not black.
        assert_eq!(at(0, 0), 0x0000_0000);
        // Opaque blue on top.
        assert_eq!(at(20, 20), 0xFF00_00FF);
        // Half-transparent red, with red already multiplied by alpha.
        let red = at(5, 20);
        let (a, r, g, b) = (red >> 24, (red >> 16) & 0xFF, (red >> 8) & 0xFF, red & 0xFF);
        assert!((127..=128).contains(&a), "alpha {a}");
        assert_eq!((r, g, b), (a, 0, 0), "{red:#010x}");
    }
}
