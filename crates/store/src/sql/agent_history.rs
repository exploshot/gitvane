use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentHistoryWorktreeAvailability, AgentRetentionPolicy,
    AgentRetentionSweep, AgentRunDetail,
};
use shared_types::agent_runtime::{AgentRun, AgentRunId, WorktreeDisposition};

use crate::secure_fs::{create_private_directory, create_private_staging_file};
use crate::sql::agent_runs::{AGENT_RUN_PAGE_LIMIT, AgentRunRepository};
use crate::sql::error::{sql_err, write_transaction};
use crate::sql::schema::{agent_artifacts, agent_runs};
use crate::sql::worker::SqlStore;

pub const AGENT_ARTIFACT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const AGENT_ARTIFACT_CHUNK_MAX_BYTES: u32 = 64 * 1024;
pub const AGENT_ARTIFACTS_PER_RUN_MAX: i64 = 100;
pub const AGENT_RETENTION_BATCH_MAX: u32 = 100;
pub const AGENT_ARTIFACT_ORPHAN_GRACE_MS: i64 = 60 * 60 * 1000;
const ARTIFACT_DIRECTORY: &str = "agent-artifacts";
const STAGING_SUFFIX: &str = ".stage";
const ARTIFACT_ID_BYTES: usize = 16;
const ARTIFACT_KIND_MAX_BYTES: usize = 128;
const ARTIFACT_READ_BUFFER_BYTES: usize = 8192;
const HISTORY_OPERATION: &str = "agent_history";
const HISTORY_TABLE: &str = "agent_artifacts";
const TERMINAL_COMPLETED: &str = "completed";
const TERMINAL_FAILED: &str = "failed";
const TERMINAL_CANCELLED: &str = "cancelled";

#[derive(Queryable, Insertable)]
#[diesel(table_name = agent_artifacts)]
struct ArtifactRow {
    id: String,
    run_id: String,
    step_sequence: Option<i64>,
    kind: String,
    relative_path: String,
    sha256_hex: String,
    size_bytes: i64,
    created_at_ms: i64,
    expires_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct RetainedRun {
    #[diesel(sql_type = Text)]
    run_id: String,
}

fn history_error(reason: AgentHistoryRejection) -> Error {
    Error::AgentHistory { reason }
}

fn invalid() -> Error {
    history_error(AgentHistoryRejection::InvalidRequest)
}

fn unavailable() -> Error {
    history_error(AgentHistoryRejection::StorageUnavailable)
}

fn missing(id: &str) -> Error {
    history_error(AgentHistoryRejection::ArtifactMissing { artifact_id: id.to_owned() })
}

fn digest_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn artifact_root(app_data_dir: &Path) -> Result<PathBuf> {
    if !app_data_dir.is_absolute() {
        return Err(invalid());
    }
    let root = app_data_dir.join(ARTIFACT_DIRECTORY);
    create_private_directory(&root).map_err(|_| unavailable())?;
    Ok(root)
}

fn artifact_id() -> Result<String> {
    let mut bytes = [0_u8; ARTIFACT_ID_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn valid_artifact_id(value: &str) -> bool {
    value.len() == ARTIFACT_ID_BYTES * 2
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn to_artifact(row: ArtifactRow) -> Result<AgentArtifact> {
    Ok(AgentArtifact {
        id: row.id,
        run_id: AgentRunId::try_from(row.run_id).map_err(|_| unavailable())?,
        step_sequence: row
            .step_sequence
            .map(|value| u64::try_from(value).map_err(|_| unavailable()))
            .transpose()?,
        kind: row.kind,
        sha256_hex: row.sha256_hex,
        size_bytes: u64::try_from(row.size_bytes).map_err(|_| unavailable())?,
        created_at_ms: row.created_at_ms,
        expires_at_ms: row.expires_at_ms,
    })
}

fn worktree_availability(run: &AgentRun) -> AgentHistoryWorktreeAvailability {
    if run.disposition == WorktreeDisposition::Removed {
        return AgentHistoryWorktreeAvailability::Removed;
    }
    let Some(path) = &run.worktree_path else {
        return AgentHistoryWorktreeAvailability::None;
    };
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => AgentHistoryWorktreeAvailability::Available,
        Ok(_) => AgentHistoryWorktreeAvailability::Unavailable,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            AgentHistoryWorktreeAvailability::Missing
        }
        Err(_) => AgentHistoryWorktreeAvailability::Unavailable,
    }
}

impl SqlStore {
    async fn prune_orphan_artifacts(
        &self,
        root: &Path,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<bool> {
        let cutoff = now_ms.checked_sub(AGENT_ARTIFACT_ORPHAN_GRACE_MS).ok_or_else(invalid)?;
        let mut removed = 0_u32;
        for entry in fs::read_dir(root).map_err(|_| unavailable())? {
            if removed >= batch_limit {
                break;
            }
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name().into_string().map_err(|_| unavailable())?;
            let is_staged = name.strip_suffix(STAGING_SUFFIX).is_some_and(valid_artifact_id);
            if !valid_artifact_id(&name) && !is_staged {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).map_err(|_| unavailable())?;
            let modified = metadata
                .modified()
                .map_err(|_| unavailable())?
                .duration_since(UNIX_EPOCH)
                .map_err(|_| unavailable())?;
            let modified_ms = i64::try_from(modified.as_millis()).map_err(|_| unavailable())?;
            if modified_ms >= cutoff {
                continue;
            }
            let referenced = if is_staged {
                false
            } else {
                self.call({
                    let id = name.clone();
                    move |connection| {
                        agent_artifacts::table
                            .find(id)
                            .select(agent_artifacts::id)
                            .first::<String>(connection)
                            .optional()
                            .map(|row| row.is_some())
                            .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))
                    }
                })
                .await?
            };
            if referenced {
                continue;
            }
            match fs::remove_file(entry.path()) {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(unavailable()),
            }
        }
        Ok(removed >= batch_limit)
    }

    pub async fn get_agent_run_detail(
        &self,
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
        after_artifact_id: Option<String>,
        limit: u32,
    ) -> Result<AgentRunDetail> {
        if limit == 0
            || limit > AGENT_RUN_PAGE_LIMIT
            || after_artifact_id.as_ref().is_some_and(|id| !valid_artifact_id(id))
        {
            return Err(invalid());
        }
        self.call(move |connection| {
            let run = AgentRunRepository::get(connection, run_id)?.run;
            let after_step = match after_step_sequence {
                Some(sequence) => sequence,
                None => 0,
            };
            let steps = AgentRunRepository::steps_since(connection, run_id, after_step, limit)?;
            let next_step_sequence = if steps.len() == limit as usize {
                steps.last().map(|step| step.sequence)
            } else {
                None
            };
            let mut query = agent_artifacts::table
                .filter(agent_artifacts::run_id.eq(run_id.to_hex()))
                .into_boxed();
            if let Some(after) = after_artifact_id {
                query = query.filter(agent_artifacts::id.gt(after));
            }
            let mut rows: Vec<ArtifactRow> = query
                .order(agent_artifacts::id.asc())
                .limit(i64::from(limit) + 1)
                .load(connection)
                .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
            let next_artifact_id = if rows.len() > limit as usize {
                rows.truncate(limit as usize);
                rows.last().map(|row| row.id.clone())
            } else {
                None
            };
            Ok(AgentRunDetail {
                worktree_availability: worktree_availability(&run),
                run,
                steps,
                artifacts: rows.into_iter().map(to_artifact).collect::<Result<Vec<_>>>()?,
                next_step_sequence,
                next_artifact_id,
            })
        })
        .await
    }

    pub async fn write_agent_artifact(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        step_sequence: Option<u64>,
        kind: String,
        bytes: Vec<u8>,
        created_at_ms: i64,
    ) -> Result<AgentArtifact> {
        if bytes.len() > AGENT_ARTIFACT_MAX_BYTES
            || kind.is_empty()
            || kind.len() > ARTIFACT_KIND_MAX_BYTES
            || kind.chars().any(char::is_control)
            || created_at_ms < 0
        {
            return Err(invalid());
        }
        let root = artifact_root(app_data_dir)?;
        let id = artifact_id()?;
        let staged = root.join(format!("{id}.stage"));
        let destination = root.join(&id);
        let mut file = create_private_staging_file(&staged).map_err(|_| unavailable())?;
        file.file_mut().write_all(&bytes).map_err(|_| unavailable())?;
        file.file_mut().sync_all().map_err(|_| unavailable())?;
        file.publish_as(&destination).map_err(|_| unavailable())?;
        let row = ArtifactRow {
            id: id.clone(),
            run_id: run_id.to_hex(),
            step_sequence: step_sequence
                .map(|value| i64::try_from(value).map_err(|_| invalid()))
                .transpose()?,
            kind,
            relative_path: id,
            sha256_hex: digest_hex(&bytes),
            size_bytes: i64::try_from(bytes.len()).map_err(|_| invalid())?,
            created_at_ms,
            expires_at_ms: None,
        };
        let result = self
            .call(move |connection| {
                write_transaction(connection, HISTORY_OPERATION, HISTORY_TABLE, |connection| {
                    AgentRunRepository::get(connection, run_id)?;
                    let count: i64 = agent_artifacts::table
                        .filter(agent_artifacts::run_id.eq(run_id.to_hex()))
                        .count()
                        .get_result(connection)
                        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                    if count >= AGENT_ARTIFACTS_PER_RUN_MAX {
                        return Err(invalid());
                    }
                    diesel::insert_into(agent_artifacts::table)
                        .values(&row)
                        .execute(connection)
                        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                    to_artifact(row)
                })
            })
            .await;
        match result {
            Ok(artifact) => Ok(artifact),
            Err(error) => {
                fs::remove_file(&destination).map_err(|_| unavailable())?;
                Err(error)
            }
        }
    }

    pub async fn read_agent_artifact_chunk(
        &self,
        app_data_dir: &Path,
        artifact_id: String,
        offset: u64,
        max_bytes: u32,
    ) -> Result<AgentArtifactChunk> {
        if !valid_artifact_id(&artifact_id)
            || max_bytes == 0
            || max_bytes > AGENT_ARTIFACT_CHUNK_MAX_BYTES
        {
            return Err(invalid());
        }
        let root = artifact_root(app_data_dir)?;
        let lookup = artifact_id.clone();
        let row: ArtifactRow = self
            .call(move |connection| {
                agent_artifacts::table
                    .find(lookup.clone())
                    .first(connection)
                    .optional()
                    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
                    .ok_or_else(|| missing(&lookup))
            })
            .await?;
        if row.relative_path != artifact_id {
            return Err(unavailable());
        }
        let path = root.join(&row.relative_path);
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&path).map_err(|_| missing(&artifact_id))?;
        let size = file.metadata().map_err(|_| unavailable())?.len();
        if size > AGENT_ARTIFACT_MAX_BYTES as u64
            || size != u64::try_from(row.size_bytes).map_err(|_| unavailable())?
        {
            return Err(history_error(AgentHistoryRejection::ArtifactDigestMismatch {
                artifact_id,
            }));
        }
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; ARTIFACT_READ_BUFFER_BYTES];
        loop {
            let read = file.read(&mut buffer).map_err(|_| unavailable())?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let actual: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if actual != row.sha256_hex {
            return Err(history_error(AgentHistoryRejection::ArtifactDigestMismatch {
                artifact_id,
            }));
        }
        if offset > size {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(offset)).map_err(|_| unavailable())?;
        let mut bytes = vec![0_u8; max_bytes as usize];
        let read = file.read(&mut bytes).map_err(|_| unavailable())?;
        bytes.truncate(read);
        Ok(AgentArtifactChunk { artifact_id, offset, eof: offset + read as u64 >= size, bytes })
    }

    pub async fn sweep_agent_retention(
        &self,
        app_data_dir: &Path,
        policy: AgentRetentionPolicy,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<AgentRetentionSweep> {
        if policy.terminal_run_age_ms <= 0
            || policy.max_terminal_runs == 0
            || now_ms < 0
            || batch_limit == 0
            || batch_limit > AGENT_RETENTION_BATCH_MAX
        {
            return Err(invalid());
        }
        let root = artifact_root(app_data_dir)?;
        let (removed, paths, more) = self.call(move |connection| {
            write_transaction(connection, HISTORY_OPERATION, HISTORY_TABLE, |connection| {
                let cutoff = now_ms.checked_sub(policy.terminal_run_age_ms).ok_or_else(invalid)?;
                let candidates: Vec<String> = diesel::sql_query(
                    "SELECT run_id FROM (SELECT run_id, updated_at_ms, ROW_NUMBER() OVER (ORDER BY updated_at_ms DESC, run_id DESC) AS rank FROM agent_runs WHERE state IN (?, ?, ?)) AS candidates WHERE (updated_at_ms < ? OR rank > ?) AND NOT EXISTS (SELECT 1 FROM bus_principals WHERE bus_principals.run_id = candidates.run_id) AND NOT EXISTS (SELECT 1 FROM microvm_sessions WHERE microvm_sessions.run_id = candidates.run_id) ORDER BY updated_at_ms ASC, run_id ASC LIMIT ?"
                )
                    .bind::<Text, _>(TERMINAL_COMPLETED)
                    .bind::<Text, _>(TERMINAL_FAILED)
                    .bind::<Text, _>(TERMINAL_CANCELLED)
                    .bind::<BigInt, _>(cutoff)
                    .bind::<BigInt, _>(i64::from(policy.max_terminal_runs))
                    .bind::<BigInt, _>(i64::from(batch_limit) + 1)
                    .load::<RetainedRun>(connection)
                    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
                    .into_iter().map(|row| row.run_id).collect();
                let more = candidates.len() > batch_limit as usize;
                let selected: Vec<String> = candidates.into_iter().take(batch_limit as usize).collect();
                let paths: Vec<String> = agent_artifacts::table
                    .filter(agent_artifacts::run_id.eq_any(&selected))
                    .select(agent_artifacts::relative_path)
                    .load(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                let removed = diesel::delete(agent_runs::table.filter(agent_runs::run_id.eq_any(&selected)))
                    .execute(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                Ok((removed, paths, more))
            })
        }).await?;
        for path in paths {
            if !valid_artifact_id(&path) {
                return Err(unavailable());
            }
            match fs::remove_file(root.join(path)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(unavailable()),
            }
        }
        let orphan_more = self.prune_orphan_artifacts(&root, now_ms, batch_limit).await?;
        Ok(AgentRetentionSweep {
            removed_runs: u32::try_from(removed).map_err(|_| unavailable())?,
            has_more: more || orphan_more,
        })
    }
}
