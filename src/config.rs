use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub features: Features,
    pub uploads: UploadLimits,
    pub max_concurrent_jobs: usize,
}

#[derive(Clone, Debug)]
pub struct Features {
    pub allow_uploads: bool,
    pub allow_separation: bool,
    pub allow_transcription: bool,
    pub allow_auto_lyrics: bool,
    pub allow_youtube: bool,
}

#[derive(Clone, Debug)]
pub struct UploadLimits {
    pub max_upload_mb: u64,
    pub max_archive_mb: u64,
    pub max_archive_files: u64,
    pub max_extract_mb: u64,
}

impl UploadLimits {
    /// Body limit covering the largest accepted payload.
    pub fn body_limit_bytes(&self) -> usize {
        (self.max_upload_mb.max(self.max_archive_mb) as usize) << 20
    }
}

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    #[serde(default)]
    server: ServerSection,
    #[serde(default)]
    data: DataSection,
    #[serde(default)]
    features: FeaturesSection,
    #[serde(default)]
    uploads: UploadsSection,
    #[serde(default)]
    jobs: JobsSection,
}

#[derive(Debug, Default, Deserialize)]
struct ServerSection {
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
}

#[derive(Debug, Default, Deserialize)]
struct DataSection {
    #[serde(default)]
    dir: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct FeaturesSection {
    #[serde(default = "yes")]
    allow_uploads: bool,
    #[serde(default = "yes")]
    allow_separation: bool,
    #[serde(default = "yes")]
    allow_transcription: bool,
    #[serde(default = "yes")]
    allow_auto_lyrics: bool,
    #[serde(default = "yes")]
    allow_youtube: bool,
}
impl Default for FeaturesSection {
    fn default() -> Self {
        Self {
            allow_uploads: true,
            allow_separation: true,
            allow_transcription: true,
            allow_auto_lyrics: true,
            allow_youtube: true,
        }
    }
}

#[derive(Debug, Deserialize)]
struct UploadsSection {
    #[serde(default = "mb2g")]
    max_upload_mb: u64,
    #[serde(default = "mb4g")]
    max_archive_mb: u64,
    #[serde(default)]
    max_archive_files: u64,
    #[serde(default = "mb8g")]
    max_extract_mb: u64,
}
impl Default for UploadsSection {
    fn default() -> Self {
        Self { max_upload_mb: 2048, max_archive_mb: 4096, max_archive_files: 500, max_extract_mb: 8192 }
    }
}
fn mb2g() -> u64 { 2048 }
fn mb4g() -> u64 { 4096 }
fn mb8g() -> u64 { 8192 }

#[derive(Debug, Deserialize)]
struct JobsSection {
    #[serde(default = "one")]
    max_concurrent: usize,
}
impl Default for JobsSection {
    fn default() -> Self { Self { max_concurrent: 1 } }
}
fn one() -> usize { 1 }
fn yes() -> bool { true }

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        let path = std::env::var("KM_CONFIG").unwrap_or_else(|_| "config.toml".into());
        let file: FileConfig = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| anyhow::anyhow!("failed to parse {path}: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
            Err(e) => return Err(e.into()),
        };

        let mut cfg = Self {
            host: file.server.host.unwrap_or_else(|| "127.0.0.1".into()),
            port: file.server.port.unwrap_or(8790),
            data_dir: file.data.dir.unwrap_or_else(|| PathBuf::from("data")),
            features: Features {
                allow_uploads: file.features.allow_uploads,
                allow_separation: file.features.allow_separation,
                allow_transcription: file.features.allow_transcription,
                allow_auto_lyrics: file.features.allow_auto_lyrics,
                allow_youtube: file.features.allow_youtube,
            },
            uploads: UploadLimits {
                max_upload_mb: file.uploads.max_upload_mb,
                max_archive_mb: file.uploads.max_archive_mb,
                max_archive_files: file.uploads.max_archive_files.max(1),
                max_extract_mb: file.uploads.max_extract_mb,
            },
            max_concurrent_jobs: file.jobs.max_concurrent.max(1),
        };

        // Env vars override the file (quick tweaks).
        if let Ok(v) = std::env::var("KM_HOST") { cfg.host = v; }
        if let Ok(v) = std::env::var("KM_PORT") { cfg.port = v.parse()?; }
        if let Ok(v) = std::env::var("KM_DATA_DIR") { cfg.data_dir = PathBuf::from(v); }
        if let Ok(v) = std::env::var("KM_CONFIG") { let _ = v; }
        Ok(cfg)
    }

    pub fn ensure_dirs(&self) -> anyhow::Result<()> {
        for dir in [
            &self.data_dir,
            &self.data_dir.join("projects"),
            &self.data_dir.join("jobs"),
            &self.data_dir.join("cache"),
            &self.data_dir.join("lyrics"),
            &self.data_dir.join("tmp"),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.data_dir.join("projects")
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }

    pub fn venv_dir(&self) -> PathBuf {
        self.data_dir.join("venv")
    }

    pub fn lyrics_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("lyrics")
    }

    /// Local .lrc files ("Artist - Title.lrc"), like w-lyrics local provider.
    pub fn lyrics_dir(&self) -> PathBuf {
        self.data_dir.join("lyrics")
    }
}
