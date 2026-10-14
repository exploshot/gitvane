use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
#[cfg(unix)]
use std::{
    ffi::{CStr, OsStr},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentEgressDenial, AgentHistoryWorktreeAvailability,
    AgentRetentionPolicy, AgentRetentionSweep, AgentRunDetail,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, RunState, RunStepKind, WorktreeDisposition,
};
use shared_types::microvm::{EgressDenyReason, EgressHost};
use shared_types::user_guest_layer::UserLayerAttachment;

use crate::secure_fs::{create_private_directory, create_private_staging_file};
use crate::sql::agent_runs::{AGENT_RUN_PAGE_LIMIT, AgentRunRecord, AgentRunRepository};
use crate::sql::error::{sql_err, write_transaction};
use crate::sql::pool_history_retention;
use crate::sql::schema::{
    agent_artifacts, agent_egress_denial_overflow, agent_egress_denials, agent_run_user_layers,
    agent_runs, bus_principals, microvm_sessions,
};
use crate::sql::tables::AGENT_RUN_USER_LAYERS_TABLE;
use crate::sql::worker::SqlStore;

pub const AGENT_ARTIFACT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const AGENT_ARTIFACT_CHUNK_MAX_BYTES: u32 = 64 * 1024;
pub const AGENT_ARTIFACTS_PER_RUN_MAX: i64 = 100;
pub const AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX: i64 = 32;
pub const AGENT_RETENTION_BATCH_MAX: u32 = 100;
pub const AGENT_ARTIFACT_ORPHAN_GRACE_MS: i64 = 60 * 60 * 1000;
const ARTIFACT_DIRECTORY: &str = "agent-artifacts";
const STAGING_SUFFIX: &str = ".stage";
const ORPHAN_CURSOR_FILE: &str = ".agent-artifact-orphan-scan-cursor";
const ARTIFACT_ID_BYTES: usize = 16;
const ARTIFACT_KIND_MAX_BYTES: usize = 128;
const HISTORY_OPERATION: &str = "agent_history";
const HISTORY_TABLE: &str = "agent_artifacts";
const EGRESS_LEDGER_TABLE: &str = "agent_egress_denials";
const EGRESS_UNKNOWN_PORT: i32 = 0;
const EGRESS_COUNT_INCREMENT: i64 = 1;
const TERMINAL_COMPLETED: &str = "completed";
const TERMINAL_FAILED: &str = "failed";
const TERMINAL_CANCELLED: &str = "cancelled";
const MICROVM_STOPPED: &str = "stopped";
const MICROVM_FAILED: &str = "failed";
#[derive(Queryable)]
struct RunUserLayerRow {
    name: Option<String>,
    sha256: Option<String>,
}

pub struct AgentEgressDenialRecordInput {
    pub host: String,
    pub port: Option<u16>,
    pub reason: EgressDenyReason,
    pub seen_at_ms: i64,
}

pub struct AgentArtifactWriteInput {
    pub kind: String,
    pub bytes: Vec<u8>,
    pub created_at_ms: i64,
}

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

#[derive(Queryable, Insertable, AsChangeset)]
#[diesel(table_name = agent_egress_denials)]
struct EgressDenialRow {
    run_id: String,
    host: String,
    port: i32,
    reason: String,
    count: i64,
    first_seen_at_ms: i64,
    last_seen_at_ms: i64,
}

#[derive(Queryable, Insertable, AsChangeset)]
#[diesel(table_name = agent_egress_denial_overflow)]
struct EgressOverflowRow {
    run_id: String,
    count: i64,
}

#[derive(QueryableByName)]
struct RetainedRun {
    #[diesel(sql_type = Text)]
    run_id: String,
}

#[derive(QueryableByName)]
struct RetainedBinding {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
}

#[derive(QueryableByName)]
struct RetainedSample {
    #[diesel(sql_type = BigInt)]
    id: i64,
}

#[cfg(unix)]
struct ArtifactDirectory(*mut libc::DIR);

#[cfg(unix)]
struct ArtifactScan {
    names: Vec<String>,
    next_offset: libc::c_long,
    more: bool,
}

#[cfg(unix)]
impl ArtifactDirectory {
    fn open(root: &Path, offset: libc::c_long) -> Result<Self> {
        let path =
            std::ffi::CString::new(root.as_os_str().as_bytes()).map_err(|_| unavailable())?;
        let directory = unsafe { libc::opendir(path.as_ptr()) };
        if directory.is_null() {
            return Err(unavailable());
        }
        if offset > 0 {
            unsafe { libc::seekdir(directory, offset) };
        }
        Ok(Self(directory))
    }

    fn next(&mut self) -> Option<(std::ffi::OsString, libc::c_long)> {
        let entry = unsafe { libc::readdir(self.0) };
        if entry.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        let offset = unsafe { libc::telldir(self.0) };
        Some((std::ffi::OsString::from_vec(name.to_bytes().to_vec()), offset))
    }
}

#[cfg(unix)]
impl Drop for ArtifactDirectory {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(unix)]
fn scan_artifact_names(
    root: &Path,
    offset: libc::c_long,
    batch_limit: u32,
) -> Result<ArtifactScan> {
    let mut directory = ArtifactDirectory::open(root, offset)?;
    let mut next_offset = offset;
    let mut names = Vec::new();
    while names.len() < batch_limit as usize {
        let Some((filename, position)) = directory.next() else {
            return Ok(ArtifactScan { names, next_offset: 0, more: false });
        };
        next_offset = position;
        if filename.as_os_str() == OsStr::new(".") || filename.as_os_str() == OsStr::new("..") {
            continue;
        }
        names.push(filename.into_string().map_err(|_| unavailable())?);
    }
    Ok(ArtifactScan { names, next_offset, more: true })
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

fn to_egress_denial(row: EgressDenialRow) -> Result<AgentEgressDenial> {
    let port = match row.port {
        EGRESS_UNKNOWN_PORT => None,
        value => Some(u16::try_from(value).map_err(|_| unavailable())?),
    };
    Ok(AgentEgressDenial {
        host: row.host,
        port,
        reason: serde_json::from_str(&row.reason).map_err(|_| unavailable())?,
        count: u64::try_from(row.count).map_err(|_| unavailable())?,
        first_seen_at_ms: row.first_seen_at_ms,
        last_seen_at_ms: row.last_seen_at_ms,
    })
}

fn increment_count(count: i64) -> Result<i64> {
    if count < EGRESS_COUNT_INCREMENT {
        return Err(unavailable());
    }
    Ok(count.saturating_add(EGRESS_COUNT_INCREMENT))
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
    pub async fn agent_artifact_run_id(&self, artifact_id: String) -> Result<AgentRunId> {
        if !valid_artifact_id(&artifact_id) {
            return Err(invalid());
        }
        self.call(move |connection| {
            let run_id = agent_artifacts::table
                .find(artifact_id.clone())
                .select(agent_artifacts::run_id)
                .first::<String>(connection)
                .optional()
                .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
                .ok_or_else(|| missing(&artifact_id))?;
            AgentRunId::try_from(run_id).map_err(|_| unavailable())
        })
        .await
    }

    async fn prune_orphan_artifacts(
        &self,
        root: &Path,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<bool> {
        let cutoff = now_ms.checked_sub(AGENT_ARTIFACT_ORPHAN_GRACE_MS).ok_or_else(invalid)?;
        let cursor_root = root.parent().ok_or_else(unavailable)?;
        let cursor_path = cursor_root.join(ORPHAN_CURSOR_FILE);
        let offset = match fs::read_to_string(&cursor_path) {
            Ok(value) => value.parse::<libc::c_long>().map_err(|_| unavailable())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(_) => return Err(unavailable()),
        };
        let ArtifactScan { names, next_offset, more } =
            scan_artifact_names(root, offset, batch_limit)?;
        let staging = cursor_root.join(format!("{ORPHAN_CURSOR_FILE}{STAGING_SUFFIX}"));
        match fs::remove_file(&staging) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unavailable()),
        }
        let mut file = create_private_staging_file(&staging).map_err(|_| unavailable())?;
        write!(file.file_mut(), "{next_offset}").map_err(|_| unavailable())?;
        file.file_mut().sync_all().map_err(|_| unavailable())?;
        file.validate().map_err(|_| unavailable())?;
        fs::rename(&staging, &cursor_path).map_err(|_| unavailable())?;
        drop(file);
        for name in names {
            let is_staged = name.strip_suffix(STAGING_SUFFIX).is_some_and(valid_artifact_id);
            if !valid_artifact_id(&name) && !is_staged {
                continue;
            }
            let path = root.join(&name);
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(unavailable()),
            };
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
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(unavailable()),
            }
        }
        Ok(more)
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
            let steps =
                AgentRunRepository::steps_since(connection, run_id, after_step_sequence, limit)?;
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
            let denial_rows: Vec<EgressDenialRow> = agent_egress_denials::table
                .filter(agent_egress_denials::run_id.eq(run_id.to_hex()))
                .order((
                    agent_egress_denials::first_seen_at_ms.asc(),
                    agent_egress_denials::host.asc(),
                ))
                .limit(AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX + 1)
                .load(connection)
                .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
            if denial_rows.len() > AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX as usize {
                return Err(unavailable());
            }
            let overflow: Option<EgressOverflowRow> = agent_egress_denial_overflow::table
                .find(run_id.to_hex())
                .first(connection)
                .optional()
                .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
            let attached: Option<RunUserLayerRow> = microvm_sessions::table
                .left_join(agent_run_user_layers::table)
                .filter(microvm_sessions::run_id.eq(run_id.to_hex()))
                .order((
                    microvm_sessions::created_at_ms.desc(),
                    microvm_sessions::session_id.desc(),
                ))
                .select((
                    agent_run_user_layers::name.nullable(),
                    agent_run_user_layers::sha256.nullable(),
                ))
                .first(connection)
                .optional()
                .map_err(sql_err(HISTORY_OPERATION, AGENT_RUN_USER_LAYERS_TABLE))?;
            let user_layer = match attached {
                Some(RunUserLayerRow { name: Some(name), sha256: Some(sha256) }) => {
                    let attachment = UserLayerAttachment { name, sha256 };
                    attachment.validate().map_err(|_| unavailable())?;
                    Some(attachment)
                }
                Some(RunUserLayerRow { name: None, sha256: None }) | None => None,
                _ => return Err(unavailable()),
            };
            Ok(AgentRunDetail {
                worktree_availability: worktree_availability(&run),
                run,
                user_layer,
                steps,
                artifacts: rows.into_iter().map(to_artifact).collect::<Result<Vec<_>>>()?,
                next_step_sequence,
                next_artifact_id,
                egress_denials: denial_rows
                    .into_iter()
                    .map(to_egress_denial)
                    .collect::<Result<Vec<_>>>()?,
                egress_denial_overflow: match overflow {
                    Some(row) => u64::try_from(row.count).map_err(|_| unavailable())?,
                    None => 0,
                },
            })
        })
        .await
    }

    pub async fn record_agent_egress_denial(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        input: AgentEgressDenialRecordInput,
    ) -> Result<()> {
        let AgentEgressDenialRecordInput { host, port, reason, seen_at_ms } = input;
        if seen_at_ms < 0
            || EgressHost::try_from(host.clone()).is_err()
            || port.is_some_and(|value| i32::from(value) == EGRESS_UNKNOWN_PORT)
            || step.kind != RunStepKind::EgressDenied
            || step.run_id != run_id
            || next.run.run_id != run_id
        {
            return Err(invalid());
        }
        let port = match port {
            Some(value) => i32::from(value),
            None => EGRESS_UNKNOWN_PORT,
        };
        let reason = serde_json::to_string(&reason).map_err(|_| invalid())?;
        self.call(move |connection| {
            write_transaction(connection, HISTORY_OPERATION, EGRESS_LEDGER_TABLE, |connection| {
                let current = AgentRunRepository::get(connection, run_id)?;
                if current.run.revision != revision {
                    return Err(Error::AgentRun {
                        reason: shared_errors::AgentRunError::RevisionConflict {
                            run_id: run_id.to_hex(),
                        },
                    });
                }
                if current.run.state != RunState::Running {
                    return Err(invalid());
                }
                let key = (run_id.to_hex(), host.clone(), port, reason.clone());
                let existing: Option<EgressDenialRow> = agent_egress_denials::table
                    .find(key.clone())
                    .first(connection)
                    .optional()
                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                if let Some(mut row) = existing {
                    row.count = increment_count(row.count)?;
                    row.last_seen_at_ms = row.last_seen_at_ms.max(seen_at_ms);
                    diesel::update(agent_egress_denials::table.find(key))
                        .set(&row)
                        .execute(connection)
                        .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                    AgentRunRepository::transition_in_transaction(
                        connection, run_id, revision, &next, &step,
                    )?;
                    return Ok(());
                }
                let count: i64 = agent_egress_denials::table
                    .filter(agent_egress_denials::run_id.eq(run_id.to_hex()))
                    .count()
                    .get_result(connection)
                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                if count >= AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX {
                    let existing: Option<EgressOverflowRow> = agent_egress_denial_overflow::table
                        .find(run_id.to_hex())
                        .first(connection)
                        .optional()
                        .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                    match existing {
                        Some(mut row) => {
                            row.count = increment_count(row.count)?;
                            diesel::update(
                                agent_egress_denial_overflow::table.find(run_id.to_hex()),
                            )
                            .set(&row)
                            .execute(connection)
                            .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                        }
                        None => {
                            diesel::insert_into(agent_egress_denial_overflow::table)
                                .values(EgressOverflowRow {
                                    run_id: run_id.to_hex(),
                                    count: EGRESS_COUNT_INCREMENT,
                                })
                                .execute(connection)
                                .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                        }
                    }
                    AgentRunRepository::transition_in_transaction(
                        connection, run_id, revision, &next, &step,
                    )?;
                    return Ok(());
                }
                AgentRunRepository::transition_in_transaction(
                    connection, run_id, revision, &next, &step,
                )?;
                diesel::insert_into(agent_egress_denials::table)
                    .values(EgressDenialRow {
                        run_id: run_id.to_hex(),
                        host,
                        port,
                        reason,
                        count: EGRESS_COUNT_INCREMENT,
                        first_seen_at_ms: seen_at_ms,
                        last_seen_at_ms: seen_at_ms,
                    })
                    .execute(connection)
                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_LEDGER_TABLE))?;
                Ok(())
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
        self.write_agent_artifact_record(
            app_data_dir,
            run_id,
            step_sequence,
            AgentArtifactWriteInput { kind, bytes, created_at_ms },
            None,
        )
        .await
    }

    pub async fn write_agent_artifact_with_transition(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        input: AgentArtifactWriteInput,
    ) -> Result<AgentArtifact> {
        self.write_agent_artifact_record(
            app_data_dir,
            run_id,
            Some(step.sequence),
            input,
            Some((revision, next, step)),
        )
        .await
    }

    async fn write_agent_artifact_record(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        step_sequence: Option<u64>,
        input: AgentArtifactWriteInput,
        transition: Option<(u64, AgentRunRecord, AgentRunStep)>,
    ) -> Result<AgentArtifact> {
        let AgentArtifactWriteInput { kind, bytes, created_at_ms } = input;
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
        let staged = root.join(format!("{id}{STAGING_SUFFIX}"));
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
                    if let Some((revision, next, step)) = transition {
                        AgentRunRepository::transition_in_transaction(
                            connection, run_id, revision, &next, &step,
                        )?;
                    } else {
                        AgentRunRepository::get(connection, run_id)?;
                    }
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
        let file = options.open(&path).map_err(|_| missing(&artifact_id))?;
        let size = file.metadata().map_err(|_| unavailable())?.len();
        if size > AGENT_ARTIFACT_MAX_BYTES as u64
            || size != u64::try_from(row.size_bytes).map_err(|_| unavailable())?
        {
            return Err(history_error(AgentHistoryRejection::ArtifactDigestMismatch {
                artifact_id,
            }));
        }
        let mut verified = Vec::with_capacity(size as usize);
        file.take(AGENT_ARTIFACT_MAX_BYTES as u64 + 1)
            .read_to_end(&mut verified)
            .map_err(|_| unavailable())?;
        let actual = digest_hex(&verified);
        if verified.len() as u64 != size || actual != row.sha256_hex {
            return Err(history_error(AgentHistoryRejection::ArtifactDigestMismatch {
                artifact_id,
            }));
        }
        if offset > size {
            return Err(invalid());
        }
        let start = usize::try_from(offset).map_err(|_| invalid())?;
        let end = start.saturating_add(max_bytes as usize).min(verified.len());
        let bytes = verified[start..end].to_vec();
        Ok(AgentArtifactChunk { artifact_id, offset, eof: end == verified.len(), bytes })
    }

    pub async fn sweep_agent_retention(
        &self,
        app_data_dir: &Path,
        policy: AgentRetentionPolicy,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<AgentRetentionSweep> {
        self.sweep_agent_retention_inner(app_data_dir, Some(policy), now_ms, batch_limit).await
    }

    pub async fn sweep_configured_agent_retention(
        &self,
        app_data_dir: &Path,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<AgentRetentionSweep> {
        self.sweep_agent_retention_inner(app_data_dir, None, now_ms, batch_limit).await
    }

    async fn sweep_agent_retention_inner(
        &self,
        app_data_dir: &Path,
        policy: Option<AgentRetentionPolicy>,
        now_ms: i64,
        batch_limit: u32,
    ) -> Result<AgentRetentionSweep> {
        if policy
            .is_some_and(|policy| policy.terminal_run_age_ms <= 0 || policy.max_terminal_runs == 0)
            || now_ms < 0
            || batch_limit == 0
            || batch_limit > AGENT_RETENTION_BATCH_MAX
        {
            return Err(invalid());
        }
        let root = artifact_root(app_data_dir)?;
        let (removed, paths, more, binding_more, sample_more) = self.call(move |connection| {
            write_transaction(connection, HISTORY_OPERATION, HISTORY_TABLE, |connection| {
                let settings = pool_history_retention::load_on_connection(connection)?;
                let policy = match policy {
                    Some(policy) => policy,
                    None => settings.run_policy(),
                };
                let cutoff = now_ms.checked_sub(policy.terminal_run_age_ms).ok_or_else(invalid)?;
                let candidates: Vec<String> = diesel::sql_query(
                    "SELECT run_id FROM (SELECT r.run_id, r.updated_at_ms, ROW_NUMBER() OVER (ORDER BY r.updated_at_ms DESC, r.run_id DESC) AS rank FROM agent_runs r WHERE r.state IN (?, ?, ?) AND NOT EXISTS (SELECT 1 FROM model_account_pool_state pool, json_each(pool.state_json, '$.leases') lease WHERE lease.key = r.run_id)) AS candidates WHERE (updated_at_ms < ? OR rank > ?) AND NOT EXISTS (SELECT 1 FROM microvm_sessions WHERE microvm_sessions.run_id = candidates.run_id AND (microvm_sessions.state NOT IN (?, ?) OR EXISTS (SELECT 1 FROM microvm_residue WHERE microvm_residue.session_id = microvm_sessions.session_id))) ORDER BY updated_at_ms ASC, run_id ASC LIMIT ?"
                )
                    .bind::<Text, _>(TERMINAL_COMPLETED)
                    .bind::<Text, _>(TERMINAL_FAILED)
                    .bind::<Text, _>(TERMINAL_CANCELLED)
                    .bind::<BigInt, _>(cutoff)
                    .bind::<BigInt, _>(i64::from(policy.max_terminal_runs))
                    .bind::<Text, _>(MICROVM_STOPPED)
                    .bind::<Text, _>(MICROVM_FAILED)
                    .bind::<BigInt, _>(i64::from(batch_limit) + 1)
                    .load::<RetainedRun>(connection)
                    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
                    .into_iter().map(|row| row.run_id).collect();
                let mut more = candidates.len() > batch_limit as usize;
                let mut binding_budget = batch_limit as usize;
                let mut selected = Vec::new();
                for candidate in candidates.into_iter().take(batch_limit as usize) {
                    let bindings: Vec<RetainedBinding> = diesel::sql_query(
                        "SELECT run_id, generation FROM model_pool_bindings WHERE run_id = ? ORDER BY generation ASC LIMIT ?",
                    )
                    .bind::<Text, _>(candidate.clone())
                    .bind::<BigInt, _>(i64::try_from(binding_budget + 1).map_err(|_| unavailable())?)
                    .load(connection)
                    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                    let incomplete = bindings.len() > binding_budget;
                    for binding in bindings.into_iter().take(binding_budget) {
                        diesel::sql_query("DELETE FROM model_pool_bindings WHERE run_id = ? AND generation = ?")
                            .bind::<Text, _>(binding.run_id)
                            .bind::<BigInt, _>(binding.generation)
                            .execute(connection)
                            .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                        binding_budget -= 1;
                    }
                    if incomplete {
                        more = true;
                        break;
                    }
                    selected.push(candidate);
                }
                let paths: Vec<String> = agent_artifacts::table
                    .filter(agent_artifacts::run_id.eq_any(&selected))
                    .select(agent_artifacts::relative_path)
                    .load(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                diesel::update(bus_principals::table.filter(bus_principals::run_id.eq_any(&selected)))
                    .set((
                        bus_principals::run_id.eq::<Option<String>>(None),
                        bus_principals::retired_at_ms.eq(Some(now_ms)),
                    ))
                    .execute(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                diesel::delete(microvm_sessions::table.filter(microvm_sessions::run_id.eq_any(&selected)))
                    .execute(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                let removed = diesel::delete(agent_runs::table.filter(agent_runs::run_id.eq_any(&selected)))
                    .execute(connection).map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                let binding_more = {
                    let binding_cutoff = match settings.binding_age_ms {
                        Some(age) => now_ms.checked_sub(age).ok_or_else(invalid)?,
                        None => 0,
                    };
                    let max_bindings = match settings.max_bindings {
                        Some(count) => i64::from(count),
                        None => i64::MAX,
                    };
                    let bindings: Vec<RetainedBinding> = diesel::sql_query(
                        "SELECT run_id, generation FROM (SELECT b.run_id, b.generation, b.released_at_ms, COALESCE(b.released_at_ms, r.updated_at_ms) AS observed_at_ms, ROW_NUMBER() OVER (PARTITION BY b.released_at_ms IS NULL ORDER BY b.released_at_ms DESC, b.run_id DESC, b.generation DESC) AS rank FROM model_pool_bindings b LEFT JOIN agent_runs r ON r.run_id = b.run_id WHERE (b.released_at_ms IS NOT NULL OR r.run_id IS NULL OR r.state IN (?, ?, ?)) AND NOT EXISTS (SELECT 1 FROM model_account_pool_state pool, json_each(pool.state_json, '$.leases') lease WHERE lease.key = b.run_id AND json_extract(lease.value, '$.generation') = b.generation)) AS candidates WHERE released_at_ms IS NULL OR released_at_ms < ? OR rank > ? ORDER BY observed_at_ms ASC, run_id ASC, generation ASC LIMIT ?",
                    )
                    .bind::<Text, _>(TERMINAL_COMPLETED)
                    .bind::<Text, _>(TERMINAL_FAILED)
                    .bind::<Text, _>(TERMINAL_CANCELLED)
                    .bind::<BigInt, _>(binding_cutoff)
                    .bind::<BigInt, _>(max_bindings)
                    .bind::<BigInt, _>(i64::try_from(binding_budget + 1).map_err(|_| unavailable())?)
                    .load(connection)
                    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                    let more = bindings.len() > binding_budget;
                    for binding in bindings.into_iter().take(binding_budget) {
                        diesel::sql_query("DELETE FROM model_pool_bindings WHERE run_id = ? AND generation = ?")
                            .bind::<Text, _>(binding.run_id)
                            .bind::<BigInt, _>(binding.generation)
                            .execute(connection)
                            .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                    }
                    more
                };
                let samples: Vec<RetainedSample> = diesel::sql_query(
                    "SELECT id FROM model_pool_capacity_samples WHERE id NOT IN (SELECT id FROM model_pool_capacity_samples ORDER BY id DESC LIMIT ?) ORDER BY id ASC LIMIT ?",
                )
                .bind::<BigInt, _>(i64::from(settings.capacity_sample_limit))
                .bind::<BigInt, _>(i64::from(batch_limit) + 1)
                .load(connection)
                .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                let sample_more = samples.len() > batch_limit as usize;
                for sample in samples.into_iter().take(batch_limit as usize) {
                    diesel::sql_query("DELETE FROM model_pool_capacity_samples WHERE id = ?")
                        .bind::<BigInt, _>(sample.id)
                        .execute(connection)
                        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                }
                Ok((removed, paths, more, binding_more, sample_more))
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
            has_more: more || binding_more || sample_more || orphan_more,
        })
    }
}
