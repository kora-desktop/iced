//! Render pipelines, built one at a time where the driver's compiler is not trusted with two.
//!
//! Vulkan lets threads build pipelines at once, but Qualcomm's compiler crashed on a corrupted
//! heap while several of ours did. On GL, each thread compiles on a context of its own.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

/// The turns of this process: its devices share one compiler. Tests always take them.
static TURNS: Turns = Turns::new(cfg!(test));

thread_local! {
    /// Whether this thread has the turn, so a build inside another waits for nothing.
    static BUILDING: Cell<bool> = const { Cell::new(false) };
}

/// Decides how pipelines are built from the driver behind `adapter`.
pub fn watch(adapter: &wgpu::AdapterInfo) {
    if takes_turns(adapter.backend, cfg!(target_os = "android")) {
        TURNS.on.store(true, Ordering::Relaxed);
    }
}

/// Whether pipelines are built one at a time, so more threads would only wait.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn in_turn() -> bool {
    TURNS.on.load(Ordering::Relaxed)
}

/// Runs `build`, which may build pipelines in code that is not ours, when it is its turn.
pub fn alone<T>(build: impl FnOnce() -> T) -> T {
    TURNS.take(build)
}

/// Builds a pipeline when it is its turn. Every pipeline of this crate is built with it.
pub trait InTurn {
    fn build_pipeline_in_turn(
        &self,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline;
}

impl InTurn for wgpu::Device {
    fn build_pipeline_in_turn(
        &self,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        alone(|| self.create_render_pipeline(descriptor))
    }
}

/// Only a phone's Vulkan: building there at once never proved safe nor faster.
fn takes_turns(backend: wgpu::Backend, phone: bool) -> bool {
    phone && backend == wgpu::Backend::Vulkan
}

/// A lock that serves threads in the order they came: a thread that builds many pipelines in a
/// row would otherwise take a plain mutex again before the thread that draws wakes up.
struct Turns {
    on: AtomicBool,
    /// The next ticket to hand out, and the one being served.
    tickets: Mutex<(u64, u64)>,
    served: Condvar,
    #[cfg(test)]
    watched: tests::Watched,
}

impl Turns {
    const fn new(on: bool) -> Self {
        Self {
            on: AtomicBool::new(on),
            tickets: Mutex::new((0, 0)),
            served: Condvar::new(),
            #[cfg(test)]
            watched: tests::Watched::new(),
        }
    }

    fn take<T>(&self, build: impl FnOnce() -> T) -> T {
        if BUILDING.get() {
            return build();
        }
        let _turn = self.on.load(Ordering::Relaxed).then(|| self.wait());
        #[cfg(test)]
        let _building = self.watched.enter();

        build()
    }

    fn wait(&self) -> Turn<'_> {
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = tickets.0;
        tickets.0 += 1;

        while tickets.1 != mine {
            tickets = self
                .served
                .wait(tickets)
                .unwrap_or_else(PoisonError::into_inner);
        }
        BUILDING.set(true);

        Turn(self)
    }
}

/// Passes the turn on when dropped, also by a build that panics.
struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        BUILDING.set(false);
        self.0
            .tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1 += 1;
        self.0.served.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::renderer::Headless;
    use crate::core::{Font, Pixels};

    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Counts the builds that run at once, whether or not they take turns.
    pub struct Watched {
        now: AtomicUsize,
        most: AtomicUsize,
    }

    pub struct Building<'a>(&'a Watched);

    impl Watched {
        pub const fn new() -> Self {
            Self {
                now: AtomicUsize::new(0),
                most: AtomicUsize::new(0),
            }
        }

        pub fn enter(&self) -> Building<'_> {
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.most.fetch_max(now, Ordering::SeqCst);
            Building(self)
        }

        fn most(&self) -> usize {
            self.most.load(Ordering::SeqCst)
        }
    }

    impl Drop for Building<'_> {
        fn drop(&mut self) {
            let _ = self.0.now.fetch_sub(1, Ordering::SeqCst);
        }
    }

    const LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn only_a_phones_vulkan_takes_turns() {
        assert!(takes_turns(wgpu::Backend::Vulkan, true));
        assert!(!takes_turns(wgpu::Backend::Gl, true));
        assert!(!takes_turns(wgpu::Backend::Vulkan, false));
        assert!(!takes_turns(wgpu::Backend::Metal, false));
    }

    #[test]
    fn builds_on_several_threads_never_overlap() {
        let turns = Turns::new(true);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                let _ = scope.spawn(|| {
                    for _ in 0..10 {
                        turns.take(|| std::thread::sleep(Duration::from_millis(1)));
                    }
                });
            }
        });

        assert_eq!(turns.watched.most(), 1);
    }

    #[test]
    fn builds_run_at_once_where_the_driver_allows_it() {
        let turns = Turns::new(false);
        let (here, there) = (mpsc::channel(), mpsc::channel());

        // Each build waits for the other to have begun.
        std::thread::scope(|scope| {
            let turns = &turns;
            let _ = scope.spawn(move || {
                turns.take(|| {
                    here.0.send(()).unwrap();
                    there.1.recv_timeout(LIMIT).expect("the other build");
                });
            });
            turns.take(move || {
                there.0.send(()).unwrap();
                here.1.recv_timeout(LIMIT).expect("the other build");
            });
        });

        assert_eq!(turns.watched.most(), 2);
    }

    #[test]
    fn a_waiting_thread_is_next() {
        let turns = Turns::new(true);
        let order = Mutex::new(Vec::new());

        std::thread::scope(|scope| {
            turns.take(|| {
                let _ = scope.spawn(|| turns.take(|| order.lock().unwrap().push("waiting")));
                let begun = Instant::now();
                while turns.tickets.lock().unwrap().0 < 2 {
                    assert!(begun.elapsed() < LIMIT, "the other thread took no ticket");
                    std::thread::yield_now();
                }
            });
            turns.take(|| order.lock().unwrap().push("again"));
        });

        assert_eq!(*order.lock().unwrap(), ["waiting", "again"]);
    }

    #[test]
    fn a_build_inside_another_or_after_a_panic_does_not_wait() {
        let turns = Turns::new(true);

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            turns.take(|| panic!("a driver that rejects the shader"));
        }));
        assert!(panicked.is_err());

        assert_eq!(turns.take(|| turns.take(|| 7)), 7);
    }

    /// A build that calls wgpu itself takes no turn, and no other test here would notice.
    #[test]
    fn every_pipeline_is_built_in_turn() {
        let mut folders = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut direct = Vec::new();

        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs")
                    && !path.ends_with("compile.rs")
                {
                    let source = std::fs::read_to_string(&path).unwrap();
                    if source.contains(".create_render_pipeline(")
                        || source.contains(".create_compute_pipeline(")
                    {
                        direct.push(path);
                    }
                }
            }
        }

        assert!(direct.is_empty(), "these take no turn: {direct:?}");
    }

    /// Several threads build every pipeline of an engine of their own. On a phone, run it with
    /// more `ICED_PIPELINE_ROUNDS`, and with `ICED_PIPELINES_AT_ONCE` to see what its driver
    /// makes of builds that overlap.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn engines_on_several_threads_never_overlap() {
        let at_once = std::env::var_os("ICED_PIPELINES_AT_ONCE").is_some();
        if at_once {
            TURNS.on.store(false, Ordering::Relaxed);
        }
        let rounds = std::env::var("ICED_PIPELINE_ROUNDS")
            .ok()
            .and_then(|rounds| rounds.parse().ok())
            .unwrap_or(1);

        for round in 1..=rounds {
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    let _ = scope.spawn(|| {
                        let renderer = futures::executor::block_on(
                            <crate::Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), None),
                        )
                        .expect("a GPU adapter");
                        renderer.engine.build_every_lazy();
                    });
                }
            });
            println!("round {round} of {rounds}");
        }

        assert_eq!(TURNS.watched.most() == 1, !at_once);
    }
}
