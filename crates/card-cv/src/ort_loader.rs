use ort::environment::Environment;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use thiserror::Error;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

#[derive(Debug, Error)]
pub enum OrtLoadError {
    #[error("ONNX Runtime library not found (set ORT_DYLIB_PATH or install libonnxruntime)")]
    NotFound,
    #[error("ONNX Runtime init failed: {0}")]
    Init(String),
}

fn candidate_dylib_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(env_path) = std::env::var("ORT_DYLIB_PATH") {
        let p = PathBuf::from(env_path);
        if !p.as_os_str().is_empty() {
            paths.push(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("libonnxruntime.so.1"));
            paths.push(dir.join("libonnxruntime.so"));
            for ancestor in dir.ancestors().take(5) {
                paths.push(ancestor.join("models/runtime/libonnxruntime.so.1"));
                paths.push(ancestor.join("bin/libonnxruntime.so.1"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(4) {
            paths.push(ancestor.join("models/runtime/libonnxruntime.so.1"));
            paths.push(ancestor.join("bin/libonnxruntime.so.1"));
        }
    }
    for sys in [
        "/usr/lib/libonnxruntime.so.1",
        "/usr/lib/libonnxruntime.so",
        "/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1",
        "/usr/local/lib/libonnxruntime.so.1",
    ] {
        paths.push(PathBuf::from(sys));
    }
    paths
}

pub fn find_ort_dylib() -> Option<PathBuf> {
    candidate_dylib_paths().into_iter().find(|p| p.is_file())
}

/// Initialize the ONNX Runtime dynamic library and return the shared `Environment`.
/// If `libonnxruntime_providers_webgpu.so` sits beside `libonnxruntime.so.1`, registers it
/// as a plugin execution provider (non-fatal if no GPU/Vulkan driver is available).
pub fn environment() -> Result<&'static Environment, OrtLoadError> {
    let res = ORT_ENV.get_or_init(|| {
        let dylib = find_ort_dylib().ok_or_else(|| "libonnxruntime.so.1 not found".to_string())?;
        let dylib_str = dylib.display().to_string();
        let builder = ort::init_from(&dylib).map_err(|e| format!("{dylib_str}: {e}"))?;
        let env = builder
            .with_name("card-scanner")
            .build()
            .map_err(|e| format!("{dylib_str}: {e}"))?;
        if let Some(dir) = dylib.parent() {
            let webgpu_so = dir.join("libonnxruntime_providers_webgpu.so");
            if webgpu_so.is_file() {
                let _ = env.register_ep_library("WebGpuExecutionProvider", &webgpu_so);
            }
        }
        Ok(env)
    });
    match res {
        Ok(env) => Ok(env),
        Err(msg) if msg.contains("not found") => Err(OrtLoadError::NotFound),
        Err(msg) => Err(OrtLoadError::Init(msg.clone())),
    }
}

/// Build an ONNX Runtime session for `model_path` on CPU (with spin-waiting disabled).
pub fn load_session(model_path: &Path, intra_threads: usize) -> Result<ort::session::Session, OrtLoadError> {
    load_session_with_provider(model_path, intra_threads, "cpu").map(|(s, _)| s)
}

/// Build an ONNX Runtime session honoring `requested` (`"auto"`, `"webgpu"`, or `"cpu"`).
/// Returns `(session, active_provider)` where `active_provider` is `"webgpu"` or `"cpu"`.
pub fn load_session_with_provider(
    model_path: &Path,
    intra_threads: usize,
    requested: &str,
) -> Result<(ort::session::Session, &'static str), OrtLoadError> {
    let env = environment()?;
    let req = requested.trim().to_ascii_lowercase();
    let try_gpu = req == "auto" || req == "webgpu" || req.is_empty();

    if try_gpu {
        let gpu_devices: Vec<_> = env
            .devices()
            .filter(|d| d.ep().is_ok_and(|ep| ep.eq_ignore_ascii_case("WebGpuExecutionProvider")))
            .collect();
        if !gpu_devices.is_empty() {
            let gpu_res: Result<ort::session::Session, ort::Error> = (|| {
                let b = ort::session::Session::builder(env)?;
                let mut b = b.with_devices(gpu_devices, None)?;
                b.commit_from_file(model_path)
            })();
            match gpu_res {
                Ok(session) => return Ok((session, "webgpu")),
                Err(e) if req == "webgpu" => {
                    return Err(OrtLoadError::Init(format!(
                        "WebGPU session failed for {}: {e}",
                        model_path.display()
                    )));
                }
                Err(_) => {}
            }
        } else if req == "webgpu" {
            return Err(OrtLoadError::Init(
                "WebGpuExecutionProvider requested but no WebGPU device is available".into(),
            ));
        }
    }

    let mut builder = ort::session::Session::builder(env)
        .map_err(|e| OrtLoadError::Init(e.to_string()))?;
    if intra_threads > 0 {
        builder = builder
            .with_intra_threads(intra_threads)
            .map_err(|e| OrtLoadError::Init(e.to_string()))?;
    }
    builder = builder
        .with_inter_threads(1)
        .map_err(|e| OrtLoadError::Init(e.to_string()))?;
    if let Ok(b) = builder.with_config_entry("session.intra_op.allow_spinning", "0") {
        builder = b;
    } else {
        return Err(OrtLoadError::Init("failed to configure allow_spinning".into()));
    }
    let session = builder
        .commit_from_file(model_path)
        .map_err(|e| OrtLoadError::Init(format!("{}: {e}", model_path.display())))?;
    Ok((session, "cpu"))
}
