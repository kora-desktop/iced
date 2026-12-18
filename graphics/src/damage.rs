//! Compute the damage between frames.
use crate::core::{Point, Rectangle};

/// Diffs the damage regions given some previous and current primitives.
pub fn diff<T>(
    previous: &[T],
    current: &[T],
    bounds: impl Fn(&T) -> Vec<Rectangle>,
    diff: impl Fn(&T, &T) -> Vec<Rectangle>,
) -> Vec<Rectangle> {
    let damage = previous.iter().zip(current).flat_map(|(a, b)| diff(a, b));

    if previous.len() == current.len() {
        damage.collect()
    } else {
        let (smaller, bigger) = if previous.len() < current.len() {
            (previous, current)
        } else {
            (current, previous)
        };

        // Extend damage by the added/removed primitives
        damage
            .chain(bigger[smaller.len()..].iter().flat_map(bounds))
            .collect()
    }
}

/// Computes the damage regions given some previous and current primitives.
pub fn list<T>(
    previous: &[T],
    current: &[T],
    bounds: impl Fn(&T) -> Vec<Rectangle>,
    are_equal: impl Fn(&T, &T) -> bool,
) -> Vec<Rectangle> {
    let mut damage = Vec::new();

    changes(previous, current, are_equal, |item| {
        damage.extend(bounds(item));
    });

    damage
}

/// Calls `changed` with each item of `previous` and of `current` that the other does not draw,
/// in the same order among those both draw. An item that comes or goes is the only one changed.
pub fn changes<'a, T>(
    previous: &'a [T],
    current: &'a [T],
    are_equal: impl Fn(&T, &T) -> bool,
    mut changed: impl FnMut(&'a T),
) {
    /// How many items that came or went in one place are looked past, between the first and
    /// the last change.
    const AHEAD: usize = 4;

    let equal = |(a, b): &(&T, &T)| are_equal(a, b);

    let front = previous.iter().zip(current).take_while(equal).count();
    let (mut previous, mut current) = (&previous[front..], &current[front..]);

    let back = previous.iter().rev().zip(current.iter().rev());
    let back = back.take_while(equal).count();
    previous = &previous[..previous.len() - back];
    current = &current[..current.len() - back];

    while let ([a, before @ ..], [b, after @ ..]) = (previous, current) {
        if are_equal(a, b) {
            (previous, current) = (before, after);
            continue;
        }

        let gone = before.iter().take(AHEAD).position(|a| are_equal(a, b));
        let came = after.iter().take(AHEAD).position(|b| are_equal(a, b));

        match (gone, came) {
            (Some(gone), came) if came.is_none_or(|came| gone <= came) => {
                previous[..=gone].iter().for_each(&mut changed);
                previous = &previous[gone + 1..];
            }
            (_, Some(came)) => {
                current[..=came].iter().for_each(&mut changed);
                current = &current[came + 1..];
            }
            _ => {
                changed(a);
                changed(b);
                (previous, current) = (before, after);
            }
        }
    }

    previous.iter().chain(current).for_each(changed);
}

/// Groups the given damage regions that are close together inside the given
/// bounds.
pub fn group(mut damage: Vec<Rectangle>, bounds: Rectangle) -> Vec<Rectangle> {
    const AREA_THRESHOLD: f32 = 20_000.0;

    damage.sort_by(|a, b| {
        a.center()
            .distance(Point::ORIGIN)
            .total_cmp(&b.center().distance(Point::ORIGIN))
    });

    let mut output = Vec::new();
    let mut scaled = damage
        .into_iter()
        .filter_map(|region| region.intersection(&bounds));

    if let Some(mut current) = scaled.next() {
        for region in scaled {
            let union = current.union(&region);

            if union.area() - current.area() - region.area() <= AREA_THRESHOLD {
                current = union;
            } else {
                output.push(current);
                current = region;
            }
        }

        output.push(current);
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The items of `previous` and of `current` that changed.
    fn changed(previous: &str, current: &str) -> String {
        let (previous, current) = (previous.as_bytes(), current.as_bytes());
        let mut items = Vec::new();
        changes(previous, current, u8::eq, |item| items.push(*item));
        String::from_utf8(items).expect("items are letters")
    }

    #[test]
    fn an_item_that_comes_or_goes_changes_alone() {
        assert_eq!(changed("abcdefgh", "abcdefgh"), "");
        assert_eq!(changed("abcdefgh", "abcdXefgh"), "X");
        assert_eq!(changed("abcdXefgh", "abcdefgh"), "X");
        assert_eq!(changed("abcdefgh", "Xabcdefgh"), "X");
        assert_eq!(changed("abcdefgh", "abcdefghX"), "X");
        assert_eq!(changed("", "XY"), "XY");
        assert_eq!(changed("abcdefgh", "abcdUVWXYZefgh"), "UVWXYZ");
    }

    #[test]
    fn items_that_come_and_go_apart_change_alone() {
        // Beside one that changed in the same frame, before it and after it.
        assert_eq!(changed("abcdefgh", "ZbcdXefgh"), "aZX");
        assert_eq!(changed("abcdefgh", "abXcdefgZ"), "XhZ");
        // A highlight that jumps.
        assert_eq!(changed("aXbcdefgh", "abcdefXgh"), "XX");
    }

    /// Any wrong match would leave a change undrawn: what is left of both lists is the same.
    #[test]
    fn what_did_not_change_is_the_same_in_both() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };

        for _ in 0..20_000 {
            let mut list = |len| -> Vec<(u64, usize)> {
                (0..next(len))
                    .map(|index| (next(4), index as usize))
                    .collect()
            };
            let (previous, current) = (list(12), list(12));
            let mut items = Vec::new();
            changes(
                &previous,
                &current,
                |a, b| a.0 == b.0,
                |item| {
                    items.push(std::ptr::from_ref(item));
                },
            );
            let left = |list: &[(u64, usize)]| -> Vec<u64> {
                list.iter()
                    .filter(|item| !items.contains(&std::ptr::from_ref(*item)))
                    .map(|item| item.0)
                    .collect()
            };
            assert_eq!(left(&previous), left(&current), "{previous:?} {current:?}");
        }
    }
}
