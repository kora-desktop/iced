//! The filters of a group (see [`crate::graphics::filter`]).
use crate::core::{Color, Rectangle, Size, Vector};
use crate::graphics::filter::{self, ColorMatrix, Step};

/// Runs `steps` on the top left corner of a pixmap, around whose `content`
/// a sharp shadow is cut (see [`filter::shadow_box`]).
pub fn apply(
    pixmap: &mut tiny_skia::Pixmap,
    size: Size<u32>,
    steps: &[Step],
    scale_factor: f32,
    content: Option<Rectangle>,
) {
    let width = size.width.min(pixmap.width()) as usize;
    let height = size.height.min(pixmap.height()) as usize;
    let stride = pixmap.width() as usize;
    if steps.is_empty() || width == 0 || height == 0 {
        return;
    }

    let mut pixels: Vec<[f32; 4]> = Vec::with_capacity(width * height);
    for row in pixmap.data().chunks_exact(stride * 4).take(height) {
        let row = row[..width * 4].chunks_exact(4);
        pixels.extend(row.map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]].map(f32::from)));
    }

    for step in steps {
        match *step {
            Step::Color(matrix) => pixels
                .iter_mut()
                .for_each(|pixel| *pixel = recolor(*pixel, &matrix)),
            Step::Blur(sigma) => blur(&mut pixels, width, sigma * scale_factor),
            Step::Shadow {
                color,
                offset,
                sigma,
            } => {
                let offset = offset * scale_factor;
                match filter::shadow_box(offset, sigma, content) {
                    Some(within) => sharp_shadow(&mut pixels, width, color, offset, within),
                    None => shadow(
                        &mut pixels,
                        width,
                        color,
                        filter::shadow_offset(offset, sigma),
                        sigma * scale_factor,
                    ),
                }
            }
        }
    }

    for (row, pixels) in pixmap
        .data_mut()
        .chunks_exact_mut(stride * 4)
        .zip(pixels.chunks_exact(width))
    {
        for (out, pixel) in row.chunks_exact_mut(4).zip(pixels) {
            let alpha = round(pixel[3]);
            for (out, value) in out.iter_mut().zip(pixel) {
                *out = round(*value).min(alpha) as u8;
            }
        }
    }
}

/// `value.round()` for a colour's small values, without a call for each.
pub fn round(value: f32) -> f32 {
    let whole = value as i32 as f32;
    let rest = value - whole;

    whole + f32::from(rest >= 0.5) - f32::from(rest <= -0.5)
}

/// The pixels are premultiplied, with blue first.
fn recolor([b, g, r, a]: [f32; 4], matrix: &ColorMatrix) -> [f32; 4] {
    if a <= 0.0 {
        return [0.0; 4];
    }
    let [r, g, b, a] = matrix.apply([r / a, g / a, b / a, a / 255.0]);
    let a = a * 255.0;

    [b * a, g * a, r * a, a]
}

/// Draws what `pixels` would cast under them.
fn shadow(pixels: &mut [[f32; 4]], width: usize, color: Color, offset: Vector, sigma: f32) {
    let mut cast: Vec<[f32; 4]> = pixels.iter().map(|pixel| [pixel[3]; 4]).collect();
    blur(&mut cast, width, sigma);

    let height = (pixels.len() / width) as i32;
    let (left, top) = (offset.x.floor(), offset.y.floor());
    let (right, bottom) = (offset.x - left, offset.y - top);
    let (left, top) = (left as i32, top as i32);
    let alpha = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= width as i32 || y >= height {
            return 0.0;
        }
        cast[y as usize * width + x as usize][0]
    };
    let color = [
        color.b * color.a,
        color.g * color.a,
        color.r * color.a,
        color.a,
    ];

    for (index, pixel) in pixels.iter_mut().enumerate() {
        let x = (index % width) as i32 - left;
        let y = (index / width) as i32 - top;
        let under = (alpha(x, y) * (1.0 - right) + alpha(x - 1, y) * right) * (1.0 - bottom)
            + (alpha(x, y - 1) * (1.0 - right) + alpha(x - 1, y - 1) * right) * bottom;
        let keep = 1.0 - pixel[3] / 255.0;

        for (value, color) in pixel.iter_mut().zip(color) {
            *value += under * color * keep;
        }
    }
}

/// Draws the sharp shadow of the pixels `within`, moved part of a pixel: on
/// whole pixels, resampled inside (see [`filter::shadow_box`]).
fn sharp_shadow(
    pixels: &mut [[f32; 4]],
    width: usize,
    color: Color,
    offset: Vector,
    within: Rectangle,
) {
    let height = pixels.len() / width;
    let whole = filter::shadow_offset(offset, 0.0);
    let (left, top) = (within.x, within.y);
    let (right, bottom) = (within.x + within.width, within.y + within.height);
    let alpha = |x: f32, y: f32| {
        let (x, y) = (
            x.clamp(0.0, width as f32 - 1.0),
            y.clamp(0.0, height as f32 - 1.0),
        );
        pixels[y as usize * width + x as usize][3]
    };
    // Bilinear between pixel centres, held at the edge pixels of the box.
    let sample = |x: f32, y: f32| {
        let x = x.clamp(left + 0.5, right - 0.5) - 0.5;
        let y = y.clamp(top + 0.5, bottom - 0.5) - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let x1 = (x0 + 1.0).min(right - 1.0);
        let y1 = (y0 + 1.0).min(bottom - 1.0);
        (alpha(x0, y0) * (1.0 - fx) + alpha(x1, y0) * fx) * (1.0 - fy)
            + (alpha(x0, y1) * (1.0 - fx) + alpha(x1, y1) * fx) * fy
    };
    let color = [
        color.b * color.a,
        color.g * color.a,
        color.r * color.a,
        color.a,
    ];

    let cast: Vec<f32> = (0..pixels.len())
        .map(|index| {
            let (x, y) = ((index % width) as f32, (index / width) as f32);
            let (from_x, from_y) = (x - whole.x, y - whole.y);
            if from_x < left || from_x >= right || from_y < top || from_y >= bottom {
                return 0.0;
            }
            sample(x + 0.5 - offset.x, y + 0.5 - offset.y)
        })
        .collect();

    for (pixel, under) in pixels.iter_mut().zip(cast) {
        let keep = 1.0 - pixel[3] / 255.0;
        for (value, color) in pixel.iter_mut().zip(color) {
            *value += under * color * keep;
        }
    }
}

/// Blurs by a Gaussian, with nothing around the pixels.
fn blur(pixels: &mut [[f32; 4]], width: usize, sigma: f32) {
    if sigma < 0.05 {
        return;
    }
    let height = pixels.len() / width;
    let spread = (3.0 * sigma).ceil() as usize + 4;
    let mut line = Vec::new();
    let mut out = Vec::new();

    let mut each = |pixels: &mut [[f32; 4]]| {
        let drawn = |pixel: &[f32; 4]| pixel[3] != 0.0;
        let Some((first, last)) = pixels
            .iter()
            .position(drawn)
            .zip(pixels.iter().rposition(drawn))
        else {
            return;
        };
        // Nothing spreads further, so the rest of the line stays clear.
        let first = first.saturating_sub(spread);
        let last = (last + spread).min(pixels.len() - 1);

        line.clear();
        line.extend_from_slice(&pixels[first..=last]);
        blur_line(&mut line, &mut out, sigma);
        pixels[first..=last].copy_from_slice(&line);
    };

    for y in 0..height {
        each(&mut pixels[y * width..][..width]);
    }
    // Lines of memory, where one column after another would miss the cache at each pixel.
    let mut turned = vec![[0.0; 4]; pixels.len()];
    turn(pixels, &mut turned, width);
    for x in 0..width {
        each(&mut turned[x * height..][..height]);
    }
    turn(&turned, pixels, height);
}

/// Writes the columns of a picture `width` wide as the rows of `to`.
fn turn(from: &[[f32; 4]], to: &mut [[f32; 4]], width: usize) {
    const BLOCK: usize = 16;
    let height = from.len() / width;

    for top in (0..height).step_by(BLOCK) {
        for left in (0..width).step_by(BLOCK) {
            for y in top..(top + BLOCK).min(height) {
                for x in left..(left + BLOCK).min(width) {
                    to[x * height + y] = from[y * width + x];
                }
            }
        }
    }
}

fn blur_line(line: &mut Vec<[f32; 4]>, out: &mut Vec<[f32; 4]>, sigma: f32) {
    // A box is too coarse for a small blur, and a kernel too slow for a large one.
    if sigma < 2.0 {
        let reach = (3.0 * sigma).ceil() as i32;
        let weight = |i: i32| (-0.5 * (i as f32 / sigma).powi(2)).exp();
        let total: f32 = (-reach..=reach).map(weight).sum();
        let weights: Vec<f32> = (-reach..=reach).map(|i| weight(i) / total).collect();
        let reach = reach as usize;

        out.clear();
        out.extend((0..line.len()).map(|at| {
            let mut sum = [0.0; 4];
            let first = at.saturating_sub(reach);
            let last = (at + reach).min(line.len() - 1);
            for (pixel, weight) in line[first..=last]
                .iter()
                .zip(&weights[first + reach - at..])
            {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += value * weight;
                }
            }
            sum
        }));
        std::mem::swap(line, out);
        return;
    }

    // Three boxes, with a part of a pixel at each end so that they have the
    // Gaussian's variance.
    let variance = sigma * sigma / 3.0;
    let reach = (0.5 * (12.0 * variance + 1.0).sqrt() - 0.5).floor();
    let end = (2.0 * reach + 1.0) * (reach * (reach + 1.0) - 3.0 * variance)
        / (6.0 * (variance - (reach + 1.0) * (reach + 1.0)));
    let length = 2.0 * reach + 1.0 + 2.0 * end;
    let reach = reach as usize;
    let (end, length) = (f64::from(end), f64::from(length));

    let mut padded: Vec<[f64; 4]> = Vec::with_capacity(line.len() + 2 * reach + 2);
    for _ in 0..3 {
        // Clear for as far as a box reaches past either end.
        padded.clear();
        padded.resize(reach + 1, [0.0; 4]);
        padded.extend(line.iter().map(|pixel| pixel.map(f64::from)));
        padded.resize(line.len() + 2 * reach + 2, [0.0; 4]);

        let mut sum = [0.0_f64; 4];
        for pixel in &padded[reach + 1..=2 * reach + 1] {
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum += value;
            }
        }

        let before = &padded[..line.len()];
        let last = &padded[1..];
        let after = &padded[2 * reach + 2..];
        for (((color, before), last), after) in line.iter_mut().zip(before).zip(last).zip(after) {
            for c in 0..4 {
                let ends = (before[c] + after[c]) * end;
                color[c] = ((sum[c] + ends) / length) as f32;
                sum[c] += after[c] - last[c];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_the_library() {
        for step in 0..=255 * 512 {
            let value = step as f32 / 512.0;
            for value in [value, value.next_up(), value.next_down(), -value / 64.0] {
                assert!(round(value) == value.round(), "{value}");
            }
        }
    }

    #[test]
    fn a_turned_picture_turns_back() {
        let picture: Vec<[f32; 4]> = (0..35 * 18).map(|i| [i as f32; 4]).collect();
        let (mut turned, mut back) = (picture.clone(), picture.clone());
        turn(&picture, &mut turned, 35);
        assert_eq!(turned[18], picture[1]);
        turn(&turned, &mut back, 18);
        assert_eq!(back, picture);
    }

    #[test]
    fn a_blur_spreads_as_far_as_its_sigma_says() {
        for sigma in [0.7, 1.9, 2.1, 6.0, 25.0] {
            let mut line = vec![[0.0; 4]; 401];
            line[200] = [1000.0; 4];
            blur_line(&mut line, &mut Vec::new(), sigma);

            let total: f32 = line.iter().map(|pixel| pixel[0]).sum();
            assert!((total - 1000.0).abs() < 1.0, "{sigma}: {total}");
            let variance: f32 = line
                .iter()
                .enumerate()
                .map(|(i, pixel)| pixel[0] / total * (i as f32 - 200.0).powi(2))
                .sum();
            let spread = variance.sqrt();
            assert!((spread / sigma - 1.0).abs() < 0.02, "{sigma}: {spread}");
        }
    }
}
