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
/// `metal/generate.sh` and `metal/check.sh`. macOS generates the same source as iOS.
///
/// A library is only loaded by a device that picks the language version it was built for: iOS
/// 26 and later 4.0, iOS 18 to 25 3.2. Run it on macOS 26, which reports 4.0.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use crate::Engine;
    use crate::graphics::{Antialiasing, Shell};
    use crate::pipeline_cache;
    use std::path::Path;

    /// Versions older devices pick that get a set of their own. naga writes the same source for
    /// them as for 4.0 but for the header line, so they are derived: no Mac needs to report them.
    const OLDER: &[(u8, u8)] = &[(3, 2)];

    const NATIVE_HEADER: &str = "// language: metal4.0\n";

    #[test]
    #[ignore = "run by metal/generate.sh on a Mac"]
    fn write_metal_sources() {
        let directory = std::env::var_os("ICED_METAL_SOURCES").expect("ICED_METAL_SOURCES");
        wgpu::hal::metal::precompiled::dump_sources_to(Some(directory.clone().into()));

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = futures::executor::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("a Metal adapter");
        std::fs::write(
            Path::new(&directory).join("adapter.txt"),
            format!(
                "{:#?}\n{:#?}\n{:#?}\n",
                adapter.get_info(),
                adapter.features(),
                adapter.limits()
            ),
        )
        .expect("write the adapter");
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
        add_older_versions(Path::new(&directory));
    }

    fn add_older_versions(directory: &Path) {
        let natives: Vec<_> = std::fs::read_dir(directory)
            .expect("the sources")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "metal")
            })
            .collect();
        assert!(!natives.is_empty(), "no pipeline wrote its source");

        for path in natives {
            let source = std::fs::read_to_string(&path).expect("a source");
            let flags = std::fs::read_to_string(path.with_extension("flags")).expect("its flags");
            let body = source.strip_prefix(NATIVE_HEADER).unwrap_or_else(|| {
                panic!("{} is not MSL 4.0: run this on macOS 26", path.display())
            });
            assert!(
                !body.contains("vertex_value"),
                "{} needs MSL 4.0, so it has no older source",
                path.display()
            );
            let preserve_invariance = flags.contains("-fpreserve-invariance");

            for &(major, minor) in OLDER {
                let older = format!("// language: metal{major}.{minor}\n{body}");
                let key = wgpu::hal::metal::precompiled::source_key(
                    &older,
                    (major, minor),
                    preserve_invariance,
                );
                let flags = flags.replace("-std=metal4.0", &format!("-std=metal{major}.{minor}"));
                std::fs::write(directory.join(format!("{key:016x}.metal")), older)
                    .expect("write the source");
                std::fs::write(directory.join(format!("{key:016x}.flags")), flags)
                    .expect("write the flags");
            }
        }
    }
}
