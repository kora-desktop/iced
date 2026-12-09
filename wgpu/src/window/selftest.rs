//! Lab: builds every pipeline the renderer can use, each on a device of its own, and logs which
//! ones the driver builds. A driver that runs out of memory building one loses its device, so a
//! failure leaves the next case untouched.
//!
//! `ICED_PIPELINE_SELFTEST=1` runs it once, before the first engine is made.
use crate::Engine;
use crate::graphics::{Antialiasing, Shell};
use crate::pipeline_cache;

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static RAN: AtomicBool = AtomicBool::new(false);

/// What a case builds after the engine's own pipelines.
#[derive(Debug, Clone, Copy)]
enum Build {
    /// Only the pipelines every engine builds at once.
    Engine,
    /// A pipeline built on first use, by its [`pipeline_cache`] name.
    Lazy(&'static str),
    /// The full solid quad pipeline (or the gradient one) from other WGSL.
    Variant { gradient: bool, wgsl: Variant },
}

#[derive(Debug, Clone, Copy)]
enum Variant {
    /// The shader before the shadow's blur had one call site.
    Before,
    /// The shader of this build with no blurred shadow at all.
    NoBlur,
}

const CASES: &[(&str, Build)] = &[
    ("engine", Build::Engine),
    ("cached draw", Build::Lazy(pipeline_cache::CACHED_DRAW)),
    ("blur", Build::Lazy(pipeline_cache::BLUR)),
    ("quad gradient", Build::Lazy(pipeline_cache::QUAD_GRADIENT)),
    ("quad full", Build::Lazy(pipeline_cache::QUAD_FULL)),
    (
        "triangle gradient",
        Build::Lazy(pipeline_cache::TRIANGLE_GRADIENT),
    ),
    ("cached scale", Build::Lazy(pipeline_cache::CACHED_SCALE)),
    ("gradient fade", Build::Lazy(pipeline_cache::GRADIENT_FADE)),
    (
        "quad gradient css",
        Build::Lazy(pipeline_cache::QUAD_GRADIENT_CSS),
    ),
    ("filter", Build::Lazy(pipeline_cache::FILTER)),
    ("group", Build::Lazy(pipeline_cache::GROUP)),
    (
        "quad full, no blur",
        Build::Variant {
            gradient: false,
            wgsl: Variant::NoBlur,
        },
    ),
    (
        "quad gradient, no blur",
        Build::Variant {
            gradient: true,
            wgsl: Variant::NoBlur,
        },
    ),
    // Last: these are expected to fail on old PowerVR Vulkan drivers.
    (
        "quad full, before",
        Build::Variant {
            gradient: false,
            wgsl: Variant::Before,
        },
    ),
    (
        "quad gradient, before",
        Build::Variant {
            gradient: true,
            wgsl: Variant::Before,
        },
    ),
];

/// Runs the self-test once per process when `ICED_PIPELINE_SELFTEST` asks for it.
pub async fn run_once(
    adapter: &wgpu::Adapter,
    format: wgpu::TextureFormat,
    antialiasing: Option<Antialiasing>,
) {
    if std::env::var_os("ICED_PIPELINE_SELFTEST").is_none_or(|value| value == "0") {
        return;
    }
    if RAN.swap(true, Ordering::AcqRel) {
        return;
    }

    let info = adapter.get_info();
    log::info!(
        "pipeline selftest: {} ({:?}, driver {} {}), {format:?}, css {}",
        info.name,
        info.backend,
        info.driver,
        info.driver_info,
        crate::core::css::ENABLED,
    );

    let started = Instant::now();
    let mut failed = Vec::new();

    for (name, build) in CASES {
        let case = Instant::now();

        match run(adapter, format, antialiasing, *build).await {
            Ok(()) => log::info!(
                "pipeline selftest: {name}: ok in {} ms",
                case.elapsed().as_millis()
            ),
            Err(reason) => {
                log::error!(
                    "pipeline selftest: {name}: FAILED in {} ms: {reason}",
                    case.elapsed().as_millis()
                );
                failed.push(*name);
            }
        }
    }

    // The cases' devices drew nothing: their losses say nothing about the app's device.
    crate::health::lab_forget_lost_backends();

    log::info!(
        "pipeline selftest: done in {} ms, {} ok, {} failed {failed:?}",
        started.elapsed().as_millis(),
        CASES.len() - failed.len(),
        failed.len(),
    );
}

async fn run(
    adapter: &wgpu::Adapter,
    format: wgpu::TextureFormat,
    antialiasing: Option<Antialiasing>,
    build: Build,
) -> Result<(), String> {
    let limits = super::device_limits(adapter.limits())
        .next()
        .unwrap_or_default();
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("iced_wgpu pipeline selftest"),
            required_features: super::device_features(adapter)
                .difference(wgpu::Features::PIPELINE_CACHE),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            default_queue: wgpu::QueueDescriptor::default(),
        })
        .await
        .map_err(|error| format!("no device: {error}"))?;

    let scopes = [
        wgpu::ErrorFilter::OutOfMemory,
        wgpu::ErrorFilter::Validation,
        wgpu::ErrorFilter::Internal,
    ]
    .map(|filter| device.push_error_scope(filter));

    let engine = Engine::new(
        adapter,
        device,
        queue,
        format,
        antialiasing,
        Shell::headless(),
    );

    pipeline_cache::ahead(|| match build {
        Build::Engine => {}
        Build::Lazy(name) => engine.build_lazy(name),
        Build::Variant { gradient, wgsl } => {
            let source = match (gradient, wgsl) {
                (false, Variant::Before) => wgsl_of(crate::shader::LAB_QUAD_SOLID_BEFORE),
                (true, Variant::Before) => wgsl_of(crate::shader::LAB_QUAD_GRADIENT_BEFORE),
                (false, Variant::NoBlur) => no_blur(crate::shader::QUAD_SOLID),
                (true, Variant::NoBlur) => no_blur(crate::shader::QUAD_GRADIENT),
            };

            engine.quad_pipeline.lab_build(gradient, source);
        }
    });

    let mut failures = Vec::new();

    for scope in scopes.into_iter().rev() {
        if let Some(error) = scope.pop().await {
            failures.push(error.to_string());
        }
    }

    if engine.health().is_lost() {
        failures.push(String::from("device lost"));
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").replace('\n', " "))
    }
}

fn wgsl_of(shader: crate::shader::Prepared) -> wgpu::ShaderSource<'static> {
    wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader.wgsl))
}

/// The shader with every blurred shadow left out: what the blur's loop costs the compiler.
fn no_blur(shader: crate::shader::Prepared) -> wgpu::ShaderSource<'static> {
    const BLUR: &str = "let covered = blurred_box(p, box_lo, box_hi, box_rx, box_ry, blur * 0.5);";

    if !shader.wgsl.contains(BLUR) {
        log::warn!("pipeline selftest: no blur call to leave out");
    }

    wgpu::ShaderSource::Wgsl(Cow::Owned(shader.wgsl.replace(BLUR, "let covered = 0.0;")))
}
