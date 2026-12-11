use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{broadcast, Mutex, RwLock};

use crate::config::Config;
use crate::jobs::JobRecord;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub http: reqwest::Client,
    pub jobs: Arc<Mutex<HashMap<String, JobRecord>>>,
    pub job_events: broadcast::Sender<JobEvent>,
    /// Gates heavy jobs (separation/transcription) to [jobs] max_concurrent.
    pub job_permits: Arc<tokio::sync::Semaphore>,
    /// pid of the spawned worker process per running job, for cancellation.
    pub job_pids: Arc<Mutex<HashMap<String, u32>>>,
    /// Server start time, for stats uptime.
    pub started: std::time::Instant,
    projects_lock: Arc<Mutex<()>>,
    projects_cache: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct JobEvent {
    pub job_id: String,
    pub update: JobUpdate,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobUpdate {
    Progress { progress: f32, stage: String },
    Done { result: serde_json::Value },
    Error { error: String },
    Cancelled,
}

impl AppState {
    pub async fn new(config: Config) -> anyhow::Result<Self> {
        std::fs::create_dir_all(config.lyrics_cache_dir())?;
        let (job_events, _) = broadcast::channel(256);
        let job_permits = Arc::new(tokio::sync::Semaphore::new(config.max_concurrent_jobs));
        Ok(Self {
            config,
            started: std::time::Instant::now(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()?,
            jobs: Arc::new(Mutex::new(HashMap::new())),
            job_events,
            job_permits,
            job_pids: Arc::new(Mutex::new(HashMap::new())),
            projects_lock: Arc::new(Mutex::new(())),
            projects_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn project_dir(&self, id: &str) -> std::path::PathBuf {
        self.config.projects_dir().join(id)
    }

    /// Resolve a project id to its dir (None when not found).
    pub fn resolve_project_dir(&self, id: &str) -> Option<std::path::PathBuf> {
        let dir = self.project_dir(id);
        dir.is_dir().then_some(dir)
    }

    pub async fn with_projects_lock<R>(
        &self,
        f: impl std::future::Future<Output = R>,
    ) -> R {
        let _guard = self.projects_lock.lock().await;
        f.await
    }

    pub async fn projects_cache_get(&self, id: &str) -> Option<serde_json::Value> {
        self.projects_cache.read().await.get(id).cloned()
    }

    pub async fn projects_cache_put(&self, id: String, meta: serde_json::Value) {
        self.projects_cache.write().await.insert(id, meta);
    }

    pub async fn projects_cache_remove(&self, id: &str) {
        self.projects_cache.write().await.remove(id);
    }
}
