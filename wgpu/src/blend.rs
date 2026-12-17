//! The blend state the pipelines draw with.

/// Premultiplied "over", with the alpha written as `src * (1 - dst) + dst`, which equals
/// `src + dst * (1 - src)`, so every pixel reads the one under it.
///
/// RADV on AMD's RDNA 3.5 GPUs sometimes drops the writes of pixels whose result does not
/// depend on the target, such as opaque ones, when pixels near them in the same draw do: an
/// anti-aliased edge then shows a few pixels of what was under it for a frame.
pub const OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// [`OVER`] for colours that are not premultiplied.
pub const STRAIGHT_OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: OVER.alpha,
};

/// Destination-out: what is under is kept by `1 - src` alpha. The alpha is written as
/// `dst - src * dst` so that, as in [`OVER`], every pixel reads the one under it.
pub const ERASE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::DstAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::ReverseSubtract,
    },
};

/// Destination-in: what is under is kept by `src` alpha, with the alpha written as
/// `src * dst` so that, as in [`OVER`], every pixel reads the one under it.
pub const MASK: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::DstAlpha,
        dst_factor: wgpu::BlendFactor::Zero,
        operation: wgpu::BlendOperation::Add,
    },
};

#[cfg(test)]
mod tests {
    use crate::Renderer;
    use crate::core::renderer::{Headless, Quad};
    use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size};
    use crate::graphics::Viewport;

    /// Rows half a pixel off the grid, drawn again and again, keep every pixel: their
    /// anti-aliased edges sit next to opaque pixels in the same draws.
    #[test]
    #[ignore = "draws on a GPU"]
    fn rows_drawn_again_keep_every_pixel() {
        let size = Size::new(360, 640);
        let viewport = Viewport::with_physical_size(size, 1.0);
        let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            None,
        ))
        .expect("a GPU adapter");
        let mut first: Option<Vec<u8>> = None;

        for frame in 0..1000 {
            renderer.reset(Rectangle::with_size(viewport.logical_size()));
            for row in 0..50 {
                let hue = (row * 37 % 100) as f32 / 100.0;
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            [hue * 90.0, row as f32 * 13.0 - 3.5].into(),
                            Size::new(200.0, 9.0),
                        ),
                        ..Quad::default()
                    },
                    Color::from_rgb(hue, 1.0 - hue, 0.3),
                );
            }
            let pixels = renderer.screenshot(&viewport, Color::WHITE);

            let Some(first) = &first else {
                first = Some(pixels);
                continue;
            };
            let off = pixels
                .chunks(4)
                .zip(first.chunks(4))
                .position(|(a, b)| a != b);
            assert_eq!(
                off.map(|i| (i % size.width as usize, i / size.width as usize)),
                None,
                "frame {frame} differs from the first at this pixel"
            );
        }
    }
}
