use std::collections::{HashMap, HashSet};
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
use sha2::{Digest, Sha256};
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentEgressAllowed, AgentEgressDenial,
    AgentHistoryWorktreeAvailability, AgentRetentionPolicy, AgentRetentionSweep, AgentRunDetail,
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
    agent_artifacts, agent_egress_allowed, agent_egress_allowed_overflow,
    agent_egress_denial_overflow, agent_egress_denials, agent_run_user_layers, agent_runs,
    bus_principals, microvm_residue, microvm_sessions, model_account_pool_state,
    model_pool_bindings, model_pool_capacity_samples,
};
use crate::sql::tables::AGENT_RUN_USER_LAYERS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub const AGENT_ARTIFACT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const AGENT_ARTIFACT_CHUNK_MAX_BYTES: u32 = 64 * 1024;
pub const AGENT_ARTIFACTS_PER_RUN_MAX: i64 = 100;
const AGENT_FAILURE_ARTIFACT_RESERVE: i64 = 5;
pub const AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX: i64 = 32;
pub const AGENT_EGRESS_ALLOWED_PER_RUN_MAX: i64 = 32;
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
const EGRESS_ALLOWED_TABLE: &str = "agent_egress_allowed";
const EGRESS_UNKNOWN_PORT: i32 = 0;
const EGRESS_COUNT_INCREMENT: i64 = 1;
const HTTP_STATUS_MIN: u16 = 100;
const HTTP_STATUS_MAX: u16 = 599;
const TERMINAL_COMPLETED: &str = "completed";
const TERMINAL_FAILED: &str = "failed";
const TERMINAL_CANCELLED: &str = "cancelled";
const MICROVM_STOPPED: &str = "stopped";
const MICROVM_FAILED: &str = "failed";
const POOL_LEASES_KEY: &str = "leases";
const POOL_LEASE_GENERATION_KEY: &str = "generation";
const TERMINAL_RUN_STATES: [&str; 3] = [TERMINAL_COMPLETED, TERMINAL_FAILED, TERMINAL_CANCELLED];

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

pub struct AgentEgressAllowedRecordInput {
    pub host: String,
    pub status: u16,
    pub elapsed_ms: u64,
    pub observed_at_ms: i64,
}

pub struct AgentArtifactWriteInput {
    pub kind: String,
    pub bytes: Vec<u8>,
    pub created_at_ms: i64,
}

#[derive(Debug, Queryable, Insertable)]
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

#[derive(Queryable, Insertable)]
#[diesel(table_name = agent_egress_allowed)]
struct EgressAllowedRow {
    run_id: String,
    sequence: i64,
    host: String,
    status: i32,
    elapsed_ms: i64,
    observed_at_ms: i64,
}

#[derive(Queryable, Insertable, AsChangeset)]
#[diesel(table_name = agent_egress_allowed_overflow)]
struct EgressAllowedOverflowRow {
    run_id: String,
    count: i64,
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

fn to_egress_allowed(row: EgressAllowedRow) -> Result<AgentEgressAllowed> {
    Ok(AgentEgressAllowed {
        host: row.host,
        status: u16::try_from(row.status).map_err(|_| unavailable())?,
        elapsed_ms: u64::try_from(row.elapsed_ms).map_err(|_| unavailable())?,
        observed_at_ms: row.observed_at_ms,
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

struct RetentionLeases {
    runs: HashSet<String>,
    generations: HashSet<(String, i64)>,
}

#[derive(Debug)]
struct PlannedRun {
    run_id: String,
    generations: Vec<i64>,
    complete: bool,
}

#[derive(Debug)]
struct BindingCandidate {
    run_id: String,
    generation: i64,
    released: bool,
}

#[derive(Debug)]
struct RetentionPlan {
    runs: Vec<PlannedRun>,
    bindings: Vec<BindingCandidate>,
    samples: Vec<i64>,
    more: bool,
    binding_more: bool,
    sample_more: bool,
}

struct RetentionApplied {
    removed: usize,
    paths: Vec<String>,
    more: bool,
    binding_more: bool,
    sample_more: bool,
}

type ReleasedAnchor = (i64, String, i64);
type RunAnchor = (i64, String);
type BindingRow = (String, i64, Option<i64>);
type BindingKey = (String, i64);

fn retention_leases(connection: &mut diesel::SqliteConnection) -> Result<RetentionLeases> {
    let states: Vec<String> = model_account_pool_state::table
        .select(model_account_pool_state::state_json)
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    let mut runs = HashSet::new();
    let mut generations = HashSet::new();
    for state in states {
        let value: serde_json::Value = serde_json::from_str(&state).map_err(|_| unavailable())?;
        let entries = value
            .get(POOL_LEASES_KEY)
            .and_then(serde_json::Value::as_object)
            .ok_or_else(unavailable)?;
        for (run_id, lease) in entries {
            if let Some(generation) =
                lease.get(POOL_LEASE_GENERATION_KEY).and_then(serde_json::Value::as_i64)
            {
                generations.insert((run_id.clone(), generation));
            }
            runs.insert(run_id.clone());
        }
    }
    Ok(RetentionLeases { runs, generations })
}

fn run_blocked_by_microvm(connection: &mut diesel::SqliteConnection, run_id: &str) -> Result<bool> {
    Ok(microvm_sessions::table
        .filter(microvm_sessions::run_id.eq(run_id))
        .filter(
            microvm_sessions::state
                .ne_all([MICROVM_STOPPED, MICROVM_FAILED])
                .or(microvm_sessions::session_id
                    .eq_any(microvm_residue::table.select(microvm_residue::session_id))),
        )
        .count()
        .get_result::<i64>(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
        > 0)
}

fn terminal_run_page(
    connection: &mut diesel::SqliteConnection,
    leased_runs: &[&str],
    after: Option<&RunAnchor>,
    page_size: i64,
) -> Result<Vec<(String, i64)>> {
    let mut query = agent_runs::table
        .filter(agent_runs::state.eq_any(TERMINAL_RUN_STATES))
        .filter(agent_runs::run_id.ne_all(leased_runs.to_vec()))
        .into_boxed::<diesel::sqlite::Sqlite>();
    if let Some((updated_at, run_id)) = after {
        query = query.filter(agent_runs::updated_at_ms.ge(*updated_at)).filter(
            agent_runs::updated_at_ms.gt(*updated_at).or(agent_runs::updated_at_ms
                .eq(*updated_at)
                .and(agent_runs::run_id.gt(run_id.as_str()))),
        );
    }
    query
        .order((agent_runs::updated_at_ms.asc(), agent_runs::run_id.asc()))
        .limit(page_size)
        .select((agent_runs::run_id, agent_runs::updated_at_ms))
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))
}

fn retained_run_candidates(
    connection: &mut diesel::SqliteConnection,
    leases: &RetentionLeases,
    cutoff: i64,
    max_runs: u32,
    batch_limit: u32,
) -> Result<Vec<String>> {
    let leased_runs: Vec<&str> = leases.runs.iter().map(String::as_str).collect();
    let total = agent_runs::table
        .filter(agent_runs::state.eq_any(TERMINAL_RUN_STATES))
        .filter(agent_runs::run_id.ne_all(leased_runs.clone()))
        .count()
        .get_result::<i64>(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    let overflow = total.saturating_sub(i64::from(max_runs));
    let page_size = i64::from(batch_limit) + 1;
    let wanted = usize::try_from(page_size).map_err(|_| unavailable())?;
    let mut position = 0_i64;
    let mut after: Option<RunAnchor> = None;
    let mut candidates = Vec::new();
    'pages: loop {
        let rows = terminal_run_page(connection, &leased_runs, after.as_ref(), page_size)?;
        let exhausted = rows.len() < wanted;
        for (run_id, updated_at) in rows {
            after = Some((updated_at, run_id.clone()));
            let in_overflow = position < overflow;
            position = position.checked_add(1).ok_or_else(unavailable)?;
            if !in_overflow && updated_at >= cutoff {
                break 'pages;
            }
            if !run_blocked_by_microvm(connection, &run_id)? {
                candidates.push(run_id);
            }
            if candidates.len() >= wanted {
                break 'pages;
            }
        }
        if exhausted {
            break;
        }
    }
    Ok(candidates)
}

fn released_binding_page(
    connection: &mut diesel::SqliteConnection,
    after: Option<&ReleasedAnchor>,
    page_size: i64,
) -> Result<Vec<BindingRow>> {
    let mut query = model_pool_bindings::table
        .filter(model_pool_bindings::released_at_ms.is_not_null())
        .into_boxed::<diesel::sqlite::Sqlite>();
    if let Some((released_at, run_id, generation)) = after {
        query = query.filter(model_pool_bindings::released_at_ms.ge(*released_at)).filter(
            model_pool_bindings::released_at_ms.gt(*released_at).or(
                model_pool_bindings::released_at_ms.eq(*released_at).and(
                    model_pool_bindings::run_id.gt(run_id.as_str()).or(model_pool_bindings::run_id
                        .eq(run_id.as_str())
                        .and(model_pool_bindings::generation.gt(*generation))),
                ),
            ),
        );
    }
    query
        .order((
            model_pool_bindings::released_at_ms.asc(),
            model_pool_bindings::run_id.asc(),
            model_pool_bindings::generation.asc(),
        ))
        .limit(page_size)
        .select((
            model_pool_bindings::run_id,
            model_pool_bindings::generation,
            model_pool_bindings::released_at_ms,
        ))
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))
}

fn released_overflow(
    connection: &mut diesel::SqliteConnection,
    excluded: &HashSet<BindingKey>,
    max_bindings: i64,
) -> Result<i64> {
    if max_bindings == i64::MAX {
        return Ok(0);
    }
    let mut total = model_pool_bindings::table
        .filter(model_pool_bindings::released_at_ms.is_not_null())
        .count()
        .get_result::<i64>(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    let mut generations_by_run: HashMap<&str, Vec<i64>> = HashMap::new();
    for (run_id, generation) in excluded {
        generations_by_run.entry(run_id.as_str()).or_default().push(*generation);
    }
    for (run_id, generations) in generations_by_run {
        let present = model_pool_bindings::table
            .filter(model_pool_bindings::run_id.eq(run_id))
            .filter(model_pool_bindings::generation.eq_any(generations))
            .filter(model_pool_bindings::released_at_ms.is_not_null())
            .count()
            .get_result::<i64>(connection)
            .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
        total = total.checked_sub(present).ok_or_else(unavailable)?;
    }
    Ok(total.saturating_sub(max_bindings))
}

fn released_binding_candidates(
    connection: &mut diesel::SqliteConnection,
    excluded: &HashSet<BindingKey>,
    cutoff: i64,
    max_bindings: i64,
    limit: usize,
) -> Result<Vec<(BindingCandidate, Option<i64>)>> {
    let overflow = released_overflow(connection, excluded, max_bindings)?;
    let page_size = i64::try_from(limit).map_err(|_| unavailable())?;
    let mut position = 0_i64;
    let mut after: Option<ReleasedAnchor> = None;
    let mut group = Vec::new();
    'pages: loop {
        let rows = released_binding_page(connection, after.as_ref(), page_size)?;
        let exhausted = rows.len() < limit;
        for (run_id, generation, released_at) in rows {
            let released_at = released_at.ok_or_else(unavailable)?;
            after = Some((released_at, run_id.clone(), generation));
            let key = (run_id, generation);
            if excluded.contains(&key) {
                continue;
            }
            let in_overflow = position < overflow;
            if !in_overflow && released_at >= cutoff {
                break 'pages;
            }
            position = position.checked_add(1).ok_or_else(unavailable)?;
            let (run_id, generation) = key;
            group
                .push((BindingCandidate { run_id, generation, released: true }, Some(released_at)));
            if group.len() >= limit {
                break 'pages;
            }
        }
        if exhausted {
            break;
        }
    }
    Ok(group)
}

fn unreleased_binding_candidates(
    connection: &mut diesel::SqliteConnection,
    excluded: &HashSet<BindingKey>,
    limit: usize,
) -> Result<Vec<(BindingCandidate, Option<i64>)>> {
    let page_size =
        i64::try_from(limit.saturating_add(excluded.len())).map_err(|_| unavailable())?;
    let rows: Vec<BindingRow> = model_pool_bindings::table
        .left_join(agent_runs::table.on(model_pool_bindings::run_id.eq(agent_runs::run_id)))
        .filter(model_pool_bindings::released_at_ms.is_null())
        .filter(
            agent_runs::run_id
                .is_null()
                .or(agent_runs::state.nullable().eq_any(TERMINAL_RUN_STATES)),
        )
        .order((
            agent_runs::updated_at_ms.asc(),
            model_pool_bindings::run_id.asc(),
            model_pool_bindings::generation.asc(),
        ))
        .limit(page_size)
        .select((
            model_pool_bindings::run_id,
            model_pool_bindings::generation,
            agent_runs::updated_at_ms.nullable(),
        ))
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    Ok(rows
        .into_iter()
        .filter(|(run_id, generation, _)| !excluded.contains(&(run_id.clone(), *generation)))
        .take(limit)
        .map(|(run_id, generation, updated_at)| {
            (BindingCandidate { run_id, generation, released: false }, updated_at)
        })
        .collect())
}

fn retained_binding_candidates(
    connection: &mut diesel::SqliteConnection,
    excluded: &HashSet<BindingKey>,
    cutoff: i64,
    max_bindings: i64,
    limit: usize,
) -> Result<Vec<BindingCandidate>> {
    let mut candidates = unreleased_binding_candidates(connection, excluded, limit)?;
    candidates.extend(released_binding_candidates(
        connection,
        excluded,
        cutoff,
        max_bindings,
        limit,
    )?);
    candidates.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.0.run_id.cmp(&b.0.run_id))
            .then_with(|| a.0.generation.cmp(&b.0.generation))
    });
    Ok(candidates.into_iter().take(limit).map(|(candidate, _)| candidate).collect())
}

fn plan_retention(
    connection: &mut diesel::SqliteConnection,
    policy: Option<AgentRetentionPolicy>,
    now_ms: i64,
    batch_limit: u32,
) -> Result<RetentionPlan> {
    let settings = pool_history_retention::load_on_connection(connection)?;
    let policy = match policy {
        Some(policy) => policy,
        None => settings.run_policy(),
    };
    let cutoff = now_ms.checked_sub(policy.terminal_run_age_ms).ok_or_else(invalid)?;
    let leases = retention_leases(connection)?;
    let candidates = retained_run_candidates(
        connection,
        &leases,
        cutoff,
        policy.max_terminal_runs,
        batch_limit,
    )?;
    let batch = batch_limit as usize;
    let mut more = candidates.len() > batch;
    let mut binding_budget = batch;
    let mut runs = Vec::new();
    for candidate in candidates.into_iter().take(batch) {
        let generations: Vec<i64> = model_pool_bindings::table
            .filter(model_pool_bindings::run_id.eq(&candidate))
            .order(model_pool_bindings::generation.asc())
            .limit(i64::try_from(binding_budget + 1).map_err(|_| unavailable())?)
            .select(model_pool_bindings::generation)
            .load(connection)
            .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
        let complete = generations.len() <= binding_budget;
        let taken: Vec<i64> = generations.into_iter().take(binding_budget).collect();
        binding_budget -= taken.len();
        runs.push(PlannedRun { run_id: candidate, generations: taken, complete });
        if !complete {
            more = true;
            break;
        }
    }
    let mut excluded = leases.generations;
    for run in &runs {
        for generation in &run.generations {
            excluded.insert((run.run_id.clone(), *generation));
        }
    }
    let binding_cutoff = match settings.binding_age_ms {
        Some(age) => now_ms.checked_sub(age).ok_or_else(invalid)?,
        None => 0,
    };
    let max_bindings = match settings.max_bindings {
        Some(count) => i64::from(count),
        None => i64::MAX,
    };
    let mut bindings = retained_binding_candidates(
        connection,
        &excluded,
        binding_cutoff,
        max_bindings,
        binding_budget + 1,
    )?;
    let binding_more = bindings.len() > binding_budget;
    bindings.truncate(binding_budget);
    let retained = diesel::alias!(crate::sql::schema::model_pool_capacity_samples as retained);
    let retained_samples = retained
        .order(retained.field(model_pool_capacity_samples::id).desc())
        .limit(i64::from(settings.capacity_sample_limit))
        .select(retained.field(model_pool_capacity_samples::id));
    let samples: Vec<Option<i64>> = model_pool_capacity_samples::table
        .filter(model_pool_capacity_samples::id.ne_all(retained_samples))
        .order(model_pool_capacity_samples::id.asc())
        .limit(i64::from(batch_limit) + 1)
        .select(model_pool_capacity_samples::id)
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    let sample_more = samples.len() > batch;
    let samples = samples
        .into_iter()
        .take(batch)
        .map(|sample| sample.ok_or_else(unavailable))
        .collect::<Result<Vec<i64>>>()?;
    Ok(RetentionPlan { runs, bindings, samples, more, binding_more, sample_more })
}

fn run_still_retainable(
    connection: &mut diesel::SqliteConnection,
    run_id: &str,
    leases: &RetentionLeases,
) -> Result<bool> {
    if leases.runs.contains(run_id) {
        return Ok(false);
    }
    let terminal = agent_runs::table
        .filter(agent_runs::run_id.eq(run_id))
        .filter(agent_runs::state.eq_any(TERMINAL_RUN_STATES))
        .count()
        .get_result::<i64>(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?
        > 0;
    Ok(terminal && !run_blocked_by_microvm(connection, run_id)?)
}

fn delete_released_binding(
    connection: &mut diesel::SqliteConnection,
    candidate: &BindingCandidate,
) -> Result<usize> {
    diesel::delete(
        model_pool_bindings::table
            .filter(model_pool_bindings::run_id.eq(&candidate.run_id))
            .filter(model_pool_bindings::generation.eq(candidate.generation))
            .filter(model_pool_bindings::released_at_ms.is_not_null()),
    )
    .execute(connection)
    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))
}

fn delete_unreleased_binding(
    connection: &mut diesel::SqliteConnection,
    candidate: &BindingCandidate,
) -> Result<usize> {
    let live_runs = agent_runs::table
        .filter(agent_runs::state.ne_all(TERMINAL_RUN_STATES))
        .select(agent_runs::run_id);
    diesel::delete(
        model_pool_bindings::table
            .filter(model_pool_bindings::run_id.eq(&candidate.run_id))
            .filter(model_pool_bindings::generation.eq(candidate.generation))
            .filter(model_pool_bindings::released_at_ms.is_null())
            .filter(model_pool_bindings::run_id.ne_all(live_runs)),
    )
    .execute(connection)
    .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))
}

fn apply_retention_plan(
    connection: &mut diesel::SqliteConnection,
    plan: RetentionPlan,
    now_ms: i64,
) -> Result<RetentionApplied> {
    let leases = retention_leases(connection)?;
    let mut more = plan.more;
    let mut binding_more = plan.binding_more;
    let mut selected = Vec::new();
    for run in plan.runs {
        if !run_still_retainable(connection, &run.run_id, &leases)? {
            more = true;
            continue;
        }
        diesel::delete(
            model_pool_bindings::table
                .filter(model_pool_bindings::run_id.eq(&run.run_id))
                .filter(model_pool_bindings::generation.eq_any(&run.generations)),
        )
        .execute(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
        if run.complete {
            selected.push(run.run_id);
        }
    }
    let paths: Vec<String> = agent_artifacts::table
        .filter(agent_artifacts::run_id.eq_any(&selected))
        .select(agent_artifacts::relative_path)
        .load(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    diesel::update(bus_principals::table.filter(bus_principals::run_id.eq_any(&selected)))
        .set((
            bus_principals::run_id.eq::<Option<String>>(None),
            bus_principals::retired_at_ms.eq(Some(now_ms)),
        ))
        .execute(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    diesel::delete(microvm_sessions::table.filter(microvm_sessions::run_id.eq_any(&selected)))
        .execute(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    let removed = diesel::delete(agent_runs::table.filter(agent_runs::run_id.eq_any(&selected)))
        .execute(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    for candidate in plan.bindings {
        if leases.generations.contains(&(candidate.run_id.clone(), candidate.generation)) {
            binding_more = true;
            continue;
        }
        if candidate.released {
            delete_released_binding(connection, &candidate)?;
        } else {
            delete_unreleased_binding(connection, &candidate)?;
        }
    }
    for sample in plan.samples {
        diesel::delete(
            model_pool_capacity_samples::table.filter(model_pool_capacity_samples::id.eq(sample)),
        )
        .execute(connection)
        .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
    }
    Ok(RetentionApplied { removed, paths, more, binding_more, sample_more: plan.sample_more })
}

impl SqlStore {
    pub async fn agent_artifact_run_id(&self, artifact_id: String) -> Result<AgentRunId> {
        if !valid_artifact_id(&artifact_id) {
            return Err(invalid());
        }
        self.read(move |connection| {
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
                self.maintenance(payload_bytes_of(&name)?, {
                    let id = name;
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
        self.read(move |connection| {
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
            let allowed_rows: Vec<EgressAllowedRow> = agent_egress_allowed::table
                .filter(agent_egress_allowed::run_id.eq(run_id.to_hex()))
                .order(agent_egress_allowed::sequence.asc())
                .limit(AGENT_EGRESS_ALLOWED_PER_RUN_MAX + EGRESS_COUNT_INCREMENT)
                .load(connection)
                .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
            if allowed_rows.len() > AGENT_EGRESS_ALLOWED_PER_RUN_MAX as usize {
                return Err(unavailable());
            }
            let allowed_overflow: Option<EgressAllowedOverflowRow> =
                agent_egress_allowed_overflow::table
                    .find(run_id.to_hex())
                    .first(connection)
                    .optional()
                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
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
                repository_conflict_run_id: None,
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
                egress_allowed: allowed_rows
                    .into_iter()
                    .map(to_egress_allowed)
                    .collect::<Result<Vec<_>>>()?,
                egress_allowed_overflow: match allowed_overflow {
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
        self.write(
            payload_bytes_of(&(
                &host,
                &next,
                &port,
                &reason,
                &revision,
                &run_id,
                &seen_at_ms,
                &step,
            ))?,
            move |connection| {
                write_transaction(
                    connection,
                    HISTORY_OPERATION,
                    EGRESS_LEDGER_TABLE,
                    |connection| {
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
                            let existing: Option<EgressOverflowRow> =
                                agent_egress_denial_overflow::table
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
                    },
                )
            },
        )
        .await
    }

    pub async fn record_agent_egress_allowed(
        &self,
        run_id: AgentRunId,
        input: AgentEgressAllowedRecordInput,
    ) -> Result<()> {
        let AgentEgressAllowedRecordInput { host, status, elapsed_ms, observed_at_ms } = input;
        if observed_at_ms < 0
            || !(HTTP_STATUS_MIN..=HTTP_STATUS_MAX).contains(&status)
            || EgressHost::try_from(host.clone()).is_err()
        {
            return Err(invalid());
        }
        let elapsed_ms = i64::try_from(elapsed_ms).map_err(|_| invalid())?;
        self.write(
            payload_bytes_of(&(&elapsed_ms, &host, &observed_at_ms, &run_id, &status))?,
            move |connection| {
                write_transaction(
                    connection,
                    HISTORY_OPERATION,
                    EGRESS_ALLOWED_TABLE,
                    |connection| {
                        let current = AgentRunRepository::get(connection, run_id)?;
                        if current.run.state != RunState::Running {
                            return Err(invalid());
                        }
                        let count: i64 = agent_egress_allowed::table
                            .filter(agent_egress_allowed::run_id.eq(run_id.to_hex()))
                            .count()
                            .get_result(connection)
                            .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
                        if count >= AGENT_EGRESS_ALLOWED_PER_RUN_MAX {
                            let existing: Option<EgressAllowedOverflowRow> =
                                agent_egress_allowed_overflow::table
                                    .find(run_id.to_hex())
                                    .first(connection)
                                    .optional()
                                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
                            match existing {
                                Some(mut row) => {
                                    row.count = increment_count(row.count)?;
                                    diesel::update(
                                        agent_egress_allowed_overflow::table.find(run_id.to_hex()),
                                    )
                                    .set(&row)
                                    .execute(connection)
                                    .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
                                }
                                None => {
                                    diesel::insert_into(agent_egress_allowed_overflow::table)
                                        .values(EgressAllowedOverflowRow {
                                            run_id: run_id.to_hex(),
                                            count: EGRESS_COUNT_INCREMENT,
                                        })
                                        .execute(connection)
                                        .map_err(sql_err(
                                            HISTORY_OPERATION,
                                            EGRESS_ALLOWED_TABLE,
                                        ))?;
                                }
                            }
                            return Ok(());
                        }
                        diesel::insert_into(agent_egress_allowed::table)
                            .values(EgressAllowedRow {
                                run_id: run_id.to_hex(),
                                sequence: count + EGRESS_COUNT_INCREMENT,
                                host,
                                status: i32::from(status),
                                elapsed_ms,
                                observed_at_ms,
                            })
                            .execute(connection)
                            .map_err(sql_err(HISTORY_OPERATION, EGRESS_ALLOWED_TABLE))?;
                        Ok(())
                    },
                )
            },
        )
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
            false,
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
            false,
        )
        .await
    }

    pub async fn write_agent_failure_artifacts_with_transition(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        inputs: Vec<AgentArtifactWriteInput>,
    ) -> Result<()> {
        self.write_agent_artifacts_record(
            app_data_dir,
            run_id,
            Some(step.sequence),
            inputs,
            Some((revision, next, step)),
            true,
        )
        .await?;
        Ok(())
    }

    async fn write_agent_artifact_record(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        step_sequence: Option<u64>,
        input: AgentArtifactWriteInput,
        transition: Option<(u64, AgentRunRecord, AgentRunStep)>,
        failure_artifact: bool,
    ) -> Result<AgentArtifact> {
        self.write_agent_artifacts_record(
            app_data_dir,
            run_id,
            step_sequence,
            vec![input],
            transition,
            failure_artifact,
        )
        .await?
        .into_iter()
        .next()
        .ok_or_else(unavailable)
    }

    async fn write_agent_artifacts_record(
        &self,
        app_data_dir: &Path,
        run_id: AgentRunId,
        step_sequence: Option<u64>,
        inputs: Vec<AgentArtifactWriteInput>,
        transition: Option<(u64, AgentRunRecord, AgentRunStep)>,
        failure_artifact: bool,
    ) -> Result<Vec<AgentArtifact>> {
        if inputs.is_empty()
            || inputs.iter().any(|input| {
                input.bytes.len() > AGENT_ARTIFACT_MAX_BYTES
                    || input.kind.is_empty()
                    || input.kind.len() > ARTIFACT_KIND_MAX_BYTES
                    || input.kind.chars().any(char::is_control)
                    || input.created_at_ms < 0
            })
        {
            return Err(invalid());
        }
        let root = artifact_root(app_data_dir)?;
        let sequence =
            step_sequence.map(|value| i64::try_from(value).map_err(|_| invalid())).transpose()?;
        let mut destinations = Vec::with_capacity(inputs.len());
        let staged_rows = (|| -> Result<Vec<ArtifactRow>> {
            let mut rows = Vec::with_capacity(inputs.len());
            for AgentArtifactWriteInput { kind, bytes, created_at_ms } in inputs {
                let id = artifact_id()?;
                let staged = root.join(format!("{id}{STAGING_SUFFIX}"));
                let destination = root.join(&id);
                let mut file = create_private_staging_file(&staged).map_err(|_| unavailable())?;
                file.file_mut().write_all(&bytes).map_err(|_| unavailable())?;
                file.file_mut().sync_all().map_err(|_| unavailable())?;
                file.publish_as(&destination).map_err(|_| unavailable())?;
                destinations.push(destination);
                rows.push(ArtifactRow {
                    id: id.clone(),
                    run_id: run_id.to_hex(),
                    step_sequence: sequence,
                    kind,
                    relative_path: id,
                    sha256_hex: digest_hex(&bytes),
                    size_bytes: i64::try_from(bytes.len()).map_err(|_| invalid())?,
                    created_at_ms,
                    expires_at_ms: None,
                });
            }
            Ok(rows)
        })();
        let rows = match staged_rows {
            Ok(rows) => rows,
            Err(error) => {
                for destination in destinations {
                    fs::remove_file(destination).map_err(|_| unavailable())?;
                }
                return Err(error);
            }
        };
        let result = self
            .write(
                payload_bytes_of(&(&failure_artifact, &rows, &run_id, &transition))?,
                move |connection| {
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
                        let limit = AGENT_ARTIFACTS_PER_RUN_MAX
                            + if failure_artifact { AGENT_FAILURE_ARTIFACT_RESERVE } else { 0 };
                        let artifact_count = i64::try_from(rows.len()).map_err(|_| invalid())?;
                        if count.checked_add(artifact_count).ok_or_else(invalid)? > limit {
                            return Err(Error::AgentHistory {
                                reason: AgentHistoryRejection::ArtifactCapacity,
                            });
                        }
                        for row in &rows {
                            diesel::insert_into(agent_artifacts::table)
                                .values(row)
                                .execute(connection)
                                .map_err(sql_err(HISTORY_OPERATION, HISTORY_TABLE))?;
                        }
                        rows.into_iter().map(to_artifact).collect()
                    })
                },
            )
            .await;
        match result {
            Ok(artifacts) => Ok(artifacts),
            Err(error) => {
                for destination in destinations {
                    fs::remove_file(destination).map_err(|_| unavailable())?;
                }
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
            .read(move |connection| {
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
        let plan = self
            .maintenance(payload_bytes_of(&(&batch_limit, &now_ms, &policy))?, move |connection| {
                plan_retention(connection, policy, now_ms, batch_limit)
            })
            .await?;
        let RetentionApplied { removed, paths, more, binding_more, sample_more } = self
            .maintenance(payload_bytes_of(&(&now_ms, &plan))?, move |connection| {
                write_transaction(connection, HISTORY_OPERATION, HISTORY_TABLE, |connection| {
                    apply_retention_plan(connection, plan, now_ms)
                })
            })
            .await?;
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
