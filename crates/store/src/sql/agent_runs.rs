use std::collections::{BTreeSet, HashMap};

use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, Error, InvalidRequestSite, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunEvent, AgentRunId, AgentRunInput, AgentRunPage, AgentRunStep, IsolationClass,
    RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunStepKind, RunStepState,
    WorktreeDisposition, WorktreeId, validate_repository_id,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::microvm::MicroVmState;

use crate::agent_records::{
    StoredAgentRun, StoredAgentRunInboxWake, StoredAgentRunStep, StoredAgentRunUnreadOutput,
};
use crate::engine::{
    AGENT_RUN_EVENT_CLOCK, AGENT_RUN_STEPS, AGENT_RUN_STEPS_BY_RUN, AGENT_RUN_UNREAD_OUTPUT,
    AGENT_RUNS, MICROVM_SESSIONS, MICROVM_SESSIONS_BY_RUN, Record, RecordKey, RecordVersion,
    Snapshot, WriteSet,
};
use crate::mcp_approvals::stage_ended_run;
use crate::sql::agent_run_spending::stage_restart;
use crate::sql::bus::{pending_run_inbox_wake, record_run_inbox_wake, stage_run, sync_agent_run};
use crate::sql::worker::{PayloadBytes, SqlStore, payload_bytes_of};

pub const AGENT_RUN_PAGE_LIMIT: u32 = 100;
const RETIRED_PROCESS_ISOLATION: &str = "directProcess";
const RETIRED_SANDBOX_ISOLATION: &str = "osSandbox";
const PAGE_PROBE: usize = 1;
const EVENT_SCAN_BATCH: usize = 256;
const FIRST_REVISION: u64 = 0;
const FIRST_ATTEMPT: u64 = 0;
const FIRST_STEP_SEQUENCE: u64 = 1;
const NO_EVENT_SEQUENCE: u64 = 0;
const CURSOR_SEPARATOR: char = ':';
const MAX_CURSOR_BYTES: usize = 64;
const MAX_TASK_REF_BYTES: usize = 4096;
const MAX_METADATA_BYTES: usize = 4096;
const OUTPUT_PENDING: &str = "pending";
const OUTPUT_UNREAD: &str = "unread";
const OCCUPIED_STATES: [RunState; 4] =
    [RunState::Preparing, RunState::Running, RunState::Pausing, RunState::Cancelling];
const TERMINAL_STATES: [RunState; 3] = [RunState::Completed, RunState::Failed, RunState::Cancelled];
const IDLE_RUN_STATE: &str = "idle";
const QUEUED_RUN_STATE: &str = "queued";
const NEXT_INBOX_REVISION: i64 = 1;

#[derive(Clone, Copy)]
pub(crate) struct TransitionOutputPolicy {
    pub(crate) capacity: Option<usize>,
    pub(crate) retain_unread: bool,
    pub(crate) requeue_output: bool,
    pub(crate) admission_capacity: Option<usize>,
}

impl TransitionOutputPolicy {
    pub(crate) const NONE: Self = Self {
        capacity: None,
        retain_unread: false,
        requeue_output: false,
        admission_capacity: None,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunRecord {
    pub run: AgentRun,
    pub resume_session_id: Option<CliSessionId>,
    pub source_worktree_path: Option<String>,
    pub task_ref: String,
    pub input: Option<AgentRunInput>,
    pub worktree_admin_identity: Option<String>,
    pub lease_id: Option<String>,
    pub lease_fence: Option<u64>,
    pub owner_instance_id: Option<String>,
    pub ended_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunRecordPage {
    pub rows: Vec<AgentRunRecord>,
    pub next_cursor: Option<String>,
}

pub(crate) fn run_error(reason: AgentRunError) -> Error {
    Error::AgentRun { reason }
}

fn invalid_request() -> Error {
    Error::invalid_agent_run(InvalidRequestSite::StoredRunRecord)
}

fn persistence() -> Error {
    run_error(AgentRunError::Persistence)
}

fn typed_store_error(error: Error) -> Error {
    match error {
        typed @ Error::AgentRun { .. } => typed,
        typed @ Error::AgentTooling { .. } => typed,
        typed @ (Error::StoreBusy { .. } | Error::StoreHeldByOtherVersion { .. }) => typed,
        _ => persistence(),
    }
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<String> {
    let value = serde_json::to_value(value).map_err(|_| invalid_request())?;
    match value {
        serde_json::Value::String(encoded) => Ok(encoded),
        serde_json::Value::Object(_) => {
            serde_json::to_string(&value).map_err(|_| invalid_request())
        }
        _ => Err(invalid_request()),
    }
}

fn decode<T: DeserializeOwned>(value: String) -> Result<T> {
    let value = if value.starts_with('{') {
        serde_json::from_str(&value).map_err(|_| persistence())?
    } else {
        serde_json::Value::String(value)
    };
    serde_json::from_value(value).map_err(|_| persistence())
}

fn encode_optional<T: Serialize>(value: &Option<T>) -> Result<Option<String>> {
    value.as_ref().map(encode).transpose()
}

fn decode_stored_isolation(value: String) -> Result<IsolationClass> {
    match value.as_str() {
        RETIRED_PROCESS_ISOLATION | RETIRED_SANDBOX_ISOLATION => Ok(IsolationClass::MicroVm),
        _ => decode(value),
    }
}

fn encode_optional_failure(value: &Option<RunFailure>) -> Result<Option<String>> {
    value
        .as_ref()
        .map(|failure| match serde_json::to_value(failure).map_err(|_| invalid_request())? {
            serde_json::Value::String(code) => Ok(code),
            object @ serde_json::Value::Object(_) => {
                serde_json::to_string(&object).map_err(|_| invalid_request())
            }
            _ => Err(invalid_request()),
        })
        .transpose()
}

const LEGACY_INBOX_RELAY_EXITED: &str = "inboxRelayExited";

fn decode_optional_failure(value: Option<String>) -> Result<Option<RunFailure>> {
    value
        .map(|encoded| {
            if encoded == LEGACY_INBOX_RELAY_EXITED {
                Ok(RunFailure::InboxRelayExited { reason: None })
            } else if encoded.starts_with('{') {
                serde_json::from_str(&encoded).map_err(|_| persistence())
            } else {
                decode(encoded)
            }
        })
        .transpose()
}

fn positive_i64(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| invalid_request())
}

fn positive_u64(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| persistence())
}

fn validate_record(record: &AgentRunRecord) -> Result<()> {
    let run = &record.run;
    run.validate()?;
    if record.source_worktree_path.as_ref().is_some_and(|path| {
        path.is_empty()
            || !std::path::Path::new(path).is_absolute()
            || path.chars().any(char::is_control)
    }) {
        return Err(invalid_request());
    }
    if let Some(input) = &record.input {
        input.validate()?;
    }
    if record.task_ref.trim().is_empty()
        || (matches!(run.state, RunState::WaitingForAccount | RunState::Idle)
            && record.resume_session_id.is_none())
        || record.task_ref.len() > MAX_TASK_REF_BYTES
        || record.task_ref.chars().any(char::is_control)
        || run.worktree_id.is_some() != record.worktree_admin_identity.is_some()
        || record.lease_id.is_some() != record.lease_fence.is_some()
        || run.updated_at_ms < run.created_at_ms
        || record
            .ended_at_ms
            .is_some_and(|ended| ended < run.created_at_ms || ended > run.updated_at_ms)
    {
        return Err(invalid_request());
    }
    if [
        record.worktree_admin_identity.as_deref(),
        record.lease_id.as_deref(),
        record.owner_instance_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|value| {
        value.trim().is_empty()
            || value.len() > MAX_METADATA_BYTES
            || value.chars().any(char::is_control)
    }) {
        return Err(invalid_request());
    }
    Ok(())
}

pub(crate) fn stored_run(record: &AgentRunRecord) -> Result<StoredAgentRun> {
    validate_record(record)?;
    let run = &record.run;
    Ok(StoredAgentRun {
        run_id: run.run_id.to_hex(),
        run_group_id: run.run_group_id.as_str().to_owned(),
        repository_id: run.repository_id.clone(),
        display_name: run.display_name.clone(),
        provider: run.provider.clone(),
        ticket_ref: run.ticket_ref.clone(),
        worktree_id: run.worktree_id.map(WorktreeId::to_hex),
        worktree_path: run.worktree_path.clone(),
        source_worktree_path: record.source_worktree_path.clone(),
        waiting_reset_at_ms: run.waiting_reset_at_ms,
        resume_session_id: record.resume_session_id.as_ref().map(|id| id.as_str().to_owned()),
        worktree_admin_identity: record.worktree_admin_identity.clone(),
        kind: encode(&run.kind)?,
        task_ref: record.task_ref.clone(),
        input_json: record
            .input
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| invalid_request())?,
        state: encode(&run.state)?,
        required_isolation: encode(&run.required_isolation)?,
        actual_isolation: encode_optional(&run.actual_isolation)?,
        attempt: positive_i64(run.attempt.value())?,
        revision: positive_i64(run.revision)?,
        lease_id: record.lease_id.clone(),
        lease_fence: record.lease_fence.map(positive_i64).transpose()?,
        owner_instance_id: record.owner_instance_id.clone(),
        disposition: encode(&run.disposition)?,
        failure_code: encode_optional_failure(&run.failure)?,
        created_at_ms: run.created_at_ms,
        updated_at_ms: run.updated_at_ms,
        ended_at_ms: record.ended_at_ms,
    })
}

pub(crate) fn run_record(stored: StoredAgentRun) -> Result<AgentRunRecord> {
    let run = AgentRun {
        run_id: AgentRunId::try_from(stored.run_id).map_err(|_| persistence())?,
        run_group_id: RunGroupId::new(stored.run_group_id).map_err(|_| persistence())?,
        repository_id: stored.repository_id,
        display_name: stored.display_name,
        provider: stored.provider,
        ticket_ref: stored.ticket_ref,
        worktree_id: stored
            .worktree_id
            .map(WorktreeId::try_from)
            .transpose()
            .map_err(|_| persistence())?,
        worktree_path: stored.worktree_path,
        kind: decode::<RunKind>(stored.kind)?,
        state: decode::<RunState>(stored.state)?,
        required_isolation: decode_stored_isolation(stored.required_isolation)?,
        actual_isolation: stored.actual_isolation.map(decode_stored_isolation).transpose()?,
        attempt: RunAttempt::new(positive_u64(stored.attempt)?),
        revision: positive_u64(stored.revision)?,
        disposition: decode::<WorktreeDisposition>(stored.disposition)?,
        failure: decode_optional_failure(stored.failure_code)?,
        waiting_reset_at_ms: stored.waiting_reset_at_ms,
        created_at_ms: stored.created_at_ms,
        updated_at_ms: stored.updated_at_ms,
    };
    let record = AgentRunRecord {
        run,
        resume_session_id: stored
            .resume_session_id
            .map(CliSessionId::new)
            .transpose()
            .map_err(|_| persistence())?,
        source_worktree_path: stored.source_worktree_path,
        task_ref: stored.task_ref,
        input: stored
            .input_json
            .map(|json| serde_json::from_str(&json).map_err(|_| persistence()))
            .transpose()?,
        worktree_admin_identity: stored.worktree_admin_identity,
        lease_id: stored.lease_id,
        lease_fence: stored.lease_fence.map(positive_u64).transpose()?,
        owner_instance_id: stored.owner_instance_id,
        ended_at_ms: stored.ended_at_ms,
    };
    validate_record(&record).map_err(|_| persistence())?;
    Ok(record)
}

fn stored_step(step: &AgentRunStep) -> Result<StoredAgentRunStep> {
    Ok(StoredAgentRunStep {
        event_sequence: positive_i64(step.event_sequence)?,
        run_id: step.run_id.to_hex(),
        sequence: positive_i64(step.sequence)?,
        attempt: positive_i64(step.attempt.value())?,
        revision: positive_i64(step.revision)?,
        run_state: encode(&step.run_state)?,
        kind: encode(&step.kind)?,
        state: encode(&step.state)?,
        started_at_ms: step.started_at_ms,
        finished_at_ms: step.finished_at_ms,
        failure_code: encode_optional_failure(&step.failure)?,
    })
}

pub(crate) fn run_step(stored: StoredAgentRunStep) -> Result<AgentRunStep> {
    Ok(AgentRunStep {
        run_id: AgentRunId::try_from(stored.run_id).map_err(|_| persistence())?,
        sequence: positive_u64(stored.sequence)?,
        event_sequence: positive_u64(stored.event_sequence)?,
        attempt: RunAttempt::new(positive_u64(stored.attempt)?),
        revision: positive_u64(stored.revision)?,
        run_state: decode::<RunState>(stored.run_state)?,
        kind: decode::<RunStepKind>(stored.kind)?,
        state: decode::<RunStepState>(stored.state)?,
        started_at_ms: stored.started_at_ms,
        finished_at_ms: stored.finished_at_ms,
        failure: decode_optional_failure(stored.failure_code)?,
    })
}

fn valid_transition(from: RunState, to: RunState, step: RunStepKind) -> bool {
    use RunState::*;
    if matches!(from, Completed | Failed | Cancelled) {
        return from == to && step == RunStepKind::WorktreeCleanup;
    }
    if step == RunStepKind::WorktreeCleanup {
        return false;
    }
    if from == to {
        return match from {
            Queued => matches!(step, RunStepKind::Admission | RunStepKind::Reconcile),
            Preparing => matches!(
                step,
                RunStepKind::WorktreeCreate | RunStepKind::RunnerStart | RunStepKind::Reconcile
            ),
            Running => matches!(
                step,
                RunStepKind::Execution
                    | RunStepKind::EgressDenied
                    | RunStepKind::GuestExit
                    | RunStepKind::OutputArtifact
                    | RunStepKind::Reconcile
            ),
            Pausing => {
                matches!(step, RunStepKind::Pause | RunStepKind::Stop | RunStepKind::Reconcile)
            }
            Paused => matches!(step, RunStepKind::Pause | RunStepKind::Reconcile),
            Idle => step == RunStepKind::Reconcile,
            WaitingForAccount => step == RunStepKind::Reconcile,
            Cancelling => matches!(step, RunStepKind::Stop | RunStepKind::Reconcile),
            RecoveryBlocked => step == RunStepKind::Reconcile,
            Completed | Failed | Cancelled => false,
        };
    }
    match (from, to) {
        (Queued, Preparing) => step == RunStepKind::Admission,
        (RecoveryBlocked, Preparing) => step == RunStepKind::WorktreeCreate,
        (Preparing, Running) => step == RunStepKind::RunnerStart,
        (Running, Pausing) => step == RunStepKind::Pause,
        (Pausing, Paused) => matches!(step, RunStepKind::Pause | RunStepKind::Stop),
        (Running, Idle) => step == RunStepKind::GuestExit,
        (Idle | Paused | RecoveryBlocked, Queued) => {
            matches!(step, RunStepKind::Admission | RunStepKind::Reconcile)
        }
        (Running, Queued) => step == RunStepKind::Reconcile,
        (Running, WaitingForAccount) | (WaitingForAccount, Queued) => {
            step == RunStepKind::Reconcile
        }
        (
            Queued | Preparing | Running | Idle | Paused | RecoveryBlocked | WaitingForAccount,
            Cancelling,
        ) => step == RunStepKind::Stop,
        (Cancelling, Cancelled) => matches!(step, RunStepKind::Stop | RunStepKind::Reconcile),
        (Queued, Cancelled) => step == RunStepKind::Stop,
        (Running, Completed) => step == RunStepKind::GuestExit,
        (
            Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling | RecoveryBlocked
            | WaitingForAccount,
            Failed,
        )
        | (Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling, RecoveryBlocked) => {
            true
        }
        _ => false,
    }
}

fn parse_cursor(cursor: Option<&str>) -> Result<Option<(i64, String)>> {
    cursor
        .map(|value| {
            if value.len() > MAX_CURSOR_BYTES {
                return Err(invalid_request());
            }
            let (timestamp_text, run_id) =
                value.split_once(CURSOR_SEPARATOR).ok_or_else(invalid_request)?;
            let timestamp = timestamp_text.parse::<i64>().map_err(|_| invalid_request())?;
            if timestamp.to_string() != timestamp_text {
                return Err(invalid_request());
            }
            let run_id = AgentRunId::try_from(run_id.to_owned())?;
            Ok((timestamp, run_id.to_hex()))
        })
        .transpose()
}

fn retires_bus_recipients(current: &AgentRunRecord, next: &AgentRunRecord) -> bool {
    current.resume_session_id != next.resume_session_id
        || (!matches!(
            current.run.state,
            RunState::Completed | RunState::Failed | RunState::Cancelled
        ) && matches!(
            next.run.state,
            RunState::Completed | RunState::Failed | RunState::Cancelled
        ))
}

pub(crate) fn run_key(run_id: &str) -> RecordKey {
    RecordKey::new().text(run_id)
}

fn page_size(limit: u32) -> Result<usize> {
    if limit == 0 || limit > AGENT_RUN_PAGE_LIMIT {
        return Err(invalid_request());
    }
    usize::try_from(limit).map_err(|_| invalid_request())
}

pub(crate) fn load_run(snapshot: &Snapshot, run_id: AgentRunId) -> Result<Record<StoredAgentRun>> {
    snapshot
        .get(&AGENT_RUNS, &run_key(&run_id.to_hex()))?
        .ok_or_else(|| run_error(AgentRunError::NotFound { run_id: run_id.to_hex() }))
}

pub(crate) fn get_record(snapshot: &Snapshot, run_id: AgentRunId) -> Result<AgentRunRecord> {
    run_record(load_run(snapshot, run_id)?.value)
}

pub(crate) fn all_runs(snapshot: &Snapshot) -> Result<Vec<StoredAgentRun>> {
    snapshot.scan_values(&AGENT_RUNS, &RecordKey::new())
}

pub(crate) fn run_state_of(run: &StoredAgentRun) -> Result<RunState> {
    decode(run.state.clone())
}

pub(crate) fn is_terminal_state(state: RunState) -> bool {
    TERMINAL_STATES.contains(&state)
}

fn step_by_event(snapshot: &Snapshot, event_sequence: u64) -> Result<StoredAgentRunStep> {
    snapshot
        .get(&AGENT_RUN_STEPS, &RecordKey::new().u64(event_sequence))?
        .map(|record| record.value)
        .ok_or_else(persistence)
}

pub(crate) fn run_steps(snapshot: &Snapshot, run_id: &str) -> Result<Vec<StoredAgentRunStep>> {
    snapshot
        .scan_prefix(&AGENT_RUN_STEPS_BY_RUN, &run_key(run_id))?
        .into_iter()
        .map(|(_, record)| step_by_event(snapshot, record.value))
        .collect()
}

fn last_step_sequence(snapshot: &Snapshot, run_id: &str) -> Result<u64> {
    let (_, last) = snapshot
        .scan_prefix(&AGENT_RUN_STEPS_BY_RUN, &run_key(run_id))?
        .into_iter()
        .next_back()
        .ok_or_else(persistence)?;
    positive_u64(step_by_event(snapshot, last.value)?.sequence)
}

pub(crate) fn stage_event_clock(snapshot: &Snapshot, writes: &mut WriteSet) -> Result<i64> {
    let clock = snapshot.get(&AGENT_RUN_EVENT_CLOCK, &RecordKey::new())?;
    let (version, last) =
        clock.map_or((RecordVersion::ABSENT, 0), |record| (record.version, record.value));
    let event = last.checked_add(1).ok_or_else(persistence)?;
    if !writes.stages_put(&AGENT_RUN_EVENT_CLOCK, &RecordKey::new()) {
        writes.put_if(&AGENT_RUN_EVENT_CLOCK, &RecordKey::new(), version, &event)?;
    }
    Ok(event)
}

fn stage_step(snapshot: &Snapshot, writes: &mut WriteSet, step: &AgentRunStep) -> Result<()> {
    let event = stage_event_clock(snapshot, writes)?;
    let event_sequence = positive_u64(event)?;
    let mut stored = stored_step(step)?;
    stored.event_sequence = event;
    writes.put_if(
        &AGENT_RUN_STEPS,
        &RecordKey::new().u64(event_sequence),
        RecordVersion::ABSENT,
        &stored,
    )?;
    writes.put(
        &AGENT_RUN_STEPS_BY_RUN,
        &run_key(&stored.run_id).u64(step.sequence),
        &event_sequence,
    )?;
    Ok(())
}

fn live_microvm_session(snapshot: &Snapshot, run_id: &str) -> Result<bool> {
    let stopped = encode(&MicroVmState::Stopped)?;
    for (_, entry) in snapshot.scan_prefix(&MICROVM_SESSIONS_BY_RUN, &run_key(run_id))? {
        let session =
            snapshot.get(&MICROVM_SESSIONS, &run_key(&entry.value))?.ok_or_else(persistence)?.value;
        if session.state != stopped {
            return Ok(true);
        }
    }
    Ok(false)
}

fn occupies_capacity(snapshot: &Snapshot, run: &StoredAgentRun) -> Result<bool> {
    if run.owner_instance_id.is_none() {
        return Ok(false);
    }
    let state = run_state_of(run)?;
    if OCCUPIED_STATES.contains(&state) {
        return Ok(true);
    }
    if state != RunState::RecoveryBlocked {
        return Ok(false);
    }
    live_microvm_session(snapshot, &run.run_id)
}

fn yields_to_author_microvm(run: &StoredAgentRun) -> Result<bool> {
    Ok(decode::<RunKind>(run.kind.clone())? == RunKind::Author
        && matches!(run_state_of(run)?, RunState::Preparing | RunState::Running))
}

fn check_admission(snapshot: &Snapshot, next: &AgentRunRecord, limit: usize) -> Result<()> {
    let next_yields = next.run.kind == RunKind::Author;
    let mut active = 0usize;
    let mut conflicts = 0usize;
    for run in all_runs(snapshot)? {
        if !occupies_capacity(snapshot, &run)? {
            continue;
        }
        active += 1;
        if run.repository_id == next.run.repository_id
            && !(next_yields && yields_to_author_microvm(&run)?)
        {
            conflicts += 1;
        }
    }
    if active >= limit || conflicts > 0 {
        return Err(run_error(AgentRunError::Capacity));
    }
    Ok(())
}

fn reserved_output_count(snapshot: &Snapshot) -> Result<usize> {
    Ok(snapshot.scan_prefix(&AGENT_RUN_UNREAD_OUTPUT, &RecordKey::new())?.len())
}

fn output_unread(run_id: &str) -> Error {
    run_error(AgentRunError::OutputUnread { run_id: run_id.to_owned() })
}

fn stage_output_state(
    writes: &mut WriteSet,
    run_id: &str,
    previous: Option<Record<StoredAgentRunUnreadOutput>>,
    state: Option<String>,
) -> Result<()> {
    let key = run_key(run_id);
    match (previous, state) {
        (None, None) => Ok(()),
        (Some(previous), None) => {
            Ok(writes.delete_if(&AGENT_RUN_UNREAD_OUTPUT, &key, previous.version)?)
        }
        (previous, Some(state)) => {
            if previous.as_ref().is_some_and(|record| record.value.state == state) {
                return Ok(());
            }
            let version = previous.map_or(RecordVersion::ABSENT, |record| record.version);
            Ok(writes.put_if(
                &AGENT_RUN_UNREAD_OUTPUT,
                &key,
                version,
                &StoredAgentRunUnreadOutput { run_id: run_id.to_owned(), state },
            )?)
        }
    }
}

pub(crate) fn stage_insert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &AgentRunRecord,
) -> Result<()> {
    let stored = stored_run(record)?;
    if record.run.state != RunState::Queued
        || record.run.revision != FIRST_REVISION
        || record.run.attempt.value() != FIRST_ATTEMPT
        || record.run.worktree_id.is_some()
        || record.run.failure.is_some()
        || record.run.waiting_reset_at_ms.is_some()
        || record.resume_session_id.is_some()
        || record.run.actual_isolation.is_some()
        || record.run.disposition != WorktreeDisposition::None
        || record.lease_id.is_some()
        || record.owner_instance_id.is_some()
        || record.ended_at_ms.is_some()
    {
        return Err(invalid_request());
    }
    if snapshot.version(&AGENT_RUNS, &run_key(&stored.run_id))? != RecordVersion::ABSENT {
        return Err(persistence());
    }
    stage_run(snapshot, writes, &stored)?;
    stage_step(
        snapshot,
        writes,
        &AgentRunStep {
            run_id: record.run.run_id,
            sequence: FIRST_STEP_SEQUENCE,
            event_sequence: NO_EVENT_SEQUENCE,
            attempt: record.run.attempt,
            revision: record.run.revision,
            run_state: RunState::Queued,
            kind: RunStepKind::Admission,
            state: RunStepState::Succeeded,
            started_at_ms: record.run.created_at_ms,
            finished_at_ms: Some(record.run.created_at_ms),
            failure: None,
        },
    )
}

pub(crate) fn stage_transition(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: AgentRunId,
    revision: u64,
    next: &AgentRunRecord,
    step: &AgentRunStep,
    output: TransitionOutputPolicy,
) -> Result<(AgentRun, AgentRunRecord)> {
    let TransitionOutputPolicy { capacity, retain_unread, requeue_output, admission_capacity } =
        output;
    let stored_next = stored_run(next)?;
    if next.run.run_id != run_id
        || step.run_id != run_id
        || step.event_sequence != NO_EVENT_SEQUENCE
    {
        return Err(invalid_request());
    }
    let current = get_record(snapshot, run_id)?;
    if current.run.revision != revision {
        return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
    }
    if next.run.revision != revision.checked_add(1).ok_or_else(invalid_request)?
        || step.revision != next.run.revision
        || step.attempt != next.run.attempt
        || step.run_state != next.run.state
    {
        return Err(invalid_request());
    }
    if current.run.repository_id != next.run.repository_id
        || current.run.run_group_id != next.run.run_group_id
        || current.run.kind != next.run.kind
        || current.run.required_isolation != next.run.required_isolation
        || current.task_ref != next.task_ref
        || current.input != next.input
        || current.run.created_at_ms != next.run.created_at_ms
        || next.run.updated_at_ms < current.run.updated_at_ms
        || next.run.attempt.value() < current.run.attempt.value()
        || next.run.attempt.value()
            > current.run.attempt.value().checked_add(1).ok_or_else(invalid_request)?
        || next.run.attempt != current.run.attempt
            && !matches!(
                (current.run.state, next.run.state),
                (RunState::Queued, RunState::Preparing)
                    | (
                        RunState::Idle | RunState::Paused | RunState::RecoveryBlocked,
                        RunState::Queued
                    )
                    | (RunState::Running, RunState::Queued)
                    | (RunState::WaitingForAccount, RunState::Queued)
            )
        || matches!(
            (current.run.state, next.run.state),
            (
                RunState::Idle
                    | RunState::Paused
                    | RunState::RecoveryBlocked
                    | RunState::Running
                    | RunState::WaitingForAccount,
                RunState::Queued
            )
        ) && next.run.attempt == current.run.attempt
        || current.run.worktree_id.is_some()
            && (current.run.worktree_id != next.run.worktree_id
                || current.run.worktree_path != next.run.worktree_path
                || current.worktree_admin_identity != next.worktree_admin_identity)
        || step.finished_at_ms.is_some_and(|finished| finished < step.started_at_ms)
        || (current.run.worktree_id.is_none() && next.run.worktree_id.is_some())
            && (!matches!(current.run.state, RunState::Preparing | RunState::RecoveryBlocked)
                || next.run.state != RunState::Preparing
                || step.kind != RunStepKind::WorktreeCreate)
        || matches!(current.run.state, RunState::Completed | RunState::Failed | RunState::Cancelled)
            && (current.run.state != next.run.state
                || current.run.worktree_id != next.run.worktree_id
                || current.run.worktree_path != next.run.worktree_path
                || current.worktree_admin_identity != next.worktree_admin_identity
                || current.run.actual_isolation != next.run.actual_isolation
                || current.run.attempt != next.run.attempt
                || current.run.failure != next.run.failure
                || current.lease_id != next.lease_id
                || current.lease_fence != next.lease_fence
                || current.owner_instance_id != next.owner_instance_id
                || current.ended_at_ms != next.ended_at_ms)
    {
        return Err(invalid_request());
    }
    if !valid_transition(current.run.state, next.run.state, step.kind) {
        return Err(run_error(AgentRunError::InvalidTransition {
            from: encode(&current.run.state)?,
            to: encode(&next.run.state)?,
        }));
    }
    let hex = run_id.to_hex();
    let output_record = snapshot.get(&AGENT_RUN_UNREAD_OUTPUT, &run_key(&hex))?;
    let mut output_state = output_record.as_ref().map(|record| record.value.state.clone());
    if let Some(admission_limit) = admission_capacity {
        if current.run.state != RunState::Queued
            || next.run.state != RunState::Preparing
            || step.kind != RunStepKind::Admission
            || next.owner_instance_id.is_none()
        {
            return Err(invalid_request());
        }
        check_admission(snapshot, next, admission_limit)?;
        let output_capacity = capacity.ok_or_else(invalid_request)?;
        match output_state.as_deref() {
            Some(OUTPUT_PENDING) => {}
            Some(_) => return Err(output_unread(&hex)),
            None => {
                if reserved_output_count(snapshot)? >= output_capacity {
                    return Err(run_error(AgentRunError::OutputRetentionCapacity));
                }
                output_state = Some(OUTPUT_PENDING.to_owned());
            }
        }
    }
    if current.run.state == RunState::Running
        && matches!(next.run.state, RunState::Queued | RunState::WaitingForAccount)
    {
        output_state = None;
    }
    if requeue_output {
        if !matches!(current.run.state, RunState::Paused | RunState::Idle)
            || next.run.state != RunState::Queued
            || step.kind != RunStepKind::Reconcile
        {
            return Err(invalid_request());
        }
        match output_state.as_deref() {
            Some(OUTPUT_UNREAD) if retain_unread && current.run.state == RunState::Idle => {
                output_state = None;
            }
            Some(_) => return Err(output_unread(&hex)),
            None => {}
        }
        stage_restart(snapshot, writes, &hex)?;
    }
    let sequence = last_step_sequence(snapshot, &hex)?.checked_add(1).ok_or_else(persistence)?;
    if step.sequence != sequence {
        return Err(run_error(AgentRunError::StepConflict { run_id: hex }));
    }
    stage_run(snapshot, writes, &stored_next)?;
    stage_step(snapshot, writes, step)?;
    if is_terminal_state(next.run.state) {
        stage_ended_run(writes, run_id)?;
    }
    if next.run.state == RunState::Running {
        if output_state.as_deref() == Some(OUTPUT_PENDING) {
            output_state = Some(OUTPUT_UNREAD.to_owned());
        }
    } else if matches!(next.run.state, RunState::Failed | RunState::Cancelled)
        && output_state.as_deref() == Some(OUTPUT_PENDING)
    {
        output_state = None;
    }
    stage_output_state(writes, &run_id.to_hex(), output_record, output_state)?;
    Ok((next.run.clone(), current))
}

fn has_unread_output(snapshot: &Snapshot, run_id: AgentRunId) -> Result<bool> {
    Ok(snapshot
        .get(&AGENT_RUN_UNREAD_OUTPUT, &run_key(&run_id.to_hex()))?
        .is_some_and(|record| record.value.state == OUTPUT_UNREAD))
}

fn release_pending_output(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: AgentRunId,
) -> Result<()> {
    let hex = run_id.to_hex();
    match snapshot.get(&AGENT_RUN_UNREAD_OUTPUT, &run_key(&hex))? {
        Some(record) if record.value.state == OUTPUT_PENDING => {
            stage_output_state(writes, &hex, Some(record), None)
        }
        _ => Ok(()),
    }
}

fn consume_unread_output(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: AgentRunId,
) -> Result<()> {
    let hex = run_id.to_hex();
    match snapshot.get(&AGENT_RUN_UNREAD_OUTPUT, &run_key(&hex))? {
        Some(record) if record.value.state == OUTPUT_UNREAD => {
            stage_output_state(writes, &hex, Some(record), None)
        }
        _ => Err(persistence()),
    }
}

fn terminal_output_reservations(snapshot: &Snapshot) -> Result<Vec<AgentRunId>> {
    let mut run_ids = Vec::new();
    for (_, record) in snapshot.scan_prefix(&AGENT_RUN_UNREAD_OUTPUT, &RecordKey::new())? {
        let run_id = record.value.run_id;
        let Some(run) = snapshot.get(&AGENT_RUNS, &run_key(&run_id))? else { continue };
        if is_terminal_state(run_state_of(&run.value)?) {
            run_ids.push(AgentRunId::try_from(run_id).map_err(|_| persistence())?);
        }
    }
    Ok(run_ids)
}

fn release_terminal_output(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: AgentRunId,
) -> Result<()> {
    let hex = run_id.to_hex();
    let run = snapshot.get(&AGENT_RUNS, &run_key(&hex))?.ok_or_else(persistence)?;
    if !is_terminal_state(run_state_of(&run.value)?) {
        return Err(invalid_request());
    }
    let previous = snapshot.get(&AGENT_RUN_UNREAD_OUTPUT, &run_key(&hex))?;
    stage_output_state(writes, &hex, previous, None)
}

fn select_page(
    runs: Vec<StoredAgentRun>,
    cursor: Option<&str>,
    limit: u32,
) -> Result<AgentRunRecordPage> {
    let size = page_size(limit)?;
    let cursor = parse_cursor(cursor)?;
    let mut runs: Vec<StoredAgentRun> = runs
        .into_iter()
        .filter(|run| {
            cursor.as_ref().is_none_or(|(timestamp, run_id)| {
                (run.created_at_ms, run.run_id.as_str()) < (*timestamp, run_id.as_str())
            })
        })
        .collect();
    runs.sort_by(|left, right| {
        (right.created_at_ms, &right.run_id).cmp(&(left.created_at_ms, &left.run_id))
    });
    let has_more = runs.len() >= size + PAGE_PROBE;
    runs.truncate(size);
    let next_cursor = if has_more {
        runs.last().map(|run| format!("{}{CURSOR_SEPARATOR}{}", run.created_at_ms, run.run_id))
    } else {
        None
    };
    let rows = runs.into_iter().map(run_record).collect::<Result<Vec<_>>>()?;
    Ok(AgentRunRecordPage { rows, next_cursor })
}

fn list_runs(
    snapshot: &Snapshot,
    repository_id: &str,
    created_since_ms: Option<i64>,
    cursor: Option<&str>,
    limit: u32,
) -> Result<AgentRunPage> {
    validate_repository_id(repository_id)?;
    page_size(limit)?;
    let runs = all_runs(snapshot)?
        .into_iter()
        .filter(|run| {
            run.repository_id == repository_id
                && created_since_ms.is_none_or(|since| run.created_at_ms >= since)
        })
        .collect();
    let page = select_page(runs, cursor, limit)?;
    AgentRunPage::new(page.rows.into_iter().map(|record| record.run).collect(), page.next_cursor)
}

fn list_all(snapshot: &Snapshot, cursor: Option<&str>, limit: u32) -> Result<AgentRunPage> {
    let page = select_page(all_runs(snapshot)?, cursor, limit)?;
    AgentRunPage::new(page.rows.into_iter().map(|record| record.run).collect(), page.next_cursor)
}

fn list_open(
    snapshot: &Snapshot,
    ended_since_ms: Option<i64>,
    cursor: Option<&str>,
    limit: u32,
) -> Result<AgentRunRecordPage> {
    let mut runs = Vec::new();
    for run in all_runs(snapshot)? {
        let ended_lately =
            ended_since_ms.is_some_and(|since| run.ended_at_ms.is_some_and(|ended| ended >= since));
        if ended_lately || !is_terminal_state(run_state_of(&run)?) {
            runs.push(run);
        }
    }
    select_page(runs, cursor, limit)
}

fn list_queued_in_admission_order(snapshot: &Snapshot) -> Result<Vec<AgentRunRecord>> {
    let mut queued = Vec::new();
    for run in all_runs(snapshot)? {
        if run_state_of(&run)? != RunState::Queued
            || matches!(
                decode::<RunKind>(run.kind.clone())?,
                RunKind::UserLayerBuild | RunKind::AccountSignIn
            )
        {
            continue;
        }
        let first_event = run_steps(snapshot, &run.run_id)?
            .into_iter()
            .filter(|step| step.run_state == QUEUED_RUN_STATE && step.attempt == run.attempt)
            .map(|step| step.event_sequence)
            .min();
        if let Some(first_event) = first_event {
            queued.push((first_event, run));
        }
    }
    queued.sort_by(|left, right| (left.0, &left.1.run_id).cmp(&(right.0, &right.1.run_id)));
    queued.into_iter().map(|(_, run)| run_record(run)).collect()
}

pub(crate) fn steps_since(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    after_sequence: Option<u64>,
    limit: u32,
) -> Result<Vec<AgentRunStep>> {
    load_run(snapshot, run_id)?;
    let size = page_size(limit)?;
    let from = match after_sequence {
        Some(after) => after.checked_add(1),
        None => Some(FIRST_STEP_SEQUENCE),
    };
    let Some(from) = from else { return Ok(Vec::new()) };
    let prefix = run_key(&run_id.to_hex());
    snapshot
        .scan_prefix_from(
            &AGENT_RUN_STEPS_BY_RUN,
            &prefix,
            &run_key(&run_id.to_hex()).u64(from),
            size,
        )?
        .into_iter()
        .map(|(_, record)| run_step(step_by_event(snapshot, record.value)?))
        .collect()
}

fn events_since(
    snapshot: &Snapshot,
    repository_id: Option<&str>,
    sequence: u64,
    limit: u32,
) -> Result<Vec<AgentRunEvent>> {
    repository_id.map(validate_repository_id).transpose()?;
    let size = page_size(limit)?;
    let mut events = Vec::new();
    let mut in_repository: HashMap<String, bool> = HashMap::new();
    let Some(mut from) = sequence.checked_add(1) else { return Ok(events) };
    loop {
        let chunk = snapshot.scan_prefix_from(
            &AGENT_RUN_STEPS,
            &RecordKey::new(),
            &RecordKey::new().u64(from),
            EVENT_SCAN_BATCH,
        )?;
        let Some((_, last)) = chunk.last() else { return Ok(events) };
        let next_from = positive_u64(last.value.event_sequence)?.checked_add(1);
        for (_, record) in &chunk {
            let step = &record.value;
            let belongs = match (repository_id, in_repository.get(&step.run_id)) {
                (None, _) => true,
                (Some(_), Some(belongs)) => *belongs,
                (Some(repository_id), None) => {
                    let belongs = snapshot
                        .get(&AGENT_RUNS, &run_key(&step.run_id))?
                        .is_some_and(|run| run.value.repository_id == repository_id);
                    in_repository.insert(step.run_id.clone(), belongs);
                    belongs
                }
            };
            if !belongs {
                continue;
            }
            events.push(AgentRunEvent {
                run_id: AgentRunId::try_from(step.run_id.clone()).map_err(|_| persistence())?,
                state: decode(step.run_state.clone())?,
                revision: positive_u64(step.revision)?,
                sequence: positive_u64(step.event_sequence)?,
                failure: decode_optional_failure(step.failure_code.clone())?,
            });
            if events.len() == size {
                return Ok(events);
            }
        }
        let Some(next_from) = next_from else { return Ok(events) };
        from = next_from;
    }
}

fn has_active_inbox_wake(snapshot: &Snapshot, run_id: AgentRunId) -> Result<bool> {
    let steps = run_steps(snapshot, &run_id.to_hex())?;
    let Some(idle_revision) = steps
        .iter()
        .filter(|step| step.run_state == IDLE_RUN_STATE)
        .map(|step| step.revision)
        .max()
    else {
        return Ok(false);
    };
    let resumed_revision =
        idle_revision.checked_add(NEXT_INBOX_REVISION).ok_or_else(persistence)?;
    Ok(steps
        .iter()
        .any(|step| step.revision == resumed_revision && step.run_state == QUEUED_RUN_STATE))
}

impl SqlStore {
    pub(crate) async fn read_runs<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Snapshot) -> Result<T> + Send + 'static,
    {
        self.read_snapshot(work).await.map_err(typed_store_error)
    }

    pub(crate) async fn commit_runs<T, F>(&self, payload: PayloadBytes, stage: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnMut(&Snapshot, &mut WriteSet) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.write(payload, move || durable.update(stage)).await.map_err(typed_store_error)
    }

    pub async fn pending_agent_run_inbox_wake(
        &self,
        run_id: AgentRunId,
        revision: u64,
    ) -> Result<Option<String>> {
        pending_run_inbox_wake(self.durable(), &run_id.to_hex(), positive_i64(revision)?)
    }

    pub async fn record_agent_run_inbox_wake(
        &self,
        run_id: AgentRunId,
        delivery_id: String,
        revision: u64,
    ) -> Result<()> {
        record_run_inbox_wake(
            self.durable(),
            StoredAgentRunInboxWake {
                run_id: run_id.to_hex(),
                delivery_id,
                wake_revision: positive_i64(revision)?,
            },
        )
    }

    pub async fn agent_run_has_active_inbox_wake(&self, run_id: AgentRunId) -> Result<bool> {
        self.read_runs(move |snapshot| has_active_inbox_wake(snapshot, run_id)).await
    }

    pub async fn agent_run_has_unread_output(&self, run_id: AgentRunId) -> Result<bool> {
        self.read_runs(move |snapshot| has_unread_output(snapshot, run_id)).await
    }

    pub async fn release_agent_run_pending_output(&self, run_id: AgentRunId) -> Result<()> {
        self.commit_runs(payload_bytes_of(&run_id)?, move |snapshot, writes| {
            release_pending_output(snapshot, writes, run_id)
        })
        .await
    }

    pub async fn terminal_agent_run_output_reservations(&self) -> Result<Vec<AgentRunId>> {
        self.commit_runs(payload_bytes_of(&())?, |snapshot, _| {
            terminal_output_reservations(snapshot)
        })
        .await
    }

    pub async fn release_terminal_agent_run_output(&self, run_id: AgentRunId) -> Result<()> {
        self.commit_runs(payload_bytes_of(&run_id)?, move |snapshot, writes| {
            release_terminal_output(snapshot, writes, run_id)
        })
        .await
    }

    pub async fn consume_agent_run_unread_output(&self, run_id: AgentRunId) -> Result<()> {
        self.commit_runs(payload_bytes_of(&run_id)?, move |snapshot, writes| {
            consume_unread_output(snapshot, writes, run_id)
        })
        .await
    }

    pub async fn insert_agent_run(&self, record: AgentRunRecord) -> Result<()> {
        let payload = payload_bytes_of(&record)?;
        self.commit_runs(payload, move |snapshot, writes| stage_insert(snapshot, writes, &record))
            .await
    }

    fn sync_bus_session(&self, current: &AgentRunRecord, next: &AgentRunRecord) -> Result<()> {
        sync_agent_run(
            self.durable(),
            &stored_run(next)?,
            current.resume_session_id.as_ref().map(CliSessionId::as_str),
        )
    }

    pub async fn get_agent_run(&self, run_id: AgentRunId) -> Result<AgentRunRecord> {
        self.read_runs(move |snapshot| get_record(snapshot, run_id)).await
    }

    async fn transition_run(
        &self,
        payload: PayloadBytes,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        output: TransitionOutputPolicy,
    ) -> Result<AgentRun> {
        let staged_next = next.clone();
        let (run, current) = Box::pin(self.commit_runs(payload, move |snapshot, writes| {
            stage_transition(snapshot, writes, run_id, revision, &next, &step, output)
        }))
        .await?;
        self.publish_run_state(run_id, staged_next.run.state)?;
        self.sync_bus_session(&current, &staged_next)?;
        if retires_bus_recipients(&current, &staged_next) {
            self.notify_bus_receipt_changes()?;
        }
        Ok(run)
    }

    pub async fn transition_agent_run(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
    ) -> Result<AgentRun> {
        let payload = payload_bytes_of(&(&next, &revision, &run_id, &step))?;
        self.transition_run(payload, run_id, revision, next, step, TransitionOutputPolicy::NONE)
            .await
    }

    pub async fn transition_agent_run_admitting(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        capacity: usize,
        output_capacity: usize,
    ) -> Result<AgentRun> {
        let payload =
            payload_bytes_of(&(&capacity, &next, &output_capacity, &revision, &run_id, &step))?;
        self.transition_run(
            payload,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                capacity: Some(output_capacity),
                admission_capacity: Some(capacity),
                ..TransitionOutputPolicy::NONE
            },
        )
        .await
    }

    pub async fn transition_agent_run_requeueing_output(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        retain_unread: bool,
    ) -> Result<AgentRun> {
        let payload = payload_bytes_of(&(&next, &retain_unread, &revision, &run_id, &step))?;
        self.transition_run(
            payload,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                retain_unread,
                requeue_output: true,
                ..TransitionOutputPolicy::NONE
            },
        )
        .await
    }

    pub async fn agent_run_event_clock(&self) -> Result<u64> {
        self.read_runs(|snapshot| {
            snapshot
                .get(&AGENT_RUN_EVENT_CLOCK, &RecordKey::new())?
                .map_or(Ok(0), |record| positive_u64(record.value))
        })
        .await
    }

    pub async fn agent_run_records(
        &self,
        repository_ids: BTreeSet<String>,
    ) -> Result<Vec<Result<AgentRunRecord>>> {
        self.read_runs(move |snapshot| {
            repository_ids.iter().try_for_each(|id| validate_repository_id(id))?;
            Ok(all_runs(snapshot)?
                .into_iter()
                .filter(|run| repository_ids.contains(&run.repository_id))
                .map(run_record)
                .collect())
        })
        .await
    }

    pub async fn list_agent_runs(
        &self,
        repository_id: String,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        self.list_agent_runs_since(repository_id, None, cursor, limit).await
    }

    pub async fn list_agent_runs_since(
        &self,
        repository_id: String,
        created_since_ms: Option<i64>,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        self.read_runs(move |snapshot| {
            list_runs(snapshot, &repository_id, created_since_ms, cursor.as_deref(), limit)
        })
        .await
    }

    pub async fn list_all_agent_runs(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        self.read_runs(move |snapshot| list_all(snapshot, cursor.as_deref(), limit)).await
    }

    pub async fn list_agent_runs_for_reconcile(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunRecordPage> {
        self.list_agent_runs_open_or_ended_since(None, cursor, limit).await
    }

    pub async fn list_agent_runs_open_or_ended_since(
        &self,
        ended_since_ms: Option<i64>,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunRecordPage> {
        self.read_runs(move |snapshot| {
            list_open(snapshot, ended_since_ms, cursor.as_deref(), limit)
        })
        .await
    }

    pub async fn list_queued_agent_runs_in_admission_order(&self) -> Result<Vec<AgentRunRecord>> {
        self.read_runs(list_queued_in_admission_order).await
    }

    pub fn agent_runs_at_work(&self) -> Result<Vec<AgentRunRecord>> {
        let snapshot = self.durable().snapshot()?;
        let mut at_work = Vec::new();
        for run in all_runs(&snapshot)? {
            let record = run_record(run)?;
            if matches!(
                record.run.state,
                RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling
            ) {
                at_work.push(record);
            }
        }
        Ok(at_work)
    }

    pub fn repository_has_microvm_agent_run(&self, repository_id: &str) -> Result<bool> {
        validate_repository_id(repository_id)?;
        let snapshot = self.durable().snapshot()?;
        for run in all_runs(&snapshot)? {
            if run.repository_id == repository_id
                && decode_stored_isolation(run.required_isolation.clone())?
                    == IsolationClass::MicroVm
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn agent_run_events_since(
        &self,
        repository_id: String,
        sequence: u64,
        limit: u32,
    ) -> Result<Vec<AgentRunEvent>> {
        self.read_runs(move |snapshot| {
            events_since(snapshot, Some(&repository_id), sequence, limit)
        })
        .await
    }

    pub async fn all_agent_run_events_since(
        &self,
        sequence: u64,
        limit: u32,
    ) -> Result<Vec<AgentRunEvent>> {
        self.read_runs(move |snapshot| events_since(snapshot, None, sequence, limit)).await
    }
}
