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

use sha2::{Digest, Sha256};
use shared_errors::{AgentHistoryRejection, AgentRunError, Error, Result};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentEgressAllowed, AgentEgressDenial,
    AgentHistoryWorktreeAvailability, AgentRetentionPolicy, AgentRetentionSweep, AgentRunDetail,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, RunState, RunStepKind, WorktreeDisposition,
};
use shared_types::microvm::{EgressDenyReason, EgressHost, MicroVmState};
use shared_types::user_guest_layer::UserLayerAttachment;

use crate::agent_records::{
    StoredAgentArtifact, StoredAgentEgressAllowed, StoredAgentEgressDenial, StoredMicroVmSession,
    StoredModelPoolBinding,
};
use crate::durable_engine::DurableEngine;
use crate::engine::{
    AGENT_ARTIFACTS, AGENT_ARTIFACTS_BY_RUN, AGENT_EGRESS_ALLOWED, AGENT_EGRESS_ALLOWED_OVERFLOW,
    AGENT_EGRESS_DENIAL_OVERFLOW, AGENT_EGRESS_DENIALS, AGENT_RUN_INJECTED_CREDENTIALS,
    AGENT_RUN_PROCESS_IDENTITY, AGENT_RUN_PROVENANCE, AGENT_RUN_STEPS, AGENT_RUN_STEPS_BY_RUN,
    AGENT_RUN_UNREAD_OUTPUT, AGENT_RUN_USAGE, AGENT_RUN_USER_LAYERS, AGENT_RUNS, AGENT_TOOL_CALLS,
    Keyspace, MICROVM_RESIDUE, MICROVM_SESSIONS, MICROVM_SESSIONS_BY_RUN, MODEL_ACCOUNT_POOL_STATE,
    MODEL_POOL_BINDINGS, MODEL_POOL_CAPACITY_SAMPLES, Record, RecordKey, RecordVersion, Snapshot,
    WriteSet,
};
use crate::secure_fs::{create_private_directory, create_private_staging_file};
use crate::sql::agent_run_metrics::run_metrics;
use crate::sql::agent_runs::{
    AGENT_RUN_PAGE_LIMIT, AgentRunRecord, TransitionOutputPolicy, all_runs, encode, get_record,
    is_terminal_state, load_run, run_error, run_key, run_state_of, stage_transition, steps_since,
};
use crate::sql::bus::stage_forget_run;
use crate::sql::model_account_pool::{
    capacity_samples, run_bindings, singleton_key, stage_binding_delete,
};
use crate::sql::pool_history_retention;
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
const EGRESS_UNKNOWN_PORT: i32 = 0;
const EGRESS_COUNT_INCREMENT: i64 = 1;
const HTTP_STATUS_MIN: u16 = 100;
const HTTP_STATUS_MAX: u16 = 599;
const POOL_LEASES_KEY: &str = "leases";
const POOL_LEASE_GENERATION_KEY: &str = "generation";
const NO_BINDING_AGE_CUTOFF_MS: i64 = 0;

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

fn to_artifact(row: StoredAgentArtifact) -> Result<AgentArtifact> {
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

fn to_egress_denial(row: StoredAgentEgressDenial) -> Result<AgentEgressDenial> {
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

fn to_egress_allowed(row: StoredAgentEgressAllowed) -> Result<AgentEgressAllowed> {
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

#[derive(Default)]
struct RetentionLeases {
    runs: HashSet<String>,
    generations: HashSet<(String, i64)>,
}

struct PlannedRun {
    run_id: String,
    bindings: Vec<Record<StoredModelPoolBinding>>,
    complete: bool,
}

struct RetentionApplied {
    removed: usize,
    paths: Vec<String>,
    has_more: bool,
}

type RunStates = HashMap<String, (bool, i64)>;
type GenerationKey = (String, i64);
type BindingCandidate = (Option<i64>, Record<StoredModelPoolBinding>);

fn commit_staged<T>(
    durable: &DurableEngine,
    mut stage: impl FnMut(&Snapshot, &mut WriteSet) -> Result<T>,
) -> Result<T> {
    durable.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let value = stage(snapshot, &mut writes)?;
        Ok((writes, value))
    })
}

fn artifact_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn entry_count(entries: usize) -> Result<i64> {
    i64::try_from(entries).map_err(|_| unavailable())
}

fn bump_overflow(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    keyspace: &Keyspace<i64>,
    run_hex: &str,
) -> Result<()> {
    let key = run_key(run_hex);
    match snapshot.get(keyspace, &key)? {
        Some(record) => {
            writes.put_if(keyspace, &key, record.version, &increment_count(record.value)?)?
        }
        None => writes.put_if(keyspace, &key, RecordVersion::ABSENT, &EGRESS_COUNT_INCREMENT)?,
    }
    Ok(())
}

fn overflow_count(snapshot: &Snapshot, keyspace: &Keyspace<i64>, run_hex: &str) -> Result<u64> {
    match snapshot.get(keyspace, &run_key(run_hex))? {
        Some(record) => u64::try_from(record.value).map_err(|_| unavailable()),
        None => Ok(0),
    }
}

fn run_detail(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    after_step_sequence: Option<u64>,
    after_artifact_id: Option<String>,
    limit: u32,
) -> Result<AgentRunDetail> {
    let run = get_record(snapshot, run_id)?.run;
    let steps = steps_since(snapshot, run_id, after_step_sequence, limit)?;
    let page = limit as usize;
    let next_step_sequence =
        if steps.len() == page { steps.last().map(|step| step.sequence) } else { None };
    let hex = run_id.to_hex();
    let mut artifact_ids: Vec<String> = snapshot
        .scan_prefix(&AGENT_ARTIFACTS_BY_RUN, &run_key(&hex))?
        .into_iter()
        .map(|(_, entry)| entry.value)
        .filter(|id| after_artifact_id.as_ref().is_none_or(|after| id > after))
        .collect();
    let next_artifact_id = if artifact_ids.len() > page {
        artifact_ids.truncate(page);
        artifact_ids.last().cloned()
    } else {
        None
    };
    let artifacts = artifact_ids
        .iter()
        .map(|id| {
            let record =
                snapshot.get(&AGENT_ARTIFACTS, &artifact_key(id))?.ok_or_else(unavailable)?;
            to_artifact(record.value)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut denial_rows: Vec<StoredAgentEgressDenial> = snapshot
        .scan_prefix(&AGENT_EGRESS_DENIALS, &run_key(&hex))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    if denial_rows.len() > AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX as usize {
        return Err(unavailable());
    }
    denial_rows.sort_by(|a, b| {
        a.first_seen_at_ms.cmp(&b.first_seen_at_ms).then_with(|| a.host.cmp(&b.host))
    });
    let allowed_rows: Vec<StoredAgentEgressAllowed> = snapshot
        .scan_prefix(&AGENT_EGRESS_ALLOWED, &run_key(&hex))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    if allowed_rows.len() > AGENT_EGRESS_ALLOWED_PER_RUN_MAX as usize {
        return Err(unavailable());
    }
    let mut newest_session: Option<StoredMicroVmSession> = None;
    for (_, entry) in snapshot.scan_prefix(&MICROVM_SESSIONS_BY_RUN, &run_key(&hex))? {
        let session =
            snapshot.get(&MICROVM_SESSIONS, &run_key(&entry.value))?.ok_or_else(unavailable)?.value;
        newest_session = match newest_session {
            Some(current)
                if (current.created_at_ms, &current.session_id)
                    >= (session.created_at_ms, &session.session_id) =>
            {
                Some(current)
            }
            _ => Some(session),
        };
    }
    let user_layer = match newest_session {
        Some(session) => snapshot
            .get(&AGENT_RUN_USER_LAYERS, &run_key(&session.session_id))?
            .map(|record| {
                let attachment =
                    UserLayerAttachment { name: record.value.name, sha256: record.value.sha256 };
                attachment.validate().map_err(|_| unavailable())?;
                Ok(attachment)
            })
            .transpose()?,
        None => None,
    };
    Ok(AgentRunDetail {
        worktree_availability: worktree_availability(&run),
        run,
        repository_conflict_run_id: None,
        user_layer,
        steps,
        metrics: run_metrics(snapshot, run_id)?,
        artifacts,
        next_step_sequence,
        next_artifact_id,
        egress_denials: denial_rows
            .into_iter()
            .map(to_egress_denial)
            .collect::<Result<Vec<_>>>()?,
        egress_denial_overflow: overflow_count(snapshot, &AGENT_EGRESS_DENIAL_OVERFLOW, &hex)?,
        egress_allowed: allowed_rows
            .into_iter()
            .map(to_egress_allowed)
            .collect::<Result<Vec<_>>>()?,
        egress_allowed_overflow: overflow_count(snapshot, &AGENT_EGRESS_ALLOWED_OVERFLOW, &hex)?,
    })
}

fn retention_leases(snapshot: &Snapshot) -> Result<RetentionLeases> {
    let mut leases = RetentionLeases::default();
    let Some(record) = snapshot.get(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())? else {
        return Ok(leases);
    };
    let value: serde_json::Value =
        serde_json::from_str(&record.value.state_json).map_err(|_| unavailable())?;
    let entries = value
        .get(POOL_LEASES_KEY)
        .and_then(serde_json::Value::as_object)
        .ok_or_else(unavailable)?;
    for (run_id, lease) in entries {
        if let Some(generation) =
            lease.get(POOL_LEASE_GENERATION_KEY).and_then(serde_json::Value::as_i64)
        {
            leases.generations.insert((run_id.clone(), generation));
        }
        leases.runs.insert(run_id.clone());
    }
    Ok(leases)
}

fn run_states(snapshot: &Snapshot) -> Result<RunStates> {
    all_runs(snapshot)?
        .into_iter()
        .map(|run| {
            let terminal = is_terminal_state(run_state_of(&run)?);
            Ok((run.run_id, (terminal, run.updated_at_ms)))
        })
        .collect()
}

fn run_blocked_by_microvm(snapshot: &Snapshot, run_id: &str) -> Result<bool> {
    let stopped = encode(&MicroVmState::Stopped)?;
    let failed = encode(&MicroVmState::Failed)?;
    for (_, entry) in snapshot.scan_prefix(&MICROVM_SESSIONS_BY_RUN, &run_key(run_id))? {
        let session =
            snapshot.get(&MICROVM_SESSIONS, &run_key(&entry.value))?.ok_or_else(unavailable)?.value;
        let settled = session.state == stopped || session.state == failed;
        let residue = snapshot.scan_prefix(&MICROVM_RESIDUE, &run_key(&session.session_id))?;
        if !settled || !residue.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn retained_run_candidates(
    snapshot: &Snapshot,
    states: &RunStates,
    leases: &RetentionLeases,
    cutoff: i64,
    max_runs: u32,
    wanted: usize,
) -> Result<Vec<String>> {
    let mut terminal: Vec<(i64, &String)> = states
        .iter()
        .filter(|(run_id, (terminal, _))| *terminal && !leases.runs.contains(*run_id))
        .map(|(run_id, (_, updated_at))| (*updated_at, run_id))
        .collect();
    terminal.sort();
    let overflow =
        terminal.len().saturating_sub(usize::try_from(max_runs).map_err(|_| unavailable())?);
    let mut candidates = Vec::new();
    for (position, (updated_at, run_id)) in terminal.into_iter().enumerate() {
        if position >= overflow && updated_at >= cutoff {
            break;
        }
        if !run_blocked_by_microvm(snapshot, run_id)? {
            candidates.push(run_id.clone());
        }
        if candidates.len() >= wanted {
            break;
        }
    }
    Ok(candidates)
}

fn candidate_order(a: &BindingCandidate, b: &BindingCandidate) -> std::cmp::Ordering {
    a.0.cmp(&b.0)
        .then_with(|| a.1.value.run_id.cmp(&b.1.value.run_id))
        .then_with(|| a.1.value.generation.cmp(&b.1.value.generation))
}

fn retained_binding_candidates(
    bindings: Vec<Record<StoredModelPoolBinding>>,
    states: &RunStates,
    excluded: &HashSet<GenerationKey>,
    cutoff: i64,
    max_bindings: Option<usize>,
    limit: usize,
) -> Vec<Record<StoredModelPoolBinding>> {
    let mut released: Vec<BindingCandidate> = Vec::new();
    let mut unreleased: Vec<BindingCandidate> = Vec::new();
    for record in bindings {
        if excluded.contains(&(record.value.run_id.clone(), record.value.generation)) {
            continue;
        }
        match (record.value.released_at_ms, states.get(&record.value.run_id)) {
            (Some(released_at), _) => released.push((Some(released_at), record)),
            (None, None) => unreleased.push((None, record)),
            (None, Some((true, updated_at))) => unreleased.push((Some(*updated_at), record)),
            (None, Some((false, _))) => {}
        }
    }
    released.sort_by(candidate_order);
    unreleased.sort_by(candidate_order);
    let overflow = match max_bindings {
        Some(max) => released.len().saturating_sub(max),
        None => 0,
    };
    let mut selected: Vec<BindingCandidate> = unreleased.into_iter().take(limit).collect();
    for (position, candidate) in released.into_iter().enumerate() {
        let past_cutoff = candidate.0.is_some_and(|released_at| released_at >= cutoff);
        if (position >= overflow && past_cutoff) || position >= limit {
            break;
        }
        selected.push(candidate);
    }
    selected.sort_by(candidate_order);
    selected.into_iter().take(limit).map(|(_, record)| record).collect()
}

fn stage_run_removal(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: &str,
    now_ms: i64,
) -> Result<Vec<String>> {
    let run = run_key(run_id);
    for (key, entry) in snapshot.scan_prefix(&MICROVM_SESSIONS_BY_RUN, &run)? {
        let session = run_key(&entry.value);
        writes.delete(&MICROVM_SESSIONS, &session)?;
        writes.delete(&MICROVM_SESSIONS_BY_RUN, &key)?;
        writes.delete(&AGENT_RUN_USER_LAYERS, &session)?;
        writes.delete_prefix(&MICROVM_RESIDUE, &session)?;
    }
    for (_, entry) in snapshot.scan_prefix(&AGENT_RUN_STEPS_BY_RUN, &run)? {
        writes.delete(&AGENT_RUN_STEPS, &RecordKey::new().u64(entry.value))?;
    }
    writes.delete_prefix(&AGENT_RUN_STEPS_BY_RUN, &run)?;
    writes.delete(&AGENT_RUN_USAGE, &run)?;
    writes.delete(&AGENT_RUN_PROVENANCE, &run)?;
    writes.delete(&AGENT_RUN_PROCESS_IDENTITY, &run)?;
    writes.delete(&AGENT_RUN_UNREAD_OUTPUT, &run)?;
    writes.delete(&AGENT_RUN_INJECTED_CREDENTIALS, &run)?;
    writes.delete_prefix(&AGENT_TOOL_CALLS, &run)?;
    writes.delete_prefix(&AGENT_EGRESS_DENIALS, &run)?;
    writes.delete(&AGENT_EGRESS_DENIAL_OVERFLOW, &run)?;
    writes.delete_prefix(&AGENT_EGRESS_ALLOWED, &run)?;
    writes.delete(&AGENT_EGRESS_ALLOWED_OVERFLOW, &run)?;
    let mut paths = Vec::new();
    for (key, entry) in snapshot.scan_prefix(&AGENT_ARTIFACTS_BY_RUN, &run)? {
        let artifact = snapshot.get(&AGENT_ARTIFACTS, &artifact_key(&entry.value))?;
        if let Some(record) = artifact {
            paths.push(record.value.relative_path);
        }
        writes.delete(&AGENT_ARTIFACTS, &artifact_key(&entry.value))?;
        writes.delete(&AGENT_ARTIFACTS_BY_RUN, &key)?;
    }
    stage_forget_run(snapshot, writes, run_id, now_ms)?;
    Ok(paths)
}

fn stage_retention(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    policy: Option<AgentRetentionPolicy>,
    now_ms: i64,
    batch_limit: u32,
) -> Result<RetentionApplied> {
    let settings = pool_history_retention::load_settings(snapshot)?;
    let policy = match policy {
        Some(policy) => policy,
        None => settings.run_policy(),
    };
    let cutoff = now_ms.checked_sub(policy.terminal_run_age_ms).ok_or_else(invalid)?;
    let leases = retention_leases(snapshot)?;
    let states = run_states(snapshot)?;
    let batch = usize::try_from(batch_limit).map_err(|_| unavailable())?;
    let candidates = retained_run_candidates(
        snapshot,
        &states,
        &leases,
        cutoff,
        policy.max_terminal_runs,
        batch + 1,
    )?;
    let mut has_more = candidates.len() > batch;
    let mut binding_budget = batch;
    let mut planned = Vec::new();
    for candidate in candidates.into_iter().take(batch) {
        let mut bindings = run_bindings(snapshot, &candidate)?;
        let complete = bindings.len() <= binding_budget;
        bindings.truncate(binding_budget);
        binding_budget -= bindings.len();
        planned.push(PlannedRun { run_id: candidate, bindings, complete });
        if !complete {
            has_more = true;
            break;
        }
    }
    let mut excluded = leases.generations;
    for run in &planned {
        for binding in &run.bindings {
            excluded.insert((binding.value.run_id.clone(), binding.value.generation));
        }
    }
    let binding_cutoff = match settings.binding_age_ms {
        Some(age) => now_ms.checked_sub(age).ok_or_else(invalid)?,
        None => NO_BINDING_AGE_CUTOFF_MS,
    };
    let max_bindings = settings
        .max_bindings
        .map(|count| usize::try_from(count).map_err(|_| unavailable()))
        .transpose()?;
    let all_bindings = snapshot
        .scan_prefix(&MODEL_POOL_BINDINGS, &RecordKey::new())?
        .into_iter()
        .map(|(_, record)| record)
        .collect();
    let mut stale_bindings = retained_binding_candidates(
        all_bindings,
        &states,
        &excluded,
        binding_cutoff,
        max_bindings,
        binding_budget + 1,
    );
    has_more |= stale_bindings.len() > binding_budget;
    stale_bindings.truncate(binding_budget);
    let samples = capacity_samples(snapshot)?;
    let sample_excess = samples.len().saturating_sub(
        usize::try_from(settings.capacity_sample_limit).map_err(|_| unavailable())?,
    );
    has_more |= sample_excess > batch;
    let mut removed = 0;
    let mut paths = Vec::new();
    for run in &planned {
        for binding in &run.bindings {
            stage_binding_delete(writes, binding)?;
        }
        if run.complete {
            paths.extend(stage_run_removal(snapshot, writes, &run.run_id, now_ms)?);
            removed += 1;
        }
    }
    for binding in &stale_bindings {
        stage_binding_delete(writes, binding)?;
    }
    for (key, _) in samples.iter().take(sample_excess.min(batch)) {
        writes.delete(&MODEL_POOL_CAPACITY_SAMPLES, key)?;
    }
    Ok(RetentionApplied { removed, paths, has_more })
}

impl SqlStore {
    async fn read_history<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Snapshot) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.read(move || work(&durable.snapshot()?)).await
    }

    pub async fn agent_artifact_run_id(&self, artifact_id: String) -> Result<AgentRunId> {
        if !valid_artifact_id(&artifact_id) {
            return Err(invalid());
        }
        self.read_history(move |snapshot| {
            let record = snapshot
                .get(&AGENT_ARTIFACTS, &artifact_key(&artifact_id))?
                .ok_or_else(|| missing(&artifact_id))?;
            AgentRunId::try_from(record.value.run_id).map_err(|_| unavailable())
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
                let durable = self.durable_handle();
                self.maintenance(payload_bytes_of(&name)?, {
                    let id = name;
                    move || {
                        Ok(durable.snapshot()?.get(&AGENT_ARTIFACTS, &artifact_key(&id))?.is_some())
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
        self.read_history(move |snapshot| {
            run_detail(snapshot, run_id, after_step_sequence, after_artifact_id, limit)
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
        let state = next.run.state;
        let durable = self.durable_handle();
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
            move || {
                commit_staged(&durable, |snapshot, writes| {
                    let current = get_record(snapshot, run_id)?;
                    if current.run.revision != revision {
                        return Err(run_error(AgentRunError::RevisionConflict {
                            run_id: run_id.to_hex(),
                        }));
                    }
                    if current.run.state != RunState::Running {
                        return Err(invalid());
                    }
                    let hex = run_id.to_hex();
                    let key = run_key(&hex).text(&host).i64(i64::from(port)).text(&reason);
                    match snapshot.get(&AGENT_EGRESS_DENIALS, &key)? {
                        Some(record) => {
                            let mut row = record.value;
                            row.count = increment_count(row.count)?;
                            row.last_seen_at_ms = row.last_seen_at_ms.max(seen_at_ms);
                            writes.put_if(&AGENT_EGRESS_DENIALS, &key, record.version, &row)?;
                        }
                        None => {
                            let existing =
                                snapshot.scan_prefix(&AGENT_EGRESS_DENIALS, &run_key(&hex))?.len();
                            if entry_count(existing)? >= AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX {
                                bump_overflow(
                                    snapshot,
                                    writes,
                                    &AGENT_EGRESS_DENIAL_OVERFLOW,
                                    &hex,
                                )?;
                            } else {
                                writes.put_if(
                                    &AGENT_EGRESS_DENIALS,
                                    &key,
                                    RecordVersion::ABSENT,
                                    &StoredAgentEgressDenial {
                                        run_id: hex.clone(),
                                        host: host.clone(),
                                        port,
                                        reason: reason.clone(),
                                        count: EGRESS_COUNT_INCREMENT,
                                        first_seen_at_ms: seen_at_ms,
                                        last_seen_at_ms: seen_at_ms,
                                    },
                                )?;
                            }
                        }
                    }
                    stage_transition(
                        snapshot,
                        writes,
                        run_id,
                        revision,
                        &next,
                        &step,
                        TransitionOutputPolicy::NONE,
                    )?;
                    Ok(())
                })
            },
        )
        .await?;
        self.publish_run_state(run_id, state)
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
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&elapsed_ms, &host, &observed_at_ms, &run_id, &status))?,
            move || {
                commit_staged(&durable, |snapshot, writes| {
                    if get_record(snapshot, run_id)?.run.state != RunState::Running {
                        return Err(invalid());
                    }
                    let hex = run_id.to_hex();
                    let count = entry_count(
                        snapshot.scan_prefix(&AGENT_EGRESS_ALLOWED, &run_key(&hex))?.len(),
                    )?;
                    if count >= AGENT_EGRESS_ALLOWED_PER_RUN_MAX {
                        return bump_overflow(
                            snapshot,
                            writes,
                            &AGENT_EGRESS_ALLOWED_OVERFLOW,
                            &hex,
                        );
                    }
                    let sequence = count + EGRESS_COUNT_INCREMENT;
                    writes.put_if(
                        &AGENT_EGRESS_ALLOWED,
                        &run_key(&hex).i64(sequence),
                        RecordVersion::ABSENT,
                        &StoredAgentEgressAllowed {
                            run_id: hex.clone(),
                            sequence,
                            host: host.clone(),
                            status: i32::from(status),
                            elapsed_ms,
                            observed_at_ms,
                        },
                    )?;
                    Ok(())
                })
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
        let staged_rows = (|| -> Result<Vec<StoredAgentArtifact>> {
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
                rows.push(StoredAgentArtifact {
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
        let state = transition.as_ref().map(|(_, next, _)| next.run.state);
        let durable = self.durable_handle();
        let result = self
            .write(
                payload_bytes_of(&(&failure_artifact, &rows, &run_id, &transition))?,
                move || {
                    commit_staged(&durable, |snapshot, writes| {
                        match &transition {
                            Some((revision, next, step)) => {
                                stage_transition(
                                    snapshot,
                                    writes,
                                    run_id,
                                    *revision,
                                    next,
                                    step,
                                    TransitionOutputPolicy::NONE,
                                )?;
                            }
                            None => {
                                let record = load_run(snapshot, run_id)?;
                                writes.put_if(
                                    &AGENT_RUNS,
                                    &run_key(&run_id.to_hex()),
                                    record.version,
                                    &record.value,
                                )?;
                            }
                        }
                        let hex = run_id.to_hex();
                        let count = entry_count(
                            snapshot.scan_prefix(&AGENT_ARTIFACTS_BY_RUN, &run_key(&hex))?.len(),
                        )?;
                        let limit = AGENT_ARTIFACTS_PER_RUN_MAX
                            + if failure_artifact { AGENT_FAILURE_ARTIFACT_RESERVE } else { 0 };
                        let artifact_count = entry_count(rows.len())?;
                        if count.checked_add(artifact_count).ok_or_else(invalid)? > limit {
                            return Err(Error::AgentHistory {
                                reason: AgentHistoryRejection::ArtifactCapacity,
                            });
                        }
                        for row in &rows {
                            writes.put_if(
                                &AGENT_ARTIFACTS,
                                &artifact_key(&row.id),
                                RecordVersion::ABSENT,
                                row,
                            )?;
                            writes.put_if(
                                &AGENT_ARTIFACTS_BY_RUN,
                                &run_key(&hex).text(&row.id),
                                RecordVersion::ABSENT,
                                &row.id,
                            )?;
                        }
                        rows.iter().cloned().map(to_artifact).collect()
                    })
                },
            )
            .await;
        match result {
            Ok(artifacts) => {
                if let Some(state) = state {
                    self.publish_run_state(run_id, state)?;
                }
                Ok(artifacts)
            }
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
        let row: StoredAgentArtifact = self
            .read_history(move |snapshot| {
                snapshot
                    .get(&AGENT_ARTIFACTS, &artifact_key(&lookup))?
                    .map(|record| record.value)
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
        let durable = self.durable_handle();
        let RetentionApplied { removed, paths, has_more } = self
            .maintenance(payload_bytes_of(&(&batch_limit, &now_ms, &policy))?, move || {
                commit_staged(&durable, |snapshot, writes| {
                    stage_retention(snapshot, writes, policy, now_ms, batch_limit)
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
            has_more: has_more || orphan_more,
        })
    }
}

#[cfg(feature = "test-support")]
impl SqlStore {
    pub async fn retag_agent_artifacts_for_test(
        &self,
        selector: ArtifactSelectorForTest,
        kind: String,
    ) -> Result<usize> {
        self.commit_runs(payload_bytes_of(&(&selector, &kind))?, move |snapshot, writes| {
            let mut changed = 0;
            for (key, record) in snapshot.scan_prefix(&AGENT_ARTIFACTS, &RecordKey::new())? {
                let selected = match &selector {
                    ArtifactSelectorForTest::Id(id) => record.value.id == *id,
                    ArtifactSelectorForTest::Kind(current) => record.value.kind == *current,
                };
                if selected {
                    let mut next = record.value.clone();
                    next.kind = kind.clone();
                    writes.put_if(&AGENT_ARTIFACTS, &key, record.version, &next)?;
                    changed += 1;
                }
            }
            Ok(changed)
        })
        .await
    }

    pub async fn remove_agent_artifact_for_test(&self, id: String) -> Result<usize> {
        self.commit_runs(payload_bytes_of(&id)?, move |snapshot, writes| {
            let Some(record) = snapshot.get(&AGENT_ARTIFACTS, &artifact_key(&id))? else {
                return Ok(0);
            };
            writes.delete(&AGENT_ARTIFACTS, &artifact_key(&id))?;
            writes.delete(&AGENT_ARTIFACTS_BY_RUN, &run_key(&record.value.run_id).text(&id))?;
            Ok(1)
        })
        .await
    }

    pub async fn remove_model_account_pool_state_for_test(&self) -> Result<usize> {
        self.commit_runs(payload_bytes_of(&())?, |snapshot, writes| {
            if snapshot.get(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())?.is_none() {
                return Ok(0);
            }
            writes.delete(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())?;
            Ok(1)
        })
        .await
    }

    pub async fn replace_model_account_pool_state_for_test(
        &self,
        state_json: String,
    ) -> Result<usize> {
        self.commit_runs(payload_bytes_of(&state_json)?, move |snapshot, writes| {
            let Some(record) = snapshot.get(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())? else {
                return Ok(0);
            };
            writes.put_if(
                &MODEL_ACCOUNT_POOL_STATE,
                &singleton_key(),
                record.version,
                &crate::agent_records::StoredPoolState { state_json: state_json.clone() },
            )?;
            Ok(1)
        })
        .await
    }

    pub async fn set_agent_run_resume_session_for_test(
        &self,
        run_id: AgentRunId,
        session_id: String,
    ) -> Result<usize> {
        self.commit_runs(payload_bytes_of(&(&run_id, &session_id))?, move |snapshot, writes| {
            let key = run_key(&run_id.to_hex());
            let Some(record) = snapshot.get(&AGENT_RUNS, &key)? else {
                return Ok(0);
            };
            let mut next = record.value.clone();
            next.resume_session_id = Some(session_id.clone());
            writes.put_if(&AGENT_RUNS, &key, record.version, &next)?;
            Ok(1)
        })
        .await
    }
}

#[cfg(feature = "test-support")]
#[derive(Debug, Clone, serde::Serialize)]
pub enum ArtifactSelectorForTest {
    Id(String),
    Kind(String),
}
