use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentRetentionPolicy, AgentRetentionSweep, AgentRunDetail,
    PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus,
};
use shared_types::agent_runtime::AgentRunId;
use store::{AGENT_RETENTION_BATCH_MAX, AGENT_RUN_PAGE_LIMIT, SqlStore};
#[cfg(feature = "test-support")]
use tokio::sync::Barrier;
use tokio::sync::watch;

pub const AGENT_HISTORY_RETENTION_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const AGENT_HISTORY_SWEEP_BATCHES_PER_TICK: u32 = 8;
const AGENT_HISTORY_RETENTION_CONTINUATION_DELAY: Duration = Duration::from_millis(100);
const RUN_OUTPUT_ARTIFACT_PREFIX: &str = "run-output-";
const FINAL_OUTPUT_ARTIFACT_SUFFIX: &str = "-final";
const RUN_OUTPUT_READ_BYTES: u32 = 64 * 1024;

pub struct AgentHistoryService {
    store: Arc<SqlStore>,
    app_data_dir: PathBuf,
    #[cfg(feature = "test-support")]
    retention_status_write_barrier: Option<Arc<Barrier>>,
}

pub async fn configure_pool_history_retention(
    store: Arc<SqlStore>,
    app_data_dir: Result<PathBuf>,
    settings: PoolHistoryRetentionSettings,
) -> Result<PoolHistoryRetentionOutcome> {
    configure_retention(store, app_data_dir, settings, false).await
}

pub async fn configure_pool_history_retention_and_wait(
    store: Arc<SqlStore>,
    app_data_dir: Result<PathBuf>,
    settings: PoolHistoryRetentionSettings,
) -> Result<PoolHistoryRetentionOutcome> {
    configure_retention(store, app_data_dir, settings, true).await
}

async fn configure_retention(
    store: Arc<SqlStore>,
    app_data_dir: Result<PathBuf>,
    settings: PoolHistoryRetentionSettings,
    wait_for_completion: bool,
) -> Result<PoolHistoryRetentionOutcome> {
    let root = app_data_dir?;
    let (applied, generation) = store.begin_pool_history_retention_sweep(settings)?;
    let (sweep, continues) = match AgentHistoryService::new(Arc::clone(&store), root.clone())
        .sweep_configured_tick()
        .await
    {
        Ok(true) => (PoolHistoryRetentionSweepStatus::Pending, true),
        Ok(false) => (PoolHistoryRetentionSweepStatus::Completed, false),
        Err(error) => {
            (PoolHistoryRetentionSweepStatus::Failed { reason: error.code().to_owned() }, false)
        }
    };
    store.finish_pool_history_retention_sweep(generation, sweep.clone())?;
    if continues && wait_for_completion {
        let service = AgentHistoryService::new(store, root);
        let sweep = finish_retention_continuations(&service, generation).await?;
        return Ok(PoolHistoryRetentionOutcome { settings: applied, sweep });
    }
    if continues {
        tokio::spawn(async move {
            let service = AgentHistoryService::new(store, root);
            if let Err(error) = finish_retention_continuations(&service, generation).await {
                eprintln!("agent history retention status update failed: {error}");
            }
        });
    }
    Ok(PoolHistoryRetentionOutcome { settings: applied, sweep })
}

async fn finish_retention_continuations(
    service: &AgentHistoryService,
    generation: u64,
) -> Result<PoolHistoryRetentionSweepStatus> {
    let status = match service.run_retention_continuations().await {
        Ok(()) => PoolHistoryRetentionSweepStatus::Completed,
        Err(error) => PoolHistoryRetentionSweepStatus::Failed { reason: error.code().to_owned() },
    };
    service.store.finish_pool_history_retention_sweep(generation, status.clone())?;
    Ok(status)
}

impl AgentHistoryService {
    pub fn new(store: Arc<SqlStore>, app_data_dir: PathBuf) -> Self {
        Self {
            store,
            app_data_dir,
            #[cfg(feature = "test-support")]
            retention_status_write_barrier: None,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_retention_status_write_barrier(mut self, barrier: Arc<Barrier>) -> Self {
        self.retention_status_write_barrier = Some(barrier);
        self
    }

    pub async fn detail(
        &self,
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
        after_artifact_id: Option<String>,
        limit: u32,
    ) -> Result<AgentRunDetail> {
        self.store.get_agent_run_detail(run_id, after_step_sequence, after_artifact_id, limit).await
    }

    pub async fn artifact_chunk(
        &self,
        artifact_id: String,
        offset: u64,
        max_bytes: u32,
    ) -> Result<AgentArtifactChunk> {
        self.store
            .read_agent_artifact_chunk(&self.app_data_dir, artifact_id, offset, max_bytes)
            .await
    }

    pub async fn run_output_text(&self, run_id: AgentRunId) -> Result<Option<String>> {
        let run = self.store.get_agent_run(run_id).await?.run;
        let kind = format!("{RUN_OUTPUT_ARTIFACT_PREFIX}{}", run.attempt.value());
        let final_kind = format!("{kind}{FINAL_OUTPUT_ARTIFACT_SUFFIX}");
        let artifact = self.run_output_artifact(run_id, &kind).await?;
        let final_artifact = self.run_output_artifact(run_id, &final_kind).await?;
        let Some(artifact) = final_artifact.or(artifact) else {
            return Ok(None);
        };
        if artifact.size_bytes > u64::from(RUN_OUTPUT_READ_BYTES) {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable });
        }
        let chunk = self.artifact_chunk(artifact.id.clone(), 0, RUN_OUTPUT_READ_BYTES).await?;
        if !chunk.eof || chunk.bytes.len() as u64 != artifact.size_bytes {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable });
        }
        String::from_utf8(chunk.bytes)
            .map(Some)
            .map_err(|_| Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })
    }

    async fn run_output_artifact(
        &self,
        run_id: AgentRunId,
        kind: &str,
    ) -> Result<Option<AgentArtifact>> {
        let mut detail = self.detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT).await?;
        let mut artifact = None;
        loop {
            for candidate in detail.artifacts {
                if candidate.kind == kind && artifact.replace(candidate).is_some() {
                    return Err(Error::AgentHistory {
                        reason: AgentHistoryRejection::StorageUnavailable,
                    });
                }
            }
            let Some(cursor) = detail.next_artifact_id else {
                break;
            };
            detail = self.detail(run_id, None, Some(cursor), AGENT_RUN_PAGE_LIMIT).await?;
        }
        Ok(artifact)
    }

    pub async fn record_artifact(
        &self,
        run_id: AgentRunId,
        step_sequence: Option<u64>,
        kind: String,
        bytes: Vec<u8>,
        created_at_ms: i64,
    ) -> Result<AgentArtifact> {
        self.store
            .write_agent_artifact(
                &self.app_data_dir,
                run_id,
                step_sequence,
                kind,
                bytes,
                created_at_ms,
            )
            .await
    }

    pub async fn sweep(
        &self,
        policy: AgentRetentionPolicy,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<AgentRetentionSweep> {
        self.store.sweep_agent_retention(&self.app_data_dir, policy, now_ms, batch_limit).await
    }

    pub async fn sweep_configured_tick(&self) -> Result<bool> {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
            Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
        })?;
        let now_ms = i64::try_from(elapsed.as_millis()).map_err(|_| Error::AgentHistory {
            reason: AgentHistoryRejection::StorageUnavailable,
        })?;
        for _ in 0..AGENT_HISTORY_SWEEP_BATCHES_PER_TICK {
            let has_more = self
                .store
                .sweep_configured_agent_retention(
                    &self.app_data_dir,
                    now_ms,
                    AGENT_RETENTION_BATCH_MAX,
                )
                .await?
                .has_more;
            if !has_more {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn run_retention_continuations(&self) -> Result<()> {
        loop {
            tokio::time::sleep(AGENT_HISTORY_RETENTION_CONTINUATION_DELAY).await;
            if !self.sweep_configured_tick().await? {
                return Ok(());
            }
        }
    }

    pub async fn run_retention_sweeps(
        &self,
        interval: Duration,
        mut stopped: watch::Receiver<bool>,
    ) -> Result<()> {
        if interval.is_zero() {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
        }
        let mut next_tick = tokio::time::Instant::now();
        loop {
            if *stopped.borrow() {
                return Ok(());
            }
            tokio::select! {
                _ = tokio::time::sleep_until(next_tick) => {
                    let pending_generation = self.store.pending_pool_history_retention_generation()?;
                    let has_more = match self.sweep_configured_tick().await {
                        Ok(has_more) => has_more,
                        Err(error) => {
                            if let Some(generation) = pending_generation {
                                self.store.finish_pending_pool_history_retention_sweep(
                                    generation,
                                    PoolHistoryRetentionSweepStatus::Failed {
                                        reason: error.code().to_owned(),
                                    },
                                )?;
                            }
                            return Err(error);
                        }
                    };
                    if !has_more && let Some(generation) = pending_generation {
                        #[cfg(feature = "test-support")]
                        if let Some(barrier) = &self.retention_status_write_barrier {
                            barrier.wait().await;
                            barrier.wait().await;
                        }
                        self.store.finish_pending_pool_history_retention_sweep(
                            generation,
                            PoolHistoryRetentionSweepStatus::Completed,
                        )?;
                        #[cfg(feature = "test-support")]
                        if let Some(barrier) = &self.retention_status_write_barrier {
                            barrier.wait().await;
                        }
                    }
                    let delay = if has_more {
                        AGENT_HISTORY_RETENTION_CONTINUATION_DELAY
                    } else {
                        interval
                    };
                    next_tick = tokio::time::Instant::now() + delay;
                }
                changed = stopped.changed() => {
                    changed.map_err(|_| Error::AgentHistory {
                        reason: AgentHistoryRejection::StorageUnavailable,
                    })?;
                }
            }
        }
    }
}
