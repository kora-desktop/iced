//! What Firefox draws of each scene, saved by `firefox/capture.py`, and how
//! far each renderer may still be from it.
//!
//! The pictures are kept in the goldens store by the hash of their pixels;
//! `firefox/pull.sh` fetches them into icetron-golden's cache, where this
//! reads them. The test never touches the network.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/css/firefox");

/// Pixels off by more than this after a 3x3 box blur of both pictures count
/// as a difference in shape or position; smoothing alone stays below it.
const SHAPE: f32 = 16.0;

/// Firefox's picture of a scene at a scale, as 8-bit RGB.
pub fn picture(scene: &str, scale: f32) -> Result<Vec<u8>, String> {
    let golden = Path::new(DIR).join(format!("{scene}@{scale}.golden"));
    let line = std::fs::read_to_string(&golden)
        .map_err(|error| format!("{}: {error}", golden.display()))?;
    let hash = line
        .split_whitespace()
        .next()
        .and_then(|entry| entry.strip_prefix("rgba8-sha256:"))
        .ok_or_else(|| format!("{}: not a golden", golden.display()))?;
    let path = cache().join("rgba8-sha256").join(format!("{hash}.png"));
    let image = image::open(&path)
        .map_err(|error| {
            format!(
                "{}: {error}; fetch Firefox's pictures with renderer/tests/css/firefox/pull.sh",
                path.display()
            )
        })?
        .to_rgba8();

    let mut hasher = Sha256::new();
    hasher.update(b"icetron-golden rgba8\n");
    hasher.update(image.width().to_be_bytes());
    hasher.update(image.height().to_be_bytes());
    hasher.update(image.as_raw());
    let found: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if found != hash {
        return Err(format!("{}: its pixels are not {hash}", path.display()));
    }

    Ok(image
        .as_raw()
        .chunks(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect())
}

/// icetron-golden's cache: `$ICETRON_GOLDEN_CACHE`, else
/// `$XDG_CACHE_HOME/icetron-golden`, else `~/.cache/icetron-golden`.
fn cache() -> PathBuf {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    set("ICETRON_GOLDEN_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            set("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".cache")))
                .unwrap_or_default()
                .join("icetron-golden")
        })
}

/// How many pixels of `ours` (RGBA) differ from Firefox's (RGB) in shape or
/// position.
pub fn shape(ours: &[u8], firefox: &[u8], width: usize, height: usize) -> usize {
    let ours: Vec<f32> = ours
        .chunks(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .map(f32::from)
        .collect();
    let firefox: Vec<f32> = firefox.iter().copied().map(f32::from).collect();
    let (a, b) = (blur(&ours, width, height), blur(&firefox, width, height));

    a.chunks(3)
        .zip(b.chunks(3))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| (a - b).abs() > SHAPE))
        .count()
}

/// A 3x3 box blur, the edges repeated.
fn blur(pixels: &[f32], width: usize, height: usize) -> Vec<f32> {
    let at = |x: isize, y: isize, channel: usize| {
        let x = x.clamp(0, width as isize - 1) as usize;
        let y = y.clamp(0, height as isize - 1) as usize;
        pixels[(y * width + x) * 3 + channel]
    };
    let mut out = vec![0.0; pixels.len()];
    for y in 0..height as isize {
        for x in 0..width as isize {
            for channel in 0..3 {
                let mut sum = 0.0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        sum += at(x + dx, y + dy, channel);
                    }
                }
                out[(y as usize * width + x as usize) * 3 + channel] = sum / 9.0;
            }
        }
    }
    out
}

/// How many pixels each scene may still differ by, per renderer: one
/// `<scene>@<scale> <pixels>` per line.
pub fn allowed(renderer: &str) -> Vec<(String, usize)> {
    std::fs::read_to_string(allowed_path(renderer))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (capture, pixels) = line.split_once(' ')?;
            Some((capture.to_owned(), pixels.trim().parse().ok()?))
        })
        .collect()
}

pub fn allowed_path(renderer: &str) -> PathBuf {
    Path::new(DIR).join(format!("allowed-{renderer}.txt"))
}

/// The most a capture may drift from what it was allowed: a few pixels of
/// another machine's float rounding, never a moved edge.
pub fn slack(allowed: usize) -> usize {
    2 + allowed / 50
}
