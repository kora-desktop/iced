use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::window::layer;
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    /// `None` when it draws into a [`layer::Layer`] while the GPU starts.
    context: Option<softbuffer::Context<Box<dyn compositor::Display>>>,
    settings: Settings,
}

pub struct Surface {
    target: Target,
    clip_mask: tiny_skia::Mask,
    frames: VecDeque<Frame>,
    max_age: u8,
}

enum Target {
    Window(softbuffer::Surface<Box<dyn compositor::Display>, Box<dyn compositor::Window>>),
    /// The frame stays in `pixels`, so only what changed draws again.
    Layer {
        layer: Option<layer::Layer>,
        pixels: Vec<u32>,
    },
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

    fn cpu_first_frame(settings: graphics::Settings) -> Option<Self> {
        layer::SUPPORTED.then(|| Compositor {
            context: None,
            settings: settings.into(),
        })
    }

    fn create_renderer(&self) -> Self::Renderer {
        // Images load in the background on the GPU's first frames, so these leave them out
        // too rather than decode them in the way.
        if self.context.is_none() {
            return Renderer::for_layout(
                self.settings.default_font,
                self.settings.default_text_size,
            );
        }

        Renderer::new(self.settings.default_font, self.settings.default_text_size)
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let Some(context) = &self.context else {
            let layer = layer::Layer::new(&window);
            if layer.is_none() {
                log::warn!("No layer for the CPU first frame; the GPU draws the first one");
            }

            return Surface {
                target: Target::Layer {
                    layer,
                    pixels: Vec::new(),
                },
                clip_mask: tiny_skia::Mask::new(width.max(1), height.max(1))
                    .expect("Create clip mask"),
                frames: VecDeque::new(),
                max_age: 0,
            };
        };

        let mut window = softbuffer::Surface::new(context, Box::new(window.clone()) as _)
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
            target: Target::Window(window),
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
        if let Target::Window(window) = &mut surface.target {
            window
                .resize(
                    NonZeroU32::new(width).expect("Non-zero width"),
                    NonZeroU32::new(height).expect("Non-zero height"),
                )
                .expect("Resize surface");
        }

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

    Compositor {
        context: Some(context),
        settings,
    }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let Surface {
        target,
        clip_mask,
        frames,
        max_age,
    } = surface;

    match target {
        Target::Window(window) => {
            let acquire_start = std::time::Instant::now();
            let mut buffer = window
                .buffer_mut()
                .map_err(|_| compositor::SurfaceError::Lost)?;
            crate::graphics::frame_stats::set(0, acquire_start.elapsed());
            let record_start = std::time::Instant::now();

            let age = buffer.age();
            draw(
                renderer,
                &mut buffer,
                age,
                clip_mask,
                frames,
                max_age,
                viewport,
                background,
            );

            crate::graphics::frame_stats::set(1, record_start.elapsed());
            on_pre_present();
            let swap_start = std::time::Instant::now();
            let presented = buffer.present().map_err(|_| compositor::SurfaceError::Lost);
            crate::graphics::frame_stats::set(2, swap_start.elapsed());
            presented
        }
        Target::Layer { layer, pixels } => {
            let size = viewport.physical_size();
            let length = size.width as usize * size.height as usize;

            if pixels.len() != length {
                pixels.clear();
                pixels.resize(length, 0);
                frames.clear();
            }

            let age = u8::from(!frames.is_empty());
            draw(
                renderer, pixels, age, clip_mask, frames, max_age, viewport, background,
            );

            on_pre_present();
            if let Some(layer) = layer {
                layer.present(pixels, size.width, size.height);
            }
            Ok(())
        }
    }
}

/// Draws what changed since the frame `age` frames back into `buffer`.
#[allow(clippy::too_many_arguments)]
fn draw(
    renderer: &mut Renderer,
    buffer: &mut [u32],
    age: u8,
    clip_mask: &mut tiny_skia::Mask,
    frames: &mut VecDeque<Frame>,
    max_age: &mut u8,
    viewport: &Viewport,
    background: Color,
) {
    let physical_size = viewport.physical_size();

    let last_frame = {
        *max_age = (*max_age).max(age);
        frames.truncate(*max_age as usize);

        if age > 0 {
            frames.get(age as usize - 1)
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
                    |layer| vec![layer.bounds],
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        if let Some(last_frame) = last_frame {
            frames.push_front(last_frame.clone());
        }
    } else {
        frames.push_front(Frame {
            background,
            layers: renderer.layers().to_vec(),
        });

        let damage = damage::group(damage, Rectangle::with_size(viewport.logical_size()));

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        renderer.draw(&mut pixels, clip_mask, viewport, &damage, background);
    }
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> = vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height).expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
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
    )
}

#[cfg(test)]
mod tests {
    use crate::Renderer;
    use crate::core::renderer::Quad;
    use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size, border};
    use crate::graphics::Viewport;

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
