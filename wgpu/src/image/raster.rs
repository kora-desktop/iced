use crate::core::Size;
use crate::core::image;
use crate::core::time::Instant;
use crate::graphics;
use crate::image::atlas::{self, Atlas};
use crate::image::grace::Idle;
use crate::image::large::Timed;

use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

pub type Image = graphics::image::Buffer;

/// Entry in cache corresponding to an image handle
#[derive(Debug)]
pub enum Memory {
    /// Image data on host
    Host(Image),
    /// Storage entry
    Device {
        entry: atlas::Entry,
        bind_group: Option<Arc<wgpu::BindGroup>>,
        allocation: Option<Weak<image::Memory>>,
        /// The image's own size; `entry` holds it halved `levels` times.
        size: Size<u32>,
        levels: u32,
    },
    Error(image::Error),
}

impl Memory {
    pub fn load(handle: &image::Handle) -> Self {
        match graphics::image::load(handle) {
            Ok(image) => Self::Host(image),
            Err(error) => Self::Error(error),
        }
    }

    /// Whether the program holds an allocation of it.
    fn is_held(&self) -> bool {
        matches!(
            self,
            Self::Device { allocation: Some(allocation), .. } if allocation.strong_count() > 0
        )
    }

    pub fn dimensions(&self) -> Size<u32> {
        match self {
            Memory::Host(image) => {
                let (width, height) = image.dimensions();

                Size::new(width, height)
            }
            Memory::Device { size, .. } => *size,
            Memory::Error(_) => Size::new(1, 1),
        }
    }
}

#[derive(Debug, Default)]
pub struct Cache {
    map: FxHashMap<image::Id, Memory>,
    hits: FxHashSet<image::Id>,
    idle: Idle<image::Id>,
    /// The images with a texture of their own.
    large: Timed<image::Id>,
    should_trim: bool,
}

impl Cache {
    pub fn get_mut(&mut self, handle: &image::Handle) -> Option<&mut Memory> {
        self.keep(handle.id());

        self.map.get_mut(&handle.id())
    }

    /// Caches `memory` for `handle`, returning what it replaces.
    pub fn insert(&mut self, handle: &image::Handle, memory: Memory) -> Option<Memory> {
        let _ = self.hits.insert(handle.id());

        self.should_trim = true;

        if let Memory::Device {
            bind_group: Some(_),
            size,
            levels,
            ..
        } = &memory
        {
            let bytes = (u64::from(size.width) * u64::from(size.height) * 4) >> (2 * levels);
            self.large.landed(handle.id(), bytes, Instant::now());
        }

        self.map.insert(handle.id(), memory)
    }

    pub fn peek(&self, id: image::Id) -> Option<&Memory> {
        self.map.get(&id)
    }

    /// Keeps the image for another frame, as drawing it does.
    pub fn keep(&mut self, id: image::Id) {
        let _ = self.hits.insert(id);
        self.large.touch(&id);
    }

    pub fn contains(&self, handle: &image::Handle) -> bool {
        self.map.contains_key(&handle.id())
    }

    /// Drops the large images that were idle for long enough at `now`, or every idle one where
    /// `all`, and returns when the next one is due.
    pub fn trim_large(
        &mut self,
        now: Instant,
        all: bool,
        on_drop: impl Fn(Arc<wgpu::BindGroup>),
    ) -> Option<Instant> {
        let due = if all {
            self.large.idle()
        } else {
            self.large.expired(now)
        };

        for id in due {
            // The program took hold of it since the last frame.
            if self.map.get(&id).is_some_and(Memory::is_held) {
                self.large.touch(&id);
                continue;
            }

            self.large.dropped(&id, now);

            if let Some(Memory::Device {
                bind_group: Some(bind_group),
                ..
            }) = self.map.remove(&id)
            {
                log::debug!("Dropping large image: {id:?}");
                on_drop(bind_group);
            }
        }

        self.large.next()
    }

    /// The bytes of the images with a texture of their own.
    #[cfg(test)]
    pub fn large_bytes(&self) -> u64 {
        self.map
            .values()
            .filter_map(|memory| match memory {
                Memory::Device {
                    bind_group: Some(_),
                    size,
                    levels,
                    ..
                } => Some((u64::from(size.width) * u64::from(size.height) * 4) >> (2 * levels)),
                _ => None,
            })
            .sum()
    }

    /// Ends a frame: the large images it did not draw are idle from now on.
    pub fn end_frame(&mut self) {
        let map = &self.map;

        self.large.end_frame(Instant::now(), |id| {
            map.get(id).is_some_and(Memory::is_held)
        });
    }

    pub fn trim(&mut self, atlas: &mut Atlas, on_drop: impl Fn(Arc<wgpu::BindGroup>)) {
        // Only trim if new entries have landed in the `Cache`
        if !self.should_trim {
            return;
        }

        let hits = &self.hits;
        let idle = &mut self.idle;
        let large = &mut self.large;
        let now = Instant::now();

        self.map.retain(|id, memory| {
            // Retain active allocations
            if memory.is_held() || hits.contains(id) {
                idle.touch(id);
                return true;
            }

            // Unused this pass, but within its grace: a cover one frame past
            // the edge of a shelf is about to scroll back in, and the upload
            // it would cost is the whole texture.
            let retain = !idle.expired(id);

            if !retain {
                log::debug!("Dropping image allocation: {id:?}");
                large.dropped(id, now);

                if let Memory::Device {
                    entry, bind_group, ..
                } = memory
                {
                    if let Some(bind_group) = bind_group.take() {
                        on_drop(bind_group);
                    } else {
                        atlas.remove(entry);
                    }
                }
            }

            retain
        });

        self.hits.clear();
        self.should_trim = false;
    }
}
