//! The renderer's Metal libraries, compiled ahead of time by `metal/generate.sh`.
//!
//! A first launch on iOS has no Metal shader cache, so every pipeline compiles its shaders from
//! source, and the first one also starts the compiler. wgpu loads these instead when the source
//! it generates for a pipeline matches the one a library was built from.

#[cfg(all(target_os = "ios", not(target_abi = "sim")))]
include!(concat!(env!("OUT_DIR"), "/metal_libraries.rs"));

/// Hands the libraries to wgpu, once.
#[cfg(all(target_os = "ios", not(target_abi = "sim")))]
pub(crate) fn register() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();

    REGISTERED.call_once(|| {
        wgpu::hal::metal::precompiled::register_precompiled_libraries(LIBRARIES);
    });
}

/// Writes the source of every pipeline's libraries to `$ICED_METAL_SOURCES`, for
/// `metal/generate.sh`. macOS generates the same source as iOS.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use crate::Engine;
    use crate::graphics::{Antialiasing, Shell};
    use crate::pipeline_cache;

    #[test]
    #[ignore = "run by metal/generate.sh on a Mac"]
    fn write_metal_sources() {
        let directory = std::env::var_os("ICED_METAL_SOURCES").expect("ICED_METAL_SOURCES");
        wgpu::hal::metal::precompiled::dump_sources_to(Some(directory.into()));

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = futures::executor::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("a Metal adapter");
        let (device, queue) =
            futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a Metal device");

        let engine = Engine::new(
            &adapter,
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            Some(Antialiasing::MSAAx4),
            Shell::headless(),
        );
        for name in pipeline_cache::LAZY {
            engine.build_lazy(name);
        }

        wgpu::hal::metal::precompiled::dump_sources_to(None);
    }
}
