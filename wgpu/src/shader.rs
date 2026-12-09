//! Shader modules parsed at build time (see `build.rs`).

use std::borrow::Cow;

include!(concat!(env!("OUT_DIR"), "/shaders.rs"));

/// A shader module as WGSL and, off the web, as the naga module parsed from it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Prepared {
    pub wgsl: &'static str,
    pub naga: &'static [u8],
}

impl Prepared {
    /// Creates the module from its parsed form, or from WGSL when there is none.
    pub fn create(self, device: &wgpu::Device, label: &str) -> wgpu::ShaderModule {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: self.source(label),
        })
    }

    pub(crate) fn source(self, _label: &str) -> wgpu::ShaderSource<'static> {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.naga.is_empty() {
            match bincode::deserialize::<naga::Module>(self.naga) {
                Ok(module) => return wgpu::ShaderSource::Naga(Cow::Owned(module)),
                Err(error) => {
                    log::warn!("{_label}: parsing WGSL, the built module is unreadable: {error}");
                }
            }
        }

        wgpu::ShaderSource::Wgsl(Cow::Borrowed(self.wgsl))
    }
}

/// Lab: tests draw with the quad shaders from before the blur had one call site.
#[cfg(test)]
pub(crate) mod lab {
    use std::cell::Cell;

    std::thread_local! {
        static BEFORE: Cell<bool> = const { Cell::new(false) };
    }

    /// Runs `f` with renderers made on this thread drawing quads with the old shaders.
    pub fn before<T>(f: impl FnOnce() -> T) -> T {
        BEFORE.with(|before| before.set(true));
        let result = f();
        BEFORE.with(|before| before.set(false));
        result
    }

    pub fn quad_solid() -> super::Prepared {
        if BEFORE.with(Cell::get) {
            super::LAB_QUAD_SOLID_BEFORE
        } else {
            super::QUAD_SOLID
        }
    }

    pub fn quad_gradient() -> super::Prepared {
        if BEFORE.with(Cell::get) {
            super::LAB_QUAD_GRADIENT_BEFORE
        } else {
            super::QUAD_GRADIENT
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// The built module is the one WGSL parses into, so every renderer draws the same pixels.
    #[test]
    fn built_modules_match_their_wgsl() {
        for shader in [
            BLIT,
            BLUR,
            CACHED_DRAW,
            CACHED_SCALE,
            GRADIENT_FADE,
            FILTER,
            GROUP,
            IMAGE,
            QUAD_SOLID,
            QUAD_GRADIENT,
            QUAD_PANEL,
            QUAD_GRADIENT_CSS,
            TRIANGLE_SOLID,
            TRIANGLE_GRADIENT,
        ] {
            let built: naga::Module = bincode::deserialize(shader.naga).unwrap();
            let parsed = naga::front::wgsl::parse_str(shader.wgsl).unwrap();

            // Spans are not serialized: they only point into the WGSL for error messages.
            assert_eq!(bincode::serialize(&built).unwrap(), shader.naga);
            assert_eq!(bincode::serialize(&parsed).unwrap(), shader.naga);
        }
    }
}
