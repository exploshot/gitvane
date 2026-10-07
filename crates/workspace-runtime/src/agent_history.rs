use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentRetentionPolicy, AgentRetentionSweep, AgentRunDetail,
    PoolHistoryRetentionSettings,
};
use shared_types::agent_runtime::AgentRunId;
use store::{AGENT_RETENTION_BATCH_MAX, AGENT_RUN_PAGE_LIMIT, SqlStore};
use tokio::sync::watch;

pub const AGENT_HISTORY_RETENTION_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const AGENT_HISTORY_SWEEP_BATCHES_PER_TICK: u32 = 8;
const RUN_OUTPUT_ARTIFACT_PREFIX: &str = "run-output-";
const RUN_OUTPUT_READ_BYTES: u32 = 64 * 1024;

pub struct AgentHistoryService {
    store: Arc<SqlStore>,
    app_data_dir: PathBuf,
}

pub async fn configure_pool_history_retention(
    store: Arc<SqlStore>,
    app_data_dir: Result<PathBuf>,
    settings: PoolHistoryRetentionSettings,
) -> Result<PoolHistoryRetentionSettings> {
    let root = app_data_dir?;
    let applied = store.set_pool_history_retention(settings)?;
    AgentHistoryService::new(store, root).sweep_configured_tick().await?;
    Ok(applied)
}

impl AgentHistoryService {
    pub fn new(store: Arc<SqlStore>, app_data_dir: PathBuf) -> Self {
        Self { store, app_data_dir }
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

    pub async fn run_output_text(&self, run_id: AgentRunId) -> Result<String> {
        let detail = self.detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT).await?;
        let kind = format!("{RUN_OUTPUT_ARTIFACT_PREFIX}{}", detail.run.attempt.value());
        let mut matching = detail.artifacts.iter().filter(|artifact| artifact.kind == kind);
        let artifact = matching.next().ok_or_else(|| Error::AgentHistory {
            reason: AgentHistoryRejection::ArtifactMissing { artifact_id: run_id.to_hex() },
        })?;
        if matching.next().is_some() || artifact.size_bytes > u64::from(RUN_OUTPUT_READ_BYTES) {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable });
        }
        let chunk = self.artifact_chunk(artifact.id.clone(), 0, RUN_OUTPUT_READ_BYTES).await?;
        if !chunk.eof || chunk.bytes.len() as u64 != artifact.size_bytes {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable });
        }
        String::from_utf8(chunk.bytes)
            .map_err(|_| Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })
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

    pub async fn sweep_configured_tick(&self) -> Result<()> {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
            Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
        })?;
        let now_ms = i64::try_from(elapsed.as_millis()).map_err(|_| Error::AgentHistory {
            reason: AgentHistoryRejection::StorageUnavailable,
        })?;
        for _ in 0..AGENT_HISTORY_SWEEP_BATCHES_PER_TICK {
            if !self
                .store
                .sweep_configured_agent_retention(
                    &self.app_data_dir,
                    now_ms,
                    AGENT_RETENTION_BATCH_MAX,
                )
                .await?
                .has_more
            {
                break;
            }
        }
        Ok(())
    }

    pub async fn run_retention_sweeps(
        &self,
        interval: Duration,
        mut stopped: watch::Receiver<bool>,
    ) -> Result<()> {
        if interval.is_zero() {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
        }
        let mut ticks = tokio::time::interval(interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if *stopped.borrow() {
                return Ok(());
            }
            tokio::select! {
                _ = ticks.tick() => {
                    self.sweep_configured_tick().await?;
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
