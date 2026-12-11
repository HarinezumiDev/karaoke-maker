use std::path::PathBuf;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Bundled yt-dlp binary inside data/bin (downloaded on first use / at startup).
pub fn ytdlp_path(config: &crate::config::Config) -> PathBuf {
    let name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    config.data_dir.join("bin").join(name)
}

/// True if a usable yt-dlp exists (bundled or on PATH).
pub fn ytdlp_available(config: &crate::config::Config) -> bool {
    ytdlp_path(config).exists() || which::which("yt-dlp").is_ok()
}

/// Bundled uv binary inside data/bin (downloaded on first use).
pub fn uv_path(config: &crate::config::Config) -> PathBuf {
    let name = if cfg!(windows) { "uv.exe" } else { "uv" };
    config.data_dir.join("bin").join(name)
}

static UV_ENSURED: tokio::sync::OnceCell<Option<PathBuf>> = tokio::sync::OnceCell::const_new();

/// Ensure a usable uv exists — bundled download, PATH binary, or None
/// (caller falls back to the system-python path).
pub async fn ensure_uv(state: &AppState) -> Option<PathBuf> {
    UV_ENSURED
        .get_or_init(|| async {
            let config = &state.config;
            let dest = uv_path(config);
            if dest.exists() {
                return Some(dest);
            }
            if let Ok(p) = which::which("uv") {
                return Some(p);
            }
            download_uv(config, &dest).await.ok()
        })
        .await
        .clone()
}

/// uv release asset triple for this platform.
fn uv_target() -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => other,
    };
    match std::env::consts::OS {
        "linux" => format!("{arch}-unknown-linux-gnu"),
        "macos" => format!("{arch}-apple-darwin"),
        "windows" => format!("{arch}-pc-windows-msvc"),
        other => other.to_string(),
    }
}

/// Download the uv release archive for this platform into data/bin/uv.
async fn download_uv(config: &crate::config::Config, dest: &PathBuf) -> ApiResult<PathBuf> {
    let target = uv_target();
    let (url, is_zip) = if cfg!(windows) {
        (format!("https://github.com/astral-sh/uv/releases/latest/download/uv-{target}.zip"), true)
    } else {
        (format!("https://github.com/astral-sh/uv/releases/latest/download/uv-{target}.tar.gz"), false)
    };
    let bin_dir = config.data_dir.join("bin");
    tokio::fs::create_dir_all(&bin_dir).await?;
    let tmp = bin_dir.join("uv.download");
    download_file(&url, &tmp).await?;

    let extract_dir = bin_dir.join("uv-extract");
    let _ = tokio::fs::remove_dir_all(&extract_dir).await;
    tokio::fs::create_dir_all(&extract_dir).await?;

    if is_zip {
        let data = tokio::fs::read(&tmp).await?;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data))
            .map_err(|e| ApiError::Internal(anyhow::anyhow!("uv zip: {e}")))?;
        let mut found = false;
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| ApiError::Internal(anyhow::anyhow!("uv zip entry: {e}")))?;
            let name = entry.name().to_string();
            if name.ends_with("uv.exe") && !name.contains("uvx") {
                let mut entry = entry;
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut buf)
                    .map_err(|e| ApiError::Internal(anyhow::anyhow!("uv zip read: {e}")))?;
                tokio::fs::write(dest, buf).await?;
                found = true;
                break;
            }
        }
        if !found {
            return Err(ApiError::Internal(anyhow::anyhow!("uv.exe not found in archive")));
        }
    } else {
        let status = tokio::process::Command::new("tar")
            .args(["-xzf"])
            .arg(&tmp)
            .args(["-C"])
            .arg(&extract_dir)
            .status()
            .await?;
        if !status.success() {
            return Err(ApiError::Internal(anyhow::anyhow!("tar extract failed: {status}")));
        }
        // archive holds uv-<target>/uv (+uvx); find the binary
        let mut entries = tokio::fs::read_dir(&extract_dir).await?;
        let mut src = None;
        while let Some(e) = entries.next_entry().await? {
            let cand = e.path().join(if cfg!(windows) { "uv.exe" } else { "uv" });
            if cand.is_file() {
                src = Some(cand);
                break;
            }
        }
        let src = src.ok_or_else(|| ApiError::Internal(anyhow::anyhow!("uv binary not found in archive")))?;
        tokio::fs::rename(&src, dest).await?;
    }

    #[cfg(unix)]
    if !is_zip {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = tokio::fs::metadata(dest).await?.permissions();
        perms.set_mode(0o755);
        tokio::fs::set_permissions(dest, perms).await?;
    }
    let _ = tokio::fs::remove_dir_all(&extract_dir).await;
    let _ = tokio::fs::remove_file(&tmp).await;

    // sanity check
    let ok = tokio::process::Command::new(dest)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let _ = tokio::fs::remove_file(dest).await;
        return Err(ApiError::Internal(anyhow::anyhow!("downloaded uv failed --version check")));
    }
    Ok(dest.clone())
}

/// Stream a URL to disk.
async fn download_file(url: &str, dest: &PathBuf) -> ApiResult<()> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("http client: {e}")))?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("download failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(ApiError::Internal(anyhow::anyhow!("download HTTP {}", resp.status())));
    }
    {
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::File::create(dest).await?;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| ApiError::Internal(anyhow::anyhow!("download read: {e}")))?
        {
            f.write_all(&chunk).await?;
        }
        f.flush().await?;
    }
    Ok(())
}


static ENSURED: tokio::sync::OnceCell<PathBuf> = tokio::sync::OnceCell::const_new();

/// Ensure the bundled yt-dlp binary exists in data/bin; returns its path.
/// Falls back to PATH yt-dlp if the download fails but one is installed.
pub async fn ensure_ytdlp(state: &AppState) -> ApiResult<PathBuf> {
    ENSURED
        .get_or_try_init(|| async {
            let config = &state.config;
            let dest = ytdlp_path(config);
            if dest.exists() {
                return Ok(dest.clone());
            }
            let url = if cfg!(windows) {
                "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
            } else {
                "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp"
            };
            let bin_dir = config.data_dir.join("bin");
            tokio::fs::create_dir_all(&bin_dir).await?;
            let tmp = bin_dir.join("yt-dlp.download");
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .map_err(|e| ApiError::Internal(anyhow::anyhow!("http client: {e}")))?;
            let mut resp = match client.get(url).send().await {
                Ok(r) => r,
                Err(e) => {
                    if which::which("yt-dlp").is_ok() {
                        return Ok(PathBuf::from("yt-dlp"));
                    }
                    return Err(ApiError::Internal(anyhow::anyhow!("yt-dlp download failed: {e}")));
                }
            };
            if !resp.status().is_success() {
                if which::which("yt-dlp").is_ok() {
                    return Ok(PathBuf::from("yt-dlp"));
                }
                return Err(ApiError::Internal(anyhow::anyhow!(
                    "yt-dlp download HTTP {}",
                    resp.status()
                )));
            }
            {
                use tokio::io::AsyncWriteExt;
                let mut f = tokio::fs::File::create(&tmp).await?;
                while let Some(chunk) = resp.chunk().await.map_err(|e| {
                    ApiError::Internal(anyhow::anyhow!("yt-dlp download read: {e}"))
                })? {
                    f.write_all(&chunk).await?;
                }
                f.flush().await?;
            }
            tokio::fs::rename(&tmp, &dest).await?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = tokio::fs::metadata(&dest).await?.permissions();
                perms.set_mode(0o755);
                tokio::fs::set_permissions(&dest, perms).await?;
            }
            // sanity check
            let ok = tokio::process::Command::new(&dest)
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                let _ = tokio::fs::remove_file(&dest).await;
                // Last resort: a system yt-dlp, if any.
                if which::which("yt-dlp").is_ok() {
                    return Ok(PathBuf::from("yt-dlp"));
                }
                return Err(ApiError::Internal(anyhow::anyhow!(
                    "downloaded yt-dlp failed --version check"
                )));
            }
            Ok(dest)
        })
        .await
        .cloned()
}
