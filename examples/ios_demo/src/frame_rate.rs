//! Redraws without pause and logs how many frames came in a few seconds, so a
//! test can compare it with the screen's maximum rate.
use iced::widget::{center, text};
use iced::window;
use iced::{Element, Subscription, Theme};

use std::time::{Duration, Instant};

/// How long to redraw before counting, so the launch does not skew the count.
const WARM_UP: Duration = Duration::from_secs(3);
const MEASURE: Duration = Duration::from_secs(3);

pub fn run(log: fn(&str)) -> iced::Result {
    iced::application(move || Meter::new(log), Meter::update, Meter::view)
        .subscription(Meter::subscription)
        .theme(Theme::Dark)
        .run()
}

struct Meter {
    log: fn(&str),
    first: Option<Instant>,
    frames: Vec<Instant>,
    done: bool,
}

impl Meter {
    fn new(log: fn(&str)) -> Self {
        Self {
            log,
            first: None,
            frames: Vec::new(),
            done: false,
        }
    }

    fn update(&mut self, at: Instant) {
        let first = *self.first.get_or_insert(at);
        if at < first + WARM_UP {
            return;
        }
        self.frames.push(at);
        if at - self.frames[0] >= MEASURE {
            self.report();
        }
    }

    /// Logs the frames of the window just counted and stops redrawing.
    fn report(&mut self) {
        let mut intervals: Vec<f64> = self
            .frames
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
            .collect();
        intervals.sort_by(f64::total_cmp);
        let seconds = (self.frames[self.frames.len() - 1] - self.frames[0]).as_secs_f64();
        let median = intervals[intervals.len() / 2];
        let longest = intervals[intervals.len() - 1];

        (self.log)(&format!(
            "frame rate: {} frames in {seconds:.3} s, interval median {median:.2} ms, longest {longest:.2} ms",
            intervals.len()
        ));
        self.done = true;
    }

    fn view(&self) -> Element<'_, Instant> {
        let label = if self.done {
            "done".to_owned()
        } else {
            format!("{} frames", self.frames.len())
        };

        center(text(label).size(32)).into()
    }

    fn subscription(&self) -> Subscription<Instant> {
        if self.done {
            Subscription::none()
        } else {
            window::frames()
        }
    }
}
