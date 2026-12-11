//! How a group is blended with what is below it, as CSS's compositing
//! specification has it.
use crate::core::renderer::Blend;

/// Blends a premultiplied color onto a pixel. Both have blue first.
pub fn blend(target: &mut [u8], source: [f32; 4], mode: Blend) {
    let [sb, sg, sr, sa] = source.map(|value| value / 255.0);
    let [tb, tg, tr, ta] = [0, 1, 2, 3].map(|i| f32::from(target[i]) / 255.0);
    let source = [sr, sg, sb];
    let below = [tr, tg, tb];

    let alpha = if mode == Blend::PlusLighter {
        sa + ta
    } else {
        sa + ta * (1.0 - sa)
    };
    let color = if mode == Blend::PlusLighter {
        [0, 1, 2].map(|i| source[i] + below[i])
    } else {
        let mixed = if sa > 0.0 && ta > 0.0 {
            mix(
                below.map(|c| (c / ta).min(1.0)),
                source.map(|c| (c / sa).min(1.0)),
                mode,
            )
        } else {
            [0.0; 3]
        };
        [0, 1, 2].map(|i| source[i] * (1.0 - ta) + below[i] * (1.0 - sa) + sa * ta * mixed[i])
    };

    for (out, value) in target.iter_mut().zip([color[2], color[1], color[0], alpha]) {
        *out = (value * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Puts a premultiplied color onto a pixel by a Porter-Duff operation.
pub fn compose(target: &mut [u8], source: [f32; 4], mode: Blend) {
    let below = f32::from(target[3]) / 255.0;
    let above = source[3] / 255.0;
    let (keep_source, keep_below) = match mode {
        Blend::DestinationOut => (0.0, 1.0 - above),
        Blend::Xor => (1.0 - below, 1.0 - above),
        Blend::SourceAtop => (below, 1.0 - above),
        Blend::DestinationOver => (1.0 - below, 1.0),
        _ => (1.0, 1.0 - above),
    };
    for (out, value) in target.iter_mut().zip(source) {
        *out = (value * keep_source + f32::from(*out) * keep_below)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

fn mix(below: [f32; 3], above: [f32; 3], mode: Blend) -> [f32; 3] {
    match mode {
        Blend::Hue => with_luminosity(with_saturation(above, saturation(below)), luminosity(below)),
        Blend::Saturation => {
            with_luminosity(with_saturation(below, saturation(above)), luminosity(below))
        }
        Blend::Color => with_luminosity(above, luminosity(below)),
        Blend::Luminosity => with_luminosity(below, luminosity(above)),
        _ => [0, 1, 2].map(|i| channel(below[i], above[i], mode)),
    }
}

fn channel(b: f32, s: f32, mode: Blend) -> f32 {
    let screen = |b: f32, s: f32| b + s - b * s;
    let hard_light = |b: f32, s: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            screen(b, 2.0 * s - 1.0)
        }
    };

    match mode {
        Blend::Multiply => b * s,
        Blend::Screen => screen(b, s),
        Blend::Overlay => hard_light(s, b),
        Blend::Darken => b.min(s),
        Blend::Lighten => b.max(s),
        Blend::ColorDodge if b <= 0.0 => 0.0,
        Blend::ColorDodge if s >= 1.0 => 1.0,
        Blend::ColorDodge => (b / (1.0 - s)).min(1.0),
        Blend::ColorBurn if b >= 1.0 => 1.0,
        Blend::ColorBurn if s <= 0.0 => 0.0,
        Blend::ColorBurn => 1.0 - ((1.0 - b) / s).min(1.0),
        Blend::HardLight => hard_light(b, s),
        Blend::SoftLight if s <= 0.5 => b - (1.0 - 2.0 * s) * b * (1.0 - b),
        Blend::SoftLight => {
            let d = if b <= 0.25 {
                ((16.0 * b - 12.0) * b + 4.0) * b
            } else {
                b.sqrt()
            };
            b + (2.0 * s - 1.0) * (d - b)
        }
        Blend::Difference => (b - s).abs(),
        Blend::Exclusion => b + s - 2.0 * b * s,
        _ => s,
    }
}

fn luminosity([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn saturation([r, g, b]: [f32; 3]) -> f32 {
    r.max(g).max(b) - r.min(g).min(b)
}

fn with_luminosity(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let add = wanted - luminosity(color);
    let color = color.map(|c| c + add);
    let [r, g, b] = color;
    let (least, most) = (r.min(g).min(b), r.max(g).max(b));

    if least < 0.0 {
        color.map(|c| wanted + (c - wanted) * wanted / (wanted - least))
    } else if most > 1.0 {
        color.map(|c| wanted + (c - wanted) * (1.0 - wanted) / (most - wanted))
    } else {
        color
    }
}

fn with_saturation(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let [r, g, b] = color;
    let least = r.min(g).min(b);
    let range = saturation(color);
    if range <= 0.0 {
        return [0.0; 3];
    }
    color.map(|c| (c - least) * wanted / range)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [0, 0, 255, 255];
    const HALF_BLUE: [f32; 4] = [128.0, 0.0, 0.0, 128.0];

    fn put(below: [u8; 4], above: [f32; 4], mode: Blend) -> [u8; 4] {
        let mut pixel = below;
        compose(&mut pixel, above, mode);
        pixel
    }

    #[test]
    fn destination_out_clears_as_far_as_the_source_is_opaque() {
        assert_eq!(
            put(RED, [0.0, 0.0, 0.0, 255.0], Blend::DestinationOut),
            [0; 4]
        );
        assert_eq!(put(RED, HALF_BLUE, Blend::DestinationOut), [0, 0, 127, 127]);
        assert_eq!(put(RED, [0.0; 4], Blend::DestinationOut), RED);
    }

    #[test]
    fn xor_keeps_each_where_the_other_is_clear() {
        assert_eq!(put(RED, [255.0, 0.0, 0.0, 255.0], Blend::Xor), [0; 4]);
        assert_eq!(put([0; 4], HALF_BLUE, Blend::Xor), [128, 0, 0, 128]);
        assert_eq!(put(RED, HALF_BLUE, Blend::Xor), [0, 0, 127, 127]);
    }

    #[test]
    fn source_atop_and_destination_over_keep_the_coverage_below() {
        assert_eq!(put([0; 4], HALF_BLUE, Blend::SourceAtop), [0; 4]);
        assert_eq!(put(RED, HALF_BLUE, Blend::SourceAtop), [128, 0, 127, 255]);
        assert_eq!(put(RED, HALF_BLUE, Blend::DestinationOver), RED);
        assert_eq!(
            put([0; 4], HALF_BLUE, Blend::DestinationOver),
            [128, 0, 0, 128]
        );
    }
}
