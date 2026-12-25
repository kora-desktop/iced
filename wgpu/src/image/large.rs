//! Which large images to keep on the device, by the clock: many megabytes each, they are not
//! left there until something else is uploaded.
use crate::core::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use std::hash::Hash;

/// How long a large image is kept after the last frame that drew it.
pub const LINGER: Duration = Duration::from_secs(2);

/// The longest one is kept that keeps coming back.
const LONGEST: Duration = Duration::from_secs(60);

/// The bytes of the textures that idle large images may hold together.
const MOST_IDLE: u64 = 256 << 20;

/// How much later than the first of them is due the idle images are looked at,
/// so that those of a film go in a few steps rather than one by one.
pub const TOGETHER: Duration = Duration::from_millis(250);

/// The large images of a cache, which go once they were idle for a while.
///
/// One that comes back soon after it went, as in a slideshow, is kept longer
/// the next time, so that it is not uploaded again each time around. That
/// holds while a round is shorter than [`LONGEST`] and its images are smaller
/// than [`MOST_IDLE`] together: a program that loops through more allocates
/// the next image before it shows it.
#[derive(Debug)]
pub struct Timed<K> {
    images: FxHashMap<K, Large>,
    frame: u64,
}

#[derive(Debug)]
struct Large {
    bytes: u64,
    linger: Duration,
    state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Used in this frame.
    Used(u64),
    /// Not since then, or landed then.
    Idle(Instant),
    /// Dropped, and last used then.
    Gone(Instant),
}

impl<K> Default for Timed<K> {
    fn default() -> Self {
        Self {
            images: FxHashMap::default(),
            frame: 0,
        }
    }
}

impl<K: Hash + Eq + Copy> Timed<K> {
    /// Records that `key` landed in a texture of `bytes`. It is idle until a
    /// frame uses it: what asked for it may be gone.
    pub fn landed(&mut self, key: K, bytes: u64, now: Instant) {
        let (linger, state) = match self.images.get(&key) {
            Some(Large {
                state: State::Gone(used),
                ..
            }) => (
                (now.saturating_duration_since(*used) * 2).clamp(LINGER, LONGEST),
                State::Idle(now),
            ),
            // A finer copy of it.
            Some(large) => (large.linger, large.state),
            None => (LINGER, State::Idle(now)),
        };

        let _ = self.images.insert(
            key,
            Large {
                bytes,
                linger,
                state,
            },
        );
    }

    /// Records that `key` was used, if it is a large image.
    pub fn touch(&mut self, key: &K) {
        if let Some(large) = self.images.get_mut(key)
            && !matches!(large.state, State::Gone(_))
        {
            large.state = State::Used(self.frame);
        }
    }

    /// Records that `key` was dropped.
    pub fn dropped(&mut self, key: &K, now: Instant) {
        if let Some(large) = self.images.get_mut(key) {
            large.state = match large.state {
                State::Used(_) => State::Gone(now),
                State::Idle(used) | State::Gone(used) => State::Gone(used),
            };
        }
    }

    /// Ends a frame: what it did not use is idle from `now` on, but for what `is_held`.
    pub fn end_frame(&mut self, now: Instant, is_held: impl Fn(&K) -> bool) {
        for (key, large) in &mut self.images {
            match large.state {
                State::Used(frame) if frame < self.frame && !is_held(key) => {
                    large.state = State::Idle(now);
                }
                State::Idle(_) if is_held(key) => large.state = State::Used(self.frame),
                _ => {}
            }
        }

        self.frame += 1;
    }

    /// The images whose time is up, and the longest idle of the others where they take too much
    /// together: never the last used, however large. The caller drops them.
    pub fn expired(&mut self, now: Instant) -> Vec<K> {
        self.images.retain(|_, large| match large.state {
            State::Gone(used) => now.saturating_duration_since(used) < LONGEST,
            _ => true,
        });

        let mut idle: Vec<_> = self
            .images
            .iter()
            .filter_map(|(key, large)| match large.state {
                State::Idle(used) => Some((used, *key, large.bytes, large.linger)),
                _ => None,
            })
            .collect();
        // The last used first.
        idle.sort_by_key(|(used, ..)| std::cmp::Reverse(*used));

        let mut held = 0;

        idle.into_iter()
            .enumerate()
            .filter_map(|(at, (used, key, bytes, linger))| {
                held += bytes;
                let is_too_much = at > 0 && held > MOST_IDLE;

                (is_too_much || now.saturating_duration_since(used) >= linger).then_some(key)
            })
            .collect()
    }

    /// Every idle image, for when memory ran out.
    pub fn idle(&self) -> Vec<K> {
        self.images
            .iter()
            .filter(|(_, large)| matches!(large.state, State::Idle(_)))
            .map(|(key, _)| *key)
            .collect()
    }

    /// When the next one's time is up.
    pub fn next(&self) -> Option<Instant> {
        self.images
            .values()
            .filter_map(|large| match large.state {
                State::Idle(used) => Some(used + large.linger),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn seconds(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    /// Ends a frame that used `used`, and drops what is due.
    fn frame(images: &mut Timed<u32>, now: Instant, used: &[u32]) -> Vec<u32> {
        for key in used {
            images.touch(key);
        }
        images.end_frame(now, |_| false);

        drop_due(images, now)
    }

    fn drop_due(images: &mut Timed<u32>, now: Instant) -> Vec<u32> {
        let mut due = images.expired(now);
        for key in &due {
            images.dropped(key, now);
        }
        due.sort_unstable();
        due
    }

    #[test]
    fn a_large_image_goes_once_it_was_idle_for_a_while() {
        let start = Instant::now();
        let mut images = Timed::default();
        images.landed(1, 19 * MB, start);

        // It stays for as long as the last frame shows it, however long ago that was.
        assert!(frame(&mut images, start, &[1]).is_empty());
        assert!(drop_due(&mut images, start + seconds(600.0)).is_empty());
        assert_eq!(images.next(), None);

        let left = start + seconds(600.0);
        assert!(frame(&mut images, left, &[]).is_empty());
        assert_eq!(images.next(), Some(left + LINGER));
        assert!(drop_due(&mut images, left + seconds(1.9)).is_empty());
        // Without another frame.
        assert_eq!(drop_due(&mut images, left + LINGER), [1]);
        assert_eq!(images.next(), None);
    }

    #[test]
    fn an_image_that_comes_back_in_time_starts_over() {
        let start = Instant::now();
        let mut images = Timed::default();
        images.landed(1, 19 * MB, start);

        for step in 0..100 {
            let now = start + seconds(step as f32 * 1.5);
            let used: &[u32] = if step % 2 == 0 { &[1] } else { &[] };
            assert!(frame(&mut images, now, used).is_empty(), "{step}");
        }
    }

    #[test]
    fn a_slideshow_uploads_each_image_twice_at_most() {
        let start = Instant::now();
        let mut images = Timed::default();
        let mut uploads = [0; 5];
        let mut on_device = [false; 5];

        // Five images, five seconds each, for five minutes.
        for second in 0..300 {
            let now = start + seconds(second as f32);
            let shown = second / 5 % 5;
            if !on_device[shown] {
                images.landed(shown as u32, 19 * MB, now);
                on_device[shown] = true;
                uploads[shown] += 1;
            }
            for gone in frame(&mut images, now, &[shown as u32]) {
                on_device[gone as usize] = false;
            }
        }
        assert_eq!(uploads, [2; 5]);

        // After it, all of them go.
        let end = start + seconds(300.0);
        let mut gone = frame(&mut images, end, &[]);
        gone.extend(drop_due(&mut images, end + LONGEST));
        gone.sort_unstable();
        assert_eq!(gone, [0, 1, 2, 3, 4]);
        let _ = drop_due(&mut images, end + LONGEST * 2);
        assert!(images.images.is_empty(), "what went is forgotten");
    }

    #[test]
    fn a_moving_image_holds_no_more_than_the_budget() {
        let start = Instant::now();
        let mut images = Timed::default();
        let mut gone = Vec::new();

        // Every frame is an image of its own.
        for n in 0..120u32 {
            let now = start + seconds(n as f32 / 60.0);
            images.landed(n, 32 * MB, now);
            gone.extend(frame(&mut images, now, &[n]));
        }

        let first: Vec<u32> = (0..gone.len() as u32).collect();
        assert_eq!(gone, first, "the oldest first");
        let held = (120 - gone.len()) as u64 * 32 * MB;
        assert!(held <= MOST_IDLE + 64 * MB, "{} MB", held / MB);
    }

    #[test]
    fn an_image_that_nobody_shows_when_it_lands_goes_too() {
        let start = Instant::now();
        let mut images = Timed::default();
        images.landed(1, 19 * MB, start);
        assert!(frame(&mut images, start, &[]).is_empty());
        assert_eq!(images.next(), Some(start + LINGER));
        assert_eq!(drop_due(&mut images, start + LINGER), [1]);

        // A finer copy of one on the screen does not end its use.
        images.landed(2, 19 * MB, start);
        assert!(frame(&mut images, start, &[2]).is_empty());
        images.landed(2, 76 * MB, start + seconds(5.0));
        assert_eq!(images.next(), None);
    }

    #[test]
    fn one_image_over_the_budget_has_its_time() {
        let start = Instant::now();
        let mut images = Timed::default();
        images.landed(1, 2 * MOST_IDLE, start);
        assert!(frame(&mut images, start, &[1]).is_empty());
        assert!(frame(&mut images, start, &[]).is_empty());
        assert_eq!(drop_due(&mut images, start + LINGER), [1]);
    }

    #[test]
    fn a_held_image_stays() {
        let start = Instant::now();
        let mut images = Timed::default();
        images.landed(1, 19 * MB, start);

        for step in 0..10 {
            let now = start + seconds(step as f32);
            images.end_frame(now, |_| true);
            assert!(drop_due(&mut images, now).is_empty());
        }
    }
}
