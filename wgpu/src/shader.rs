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

    fn source(self, _label: &str) -> wgpu::ShaderSource<'static> {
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
            GLASS,
            GROUP,
            SHEET,
            IMAGE,
            QUAD_SOLID,
            QUAD_SHADOW,
            QUAD_GRADIENT,
            QUAD_FADE,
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

    /// A driver inlines every call, so each call of the shadow blur is a copy of its loop: old
    /// PowerVR Vulkan drivers run out of memory compiling four. The quad shaders call it once.
    #[test]
    fn quad_shaders_blur_shadows_once() {
        for shader in [QUAD_SOLID, QUAD_GRADIENT, QUAD_GRADIENT_CSS] {
            for (function, uses) in [
                // The definition, and the one call: in `shadow_coverage` and in `blurred_box`.
                ("blurred_box(", 2),
                ("blurred_rows(", 2),
                // Only the definitions: the fragment shaders call `shadow_coverage` directly.
                ("outset_shadow_alpha(", 1),
                ("inset_shadow_band(", 1),
                // The definition, the two WebGL wrappers, and the fragment shader's one call.
                ("shadow_coverage(", 4),
            ] {
                assert_eq!(shader.wgsl.matches(function).count(), uses, "{function}");
            }
        }
    }
}
