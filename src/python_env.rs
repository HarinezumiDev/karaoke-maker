use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::api::jobs;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Report a real setup stage to the job watcher (no-op without a job).
async fn stage(state: &AppState, job: Option<&str>, progress: f32, s: &str) {
    if let Some(j) = job {
        jobs::update_job(state, j, progress, s).await;
    }
}

/// Directories that may hold the NVIDIA driver lib (libcuda.so.1). pip
/// wheels bundle the CUDA *runtime*, but the *driver* lib must come from
/// the system — and nonstandard installs (RPM Fusion, .run, containers)
/// leave it outside the default linker path.
#[cfg(unix)]
fn cuda_lib_dirs() -> Vec<String> {
    [
        "/usr/lib64",
        "/usr/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/run/opengl-driver/lib",
        "/opt/cuda/lib64",
    ]
    .iter()
    .filter(|d| Path::new(d).join("libcuda.so.1").exists())
    .map(|s| s.to_string())
    .collect()
}
#[cfg(not(unix))]
fn cuda_lib_dirs() -> Vec<String> {
    Vec::new()
}

/// LD_LIBRARY_PATH for spawned python workers so they can find libcuda.
/// Returns None when no driver lib exists outside the default path.
pub fn cuda_ld_library_path() -> Option<String> {
    let dirs = cuda_lib_dirs();
    if dirs.is_empty() {
        return None;
    }
    let mut parts = dirs;
    if let Ok(existing) = std::env::var("LD_LIBRARY_PATH") {
        parts.extend(existing.split(':').filter(|s| !s.is_empty()).map(String::from));
    }
    Some(parts.join(":"))
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// Create data/venv if missing; returns python path.
pub async fn ensure_venv(state: &AppState, job: Option<&str>) -> ApiResult<PathBuf> {
    let venv = state.config.venv_dir();
    let py = venv_python(&venv);
    if py.exists() {
        return Ok(py);
    }
    stage(state, job, 0.02, "creating python venv").await;
    // Preferred path: bundled uv → managed standalone CPython 3.12. No
    // system python/pip involved — works on any machine with network.
    if let Some(uv) = crate::tools::ensure_uv(state).await {
        let cache = state.config.data_dir.join("cache").join("uv");
        let pyinst = state.config.data_dir.join("python");
        // Ensure the interpreter exists (downloads ~40MB standalone build).
        let _ = tokio::process::Command::new(&uv)
            .args(["python", "install", "3.12"])
            .env("UV_CACHE_DIR", &cache)
            .env("UV_PYTHON_INSTALL_DIR", &pyinst)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let ok = tokio::process::Command::new(&uv)
            .args(["venv", "--python", "3.12"])
            .arg(&venv)
            .env("UV_CACHE_DIR", &cache)
            .env("UV_PYTHON_INSTALL_DIR", &pyinst)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Ok(py);
        }
        tracing::warn!("uv venv failed — falling back to system python");
    }
    // Fallback: system interpreter (ML deps lag behind CPython — prefer
    // a conservative version when several are installed).
    let system_py = ["python3.12", "python3.13", "python3.11", "python3"]
        .iter()
        .find_map(|n| which::which(n).ok())
        .ok_or_else(|| ApiError::BadRequest("python3 not found".into()))?;

    let status = tokio::process::Command::new(&system_py)
        .args(["-m", "venv"])
        .arg(&venv)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("venv spawn failed: {e}")))?;
    if !status.success() {
        return Err(ApiError::BadRequest("failed to create python venv".into()));
    }
    // upgrade pip
    stage(state, job, 0.03, "upgrading pip").await;
    let s = tokio::process::Command::new(&py)
        .args(["-m", "pip", "install", "--upgrade", "pip"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(ApiError::from)?;
    if !s.success() {
        tracing::warn!("pip upgrade failed (continuing anyway)");
    }
    // Cutting-edge CPython often lacks binary wheels for ML deps — the
    // install succeeds but native imports die later. Warn early.
    if let Ok(out) = tokio::process::Command::new(&py)
        .args(["-c", "import sys;print(sys.version_info.major,sys.version_info.minor)"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    {
        let v = String::from_utf8_lossy(&out.stdout);
        let mut it = v.split_whitespace().filter_map(|n| n.parse::<u32>().ok());
        if let (Some(3), Some(minor)) = (it.next(), it.next()) {
            if minor >= 13 {
                tracing::warn!("python {v} is very new — ML deps may lack wheels; python3.12 is safer");
                stage(state, job, 0.04, "warning: very new python — deps may fail").await;
            }
        }
    }
    Ok(py)
}

async fn pip_install(
    state: &AppState,
    job: Option<&str>,
    py: &Path,
    packages: &[&str],
    index_url: Option<&str>,
    progress: f32,
    label: &str,
) -> ApiResult<()> {
    stage(state, job, progress, label).await;
    // Preferred path: bundled uv — no pip inside the venv needed.
    if let Some(uv) = crate::tools::ensure_uv(state).await {
        return uv_pip_install(&uv, py, &state.config.data_dir, packages, index_url).await;
    }
    // Wheels unpack into TMPDIR; /tmp is a small tmpfs — keep it on the data disk.
    let pip_tmp = state.config.data_dir.join("tmp");
    let _ = std::fs::create_dir_all(&pip_tmp);
    // Source builds (e.g. diffq) need Python.h; the extracted python3-devel
    // headers live here when the system devel package is absent.
    let pyinclude = state.config.data_dir.join("pydev").join("usr").join("include");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        let mut cmd = tokio::process::Command::new(py);
        cmd.env("TMPDIR", &pip_tmp);
        if pyinclude.is_dir() {
            cmd.env("CPATH", &pyinclude);
        }
        cmd.args(["-m", "pip", "install", "--timeout", "120", "--retries", "8"]);
        if let Some(idx) = index_url {
            cmd.args(["--index-url", idx]);
        }
        cmd.args(packages)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        match cmd.output().await {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => {
                last_err = String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(400)
                    .collect::<String>();
            }
            Err(e) => last_err = e.to_string(),
        }
        if attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    }
    Err(ApiError::Internal(anyhow::anyhow!(
        "pip install {packages:?} failed after 3 attempts: {last_err}"
    )))
}

/// uv pip install into the managed venv — same retry/error shape as pip.
async fn uv_pip_install(
    uv: &Path,
    py: &Path,
    data_dir: &Path,
    packages: &[&str],
    index_url: Option<&str>,
) -> ApiResult<()> {
    let cache = data_dir.join("cache").join("uv");
    let pyinst = data_dir.join("python");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        let mut cmd = tokio::process::Command::new(uv);
        cmd.env("UV_CACHE_DIR", &cache)
            .env("UV_PYTHON_INSTALL_DIR", &pyinst);
        cmd.args(["pip", "install", "--python"]).arg(py);
        if let Some(idx) = index_url {
            cmd.args(["--index-url", idx]);
        }
        cmd.args(packages)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        match cmd.output().await {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => {
                last_err = String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(400)
                    .collect::<String>();
            }
            Err(e) => last_err = e.to_string(),
        }
        if attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    }
    Err(ApiError::Internal(anyhow::anyhow!(
        "uv pip install {packages:?} failed after 3 attempts: {last_err}"
    )))
}

async fn module_importable(py: &Path, module: &str) -> bool {
    tokio::process::Command::new(py)
        .args(["-c", &format!("import {module}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Import probe that returns the stderr tail on failure — packages can
/// install fine yet die at import (missing libstdc++, CUDA mismatch),
/// and that stderr is the only place the real reason lives.
async fn import_stderr(py: &Path, module: &str) -> Option<String> {
    let mut cmd = tokio::process::Command::new(py);
    cmd.args(["-c", &format!("import {module}")])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(lp) = cuda_ld_library_path() {
        cmd.env("LD_LIBRARY_PATH", lp);
    }
    let out = cmd.output().await.ok()?;
    if out.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .rev()
            .take(400)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
    )
}

/// Fail with the real import error instead of letting the pipeline script
/// die later with a bare exit code.
async fn require_importable(py: &Path, module: &str) -> ApiResult<()> {
    if let Some(err) = import_stderr(py, module).await {
        return Err(ApiError::Internal(anyhow::anyhow!(
            "{module} import failed: {err}"
        )));
    }
    Ok(())
}

/// Ensure venv with audio-separator (separation pipeline).
pub async fn ensure_python(state: &AppState, job: Option<&str>) -> ApiResult<PathBuf> {
    let py = ensure_venv(state, job).await?;
    // onnxruntime lives in the cpu/gpu extras — a bare install can't separate.
    let gpu = which::which("nvidia-smi").is_ok();
    let extra = if gpu { "gpu" } else { "cpu" };
    if !module_importable(&py, "audio_separator").await
        || !module_importable(&py, "onnxruntime").await
        || !module_importable(&py, "audioread").await
    {
        let pkg = format!("audio-separator[{extra}]");
        // audioread is an optional dep audio_separator imports unconditionally.
        pip_install(
            state, job, &py,
            &[pkg.as_str(), "audioread"],
            None, 0.05, "installing audio-separator",
        )
        .await?;
    }
    if gpu {
        if !torch_cuda_ok(&py).await {
            ensure_torch_cuda(state, job, &py, 0.07, "installing CUDA torch").await;
        }
        if !torch_cuda_ok(&py).await {
            // GPU is present but torch can't see it. Silently crawling on
            // CPU for hours is worse than failing — require explicit opt-in.
            if !job_params_allow_cpu(state, job).await {
                let diag = torch_cuda_diag(&py).await;
                return Err(ApiError::BadRequest(format!(
                    "NVIDIA GPU detected but PyTorch cannot initialize CUDA: {diag}. Update the NVIDIA driver / CUDA runtime, or re-run with “allow CPU fallback” checked (much slower)."
                )));
            }
            stage(state, job, 0.08, "warning: CUDA unavailable — CPU inference (allowed)").await;
            tracing::warn!("nvidia-smi present but torch.cuda.is_available()=false — CPU fallback (allowed)");
            let diag = tokio::process::Command::new(&py)
                .args(["-c", "import torch;print(torch.__version__, torch.version.cuda)"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output()
                .await
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            tracing::warn!("torch probe: {diag}");
        }
    }
    // Installed != importable: a broken native dep (libstdc++, CUDA) only
    // shows up at import time — verify now so the job error is readable.
    require_importable(&py, "audio_separator").await?;
    require_importable(&py, "onnxruntime").await?;
    Ok(py)
}

/// Best-effort CUDA torch: try the cu124 index first (Windows needs it),
/// then plain PyPI — Linux wheels bundle CUDA via nvidia-* deps and cover
/// Python versions the cu124 index lags behind. Never fatal: separation
/// and whisper still run on CPU when this fails.
async fn ensure_torch_cuda(
    state: &AppState,
    job: Option<&str>,
    py: &Path,
    progress: f32,
    label: &str,
) {
    match pip_install(
        state, job, py,
        &["torch", "torchaudio"],
        Some("https://download.pytorch.org/whl/cu124"),
        progress,
        label,
    )
    .await
    {
        Ok(()) if torch_cuda_ok(py).await => return,
        Ok(()) => tracing::warn!("{label} installed but CUDA still unavailable"),
        Err(e) => tracing::warn!("{label} from cu124 index failed: {e}"),
    }
    stage(state, job, progress, "installing torch (PyPI)").await;
    // PyPI "success" isn't enough — the wheel may still lack working CUDA
    // (old driver). Only stop when torch.cuda actually comes up.
    if pip_install(state, job, py, &["torch", "torchaudio"], None, progress, "installing torch").await.is_ok()
        && torch_cuda_ok(py).await
    {
        return;
    }
    // Old drivers (pre-525) can't run cu124/cu126 — cu118 is the last resort.
    stage(state, job, progress, "installing torch (cu118)").await;
    if let Err(e) = pip_install(
        state, job, py,
        &["torch", "torchaudio"],
        Some("https://download.pytorch.org/whl/cu118"),
        progress,
        "installing torch",
    )
    .await
    {
        tracing::warn!("torch install failed entirely: {e}");
        stage(state, job, progress, "torch install failed — CPU fallback").await;
    }
    if torch_cuda_ok(py).await {
        tracing::info!("CUDA torch ready via cu118");
    }
}

/// Job param `allow_cpu` — user opted into CPU inference despite a GPU
/// being present (CUDA broken/driver too old). Defaults to false.
async fn job_params_allow_cpu(state: &AppState, job: Option<&str>) -> bool {
    let Some(j) = job else { return false };
    state
        .jobs
        .lock()
        .await
        .get(j)
        .and_then(|r| r.params.get("allow_cpu").and_then(|v| v.as_bool()))
        .unwrap_or(false)
}

async fn torch_cuda_ok(py: &Path) -> bool {
    let mut cmd = tokio::process::Command::new(py);
    cmd.args(["-c", "import torch;print(torch.cuda.is_available())"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(lp) = cuda_ld_library_path() {
        cmd.env("LD_LIBRARY_PATH", lp);
    }
    let out = cmd.output().await;
    matches!(out, Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).contains("True"))
}

/// Real reason CUDA init fails (missing libcuda.so.1, driver mismatch…)
/// — `is_available()` only says false, init() throws the actual error.
async fn torch_cuda_diag(py: &Path) -> String {
    let mut cmd = tokio::process::Command::new(py);
    cmd.args(["-c", "import torch;torch.cuda.init()"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(lp) = cuda_ld_library_path() {
        cmd.env("LD_LIBRARY_PATH", lp);
    }
    match cmd.output().await {
        Ok(o) if o.status.success() => "unknown".into(),
        Ok(o) => String::from_utf8_lossy(&o.stderr)
            .chars()
            .rev()
            .take(400)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
        Err(e) => e.to_string(),
    }
}

/// Ensure venv with faster-whisper (+ pyannote if diarizing).
pub async fn ensure_transcribe(state: &AppState, diarize: bool, job: Option<&str>) -> ApiResult<PathBuf> {
    let py = ensure_venv(state, job).await?;
    if !module_importable(&py, "faster_whisper").await {
        pip_install(state, job, &py, &["faster-whisper"], None, 0.05, "installing faster-whisper").await?;
    }
    require_importable(&py, "faster_whisper").await?;
    if diarize && !module_importable(&py, "pyannote.audio").await {
        pip_install(state, job, &py, &["pyannote.audio"], None, 0.06, "installing pyannote").await?;
        // pyannote needs torch; ensure CUDA build on GPU machines.
        if which::which("nvidia-smi").is_ok() && !torch_cuda_ok(&py).await {
            ensure_torch_cuda(state, job, &py, 0.08, "installing CUDA torch").await;
        }
    }
    Ok(py)
}

/// Probe GPU/torch availability for capabilities endpoint.
pub async fn probe_capabilities(state: &AppState) -> serde_json::Value {
    let venv = state.config.venv_dir();
    let py = venv_python(&venv);

    let mut out = serde_json::json!({
        "venv_exists": py.exists(),
        "nvidia_smi": which::which("nvidia-smi").is_ok(),
        "python3": which::which("python3").is_ok() || which::which("python").is_ok(),
        "ffmpeg": which::which("ffmpeg").is_ok(),
        "yt_dlp": crate::tools::ytdlp_available(&state.config),
        "torch": null,
        "torch_cuda": null,
        "cuda_available": null,
        "ort_providers": null,
        "gpu_name": null,
        "audio_separator": false,
        "faster_whisper": false,
        "pyannote": false,
    });

    if py.exists() {
        let script = r#"
import json, sys
info = {"audio_separator": False, "faster_whisper": False, "pyannote": False, "torch": None, "torch_cuda": None, "cuda_available": None, "ort_providers": None, "gpu_name": None}
for mod, key in [("audio_separator","audio_separator"),("faster_whisper","faster_whisper"),("pyannote.audio","pyannote")]:
    try:
        __import__(mod)
        info[key] = True
    except Exception:
        pass
try:
    import torch
    info["torch"] = torch.__version__
    info["torch_cuda"] = getattr(torch.version, "cuda", None)
    info["cuda_available"] = bool(torch.cuda.is_available())
    if info["cuda_available"]:
        info["gpu_name"] = torch.cuda.get_device_name(0)
except Exception:
    pass
try:
    import onnxruntime as ort
    info["ort_providers"] = ort.get_available_providers()
except Exception:
    pass
print("__JSON__" + json.dumps(info))
"#;
        if let Ok(o) = tokio::process::Command::new(&py)
            .args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
        {
            let stdout = String::from_utf8_lossy(&o.stdout);
            if let Some(pos) = stdout.find("__JSON__") {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&stdout[pos + 8..]) {
                    for (k, val) in v.as_object().into_iter().flatten() {
                        out[k] = val.clone();
                    }
                }
            }
        }
    }
    out
}
