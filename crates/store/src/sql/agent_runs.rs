use diesel::dsl::{max, min};
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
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

use crate::sql::bus::sync_session_principal;
use crate::sql::error::{map_backend_error, write_transaction};
use crate::sql::schema::{
    agent_run_inbox_wakes, agent_run_process_identity, agent_run_steps, agent_run_unread_output,
    agent_runs, bus_deliveries, bus_principals, microvm_sessions,
};
use crate::sql::tables::AGENT_RUNS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub const AGENT_RUN_PAGE_LIMIT: u32 = 100;
const PAGE_PROBE: u32 = 1;
const FIRST_REVISION: u64 = 0;
const FIRST_ATTEMPT: u64 = 0;
const FIRST_STEP_SEQUENCE: u64 = 1;
const NO_EVENT_SEQUENCE: u64 = 0;
const CURSOR_SEPARATOR: char = ':';
const MAX_CURSOR_BYTES: usize = 64;
const MAX_TASK_REF_BYTES: usize = 4096;
const MAX_METADATA_BYTES: usize = 4096;
const MAX_PROCESS_IDENTITY_BYTES: usize = 4096;
const PROCESS_IDENTITY_OPERATION: &str = "agent_run_process_identity";
const PROCESS_EXIT_UNOBSERVED: i32 = 0;
const PROCESS_EXIT_OBSERVED: i32 = 1;
const INSERT_OPERATION: &str = "agent_run_insert";
const RUN_RECORD_OPERATION: &str = "agent_run_record";
const RECONCILE_OPERATION: &str = "agent_run_reconcile";
const TRANSITION_OPERATION: &str = "agent_run_transition";
const OUTPUT_RESERVE_OPERATION: &str = "agent_run_output_reserve";
const OUTPUT_RELEASE_OPERATION: &str = "agent_run_output_release";
const OUTPUT_PENDING: &str = "pending";
const OUTPUT_UNREAD: &str = "unread";
const OCCUPIED_STATES: [RunState; 4] =
    [RunState::Preparing, RunState::Running, RunState::Pausing, RunState::Cancelling];
const TERMINAL_STATES: [RunState; 3] = [RunState::Completed, RunState::Failed, RunState::Cancelled];

struct TransitionOutputPolicy {
    capacity: Option<usize>,
    retain_unread: bool,
    requeue_output: bool,
    admission_capacity: Option<usize>,
}
const AGENT_RUN_PRINCIPAL: &str = "agent_run";
const AGENT_SESSION_PRINCIPAL: &str = "agent_session";
const PENDING_BUS_DELIVERY: &str = "pending";
const IDLE_RUN_STATE: &str = "idle";
const QUEUED_RUN_STATE: &str = "queued";
const NEXT_INBOX_REVISION: i64 = 1;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunProcessIdentity {
    pub identity_json: Option<String>,
    pub observed_exit: bool,
}

#[derive(Queryable, Insertable)]
#[diesel(table_name = agent_run_process_identity)]
struct DbAgentRunProcessIdentity {
    run_id: String,
    attempt: i64,
    fence: i64,
    identity_json: Option<String>,
    observed_exit: i32,
}

#[derive(Debug, Clone, Queryable, Insertable, AsChangeset)]
#[diesel(table_name = agent_runs, treat_none_as_null = true)]
struct DbAgentRun {
    run_id: String,
    run_group_id: String,
    repository_id: String,
    worktree_id: Option<String>,
    worktree_path: Option<String>,
    worktree_admin_identity: Option<String>,
    kind: String,
    task_ref: String,
    state: String,
    required_isolation: String,
    actual_isolation: Option<String>,
    attempt: i64,
    revision: i64,
    lease_id: Option<String>,
    lease_fence: Option<i64>,
    owner_instance_id: Option<String>,
    disposition: String,
    failure_code: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    ended_at_ms: Option<i64>,
    input_json: Option<String>,
    source_worktree_path: Option<String>,
    waiting_reset_at_ms: Option<i64>,
    resume_session_id: Option<String>,
    display_name: Option<String>,
    provider: Option<String>,
    ticket_ref: Option<String>,
}

#[derive(Debug, Clone, Queryable)]
struct DbAgentRunStep {
    event_sequence: i64,
    run_id: String,
    sequence: i64,
    attempt: i64,
    revision: i64,
    run_state: String,
    kind: String,
    state: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    failure_code: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = agent_run_steps)]
struct NewAgentRunStep {
    run_id: String,
    sequence: i64,
    attempt: i64,
    revision: i64,
    run_state: String,
    kind: String,
    state: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    failure_code: Option<String>,
}

fn run_error(reason: AgentRunError) -> Error {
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
        typed @ Error::StoreBusy { .. } => typed,
        _ => persistence(),
    }
}

fn run_backend_error(error: DieselError) -> Error {
    typed_store_error(map_backend_error(RUN_RECORD_OPERATION, AGENT_RUNS_TABLE, error))
}

fn process_identity_backend_error(error: DieselError) -> Error {
    typed_store_error(map_backend_error(PROCESS_IDENTITY_OPERATION, AGENT_RUNS_TABLE, error))
}

fn encoded_terminal_states() -> Result<Vec<String>> {
    TERMINAL_STATES.iter().map(encode).collect()
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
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

fn decode_optional<T: DeserializeOwned>(value: Option<String>) -> Result<Option<T>> {
    value.map(decode).transpose()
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

impl DbAgentRun {
    fn from_record(record: &AgentRunRecord) -> Result<Self> {
        validate_record(record)?;
        let run = &record.run;
        Ok(Self {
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

    fn into_record(self) -> Result<AgentRunRecord> {
        let run = AgentRun {
            run_id: AgentRunId::try_from(self.run_id).map_err(|_| persistence())?,
            run_group_id: RunGroupId::new(self.run_group_id).map_err(|_| persistence())?,
            repository_id: self.repository_id,
            display_name: self.display_name,
            provider: self.provider,
            ticket_ref: self.ticket_ref,
            worktree_id: self
                .worktree_id
                .map(WorktreeId::try_from)
                .transpose()
                .map_err(|_| persistence())?,
            worktree_path: self.worktree_path,
            kind: decode::<RunKind>(self.kind)?,
            state: decode::<RunState>(self.state)?,
            required_isolation: decode::<IsolationClass>(self.required_isolation)?,
            actual_isolation: decode_optional::<IsolationClass>(self.actual_isolation)?,
            attempt: RunAttempt::new(positive_u64(self.attempt)?),
            revision: positive_u64(self.revision)?,
            disposition: decode::<WorktreeDisposition>(self.disposition)?,
            failure: decode_optional_failure(self.failure_code)?,
            waiting_reset_at_ms: self.waiting_reset_at_ms,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        };
        let record = AgentRunRecord {
            run,
            resume_session_id: self
                .resume_session_id
                .map(CliSessionId::new)
                .transpose()
                .map_err(|_| persistence())?,
            source_worktree_path: self.source_worktree_path,
            task_ref: self.task_ref,
            input: self
                .input_json
                .map(|json| serde_json::from_str(&json).map_err(|_| persistence()))
                .transpose()?,
            worktree_admin_identity: self.worktree_admin_identity,
            lease_id: self.lease_id,
            lease_fence: self.lease_fence.map(positive_u64).transpose()?,
            owner_instance_id: self.owner_instance_id,
            ended_at_ms: self.ended_at_ms,
        };
        validate_record(&record).map_err(|_| persistence())?;
        Ok(record)
    }
}

impl NewAgentRunStep {
    fn from_step(step: &AgentRunStep) -> Result<Self> {
        Ok(Self {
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
}

impl DbAgentRunStep {
    fn into_step(self) -> Result<AgentRunStep> {
        Ok(AgentRunStep {
            run_id: AgentRunId::try_from(self.run_id).map_err(|_| persistence())?,
            sequence: positive_u64(self.sequence)?,
            event_sequence: positive_u64(self.event_sequence)?,
            attempt: RunAttempt::new(positive_u64(self.attempt)?),
            revision: positive_u64(self.revision)?,
            run_state: decode::<RunState>(self.run_state)?,
            kind: decode::<RunStepKind>(self.kind)?,
            state: decode::<RunStepState>(self.state)?,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            failure: decode_optional_failure(self.failure_code)?,
        })
    }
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

fn page_limit(limit: u32) -> Result<i64> {
    if limit == 0 || limit > AGENT_RUN_PAGE_LIMIT {
        return Err(invalid_request());
    }
    Ok(i64::from(limit + PAGE_PROBE))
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

fn page_records(rows: Vec<DbAgentRun>, limit: u32) -> Result<AgentRunRecordPage> {
    let has_more = rows.len() > limit as usize;
    let mut rows = rows;
    rows.truncate(limit as usize);
    let next_cursor = if has_more {
        rows.last().map(|row| format!("{}:{}", row.created_at_ms, row.run_id))
    } else {
        None
    };
    let rows = rows.into_iter().map(DbAgentRun::into_record).collect::<Result<Vec<_>>>()?;
    Ok(AgentRunRecordPage { rows, next_cursor })
}

fn page(rows: Vec<DbAgentRun>, limit: u32) -> Result<AgentRunPage> {
    let records = page_records(rows, limit)?;
    AgentRunPage::new(
        records.rows.into_iter().map(|record| record.run).collect(),
        records.next_cursor,
    )
}

pub struct AgentRunRepository;

impl AgentRunRepository {
    fn check_process_attempt(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<()> {
        let current = Self::get(connection, run_id)?;
        if current.run.attempt != attempt || current.lease_fence != Some(fence) {
            return Err(invalid_request());
        }
        Ok(())
    }

    pub fn record_process_identity(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
        identity_json: &str,
    ) -> Result<()> {
        if identity_json.is_empty() || identity_json.len() > MAX_PROCESS_IDENTITY_BYTES {
            return Err(invalid_request());
        }
        write_transaction(connection, PROCESS_IDENTITY_OPERATION, AGENT_RUNS_TABLE, |connection| {
            Self::check_process_attempt(connection, run_id, attempt, fence)?;
            let key = run_id.to_hex();
            let attempt_number = positive_i64(attempt.value())?;
            let fence_number = positive_i64(fence)?;
            let prior = agent_run_process_identity::table
                .find(&key)
                .first::<DbAgentRunProcessIdentity>(connection)
                .optional()
                .map_err(process_identity_backend_error)?;
            if prior
                .as_ref()
                .is_some_and(|row| row.attempt == attempt_number && row.fence == fence_number)
            {
                return Err(invalid_request());
            }
            diesel::delete(agent_run_process_identity::table.find(&key))
                .execute(connection)
                .map_err(process_identity_backend_error)?;
            diesel::insert_into(agent_run_process_identity::table)
                .values(DbAgentRunProcessIdentity {
                    run_id: key,
                    attempt: attempt_number,
                    fence: fence_number,
                    identity_json: Some(identity_json.to_owned()),
                    observed_exit: PROCESS_EXIT_UNOBSERVED,
                })
                .execute(connection)
                .map_err(process_identity_backend_error)?;
            Ok(())
        })
    }

    pub fn record_process_exit(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<()> {
        write_transaction(connection, PROCESS_IDENTITY_OPERATION, AGENT_RUNS_TABLE, |connection| {
            Self::check_process_attempt(connection, run_id, attempt, fence)?;
            let key = run_id.to_hex();
            let row = agent_run_process_identity::table
                .find(&key)
                .first::<DbAgentRunProcessIdentity>(connection)
                .optional()
                .map_err(process_identity_backend_error)?;
            match row {
                Some(row)
                    if row.attempt == positive_i64(attempt.value())?
                        && row.fence == positive_i64(fence)? =>
                {
                    diesel::update(agent_run_process_identity::table.find(&key))
                        .set(agent_run_process_identity::observed_exit.eq(PROCESS_EXIT_OBSERVED))
                        .execute(connection)
                        .map_err(process_identity_backend_error)?;
                }
                Some(_) => return Err(invalid_request()),
                None => {
                    diesel::insert_into(agent_run_process_identity::table)
                        .values(DbAgentRunProcessIdentity {
                            run_id: key,
                            attempt: positive_i64(attempt.value())?,
                            fence: positive_i64(fence)?,
                            identity_json: None,
                            observed_exit: PROCESS_EXIT_OBSERVED,
                        })
                        .execute(connection)
                        .map_err(process_identity_backend_error)?;
                }
            }
            Ok(())
        })
    }

    pub fn get_process_identity(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<Option<AgentRunProcessIdentity>> {
        let row = agent_run_process_identity::table
            .find(run_id.to_hex())
            .first::<DbAgentRunProcessIdentity>(connection)
            .optional()
            .map_err(process_identity_backend_error)?;
        let attempt_number = positive_i64(attempt.value())?;
        let fence_number = positive_i64(fence)?;
        Ok(row.filter(|row| row.attempt == attempt_number && row.fence == fence_number).map(
            |row| AgentRunProcessIdentity {
                identity_json: row.identity_json,
                observed_exit: row.observed_exit == PROCESS_EXIT_OBSERVED,
            },
        ))
    }

    pub fn list_terminal_direct_process_identities(
        connection: &mut SqliteConnection,
        after: Option<AgentRunId>,
        limit: u32,
    ) -> Result<Vec<(AgentRunId, RunAttempt, u64)>> {
        let mut query = agent_run_process_identity::table
            .inner_join(agent_runs::table)
            .filter(agent_runs::required_isolation.eq_any([
                encode(&IsolationClass::DirectProcess)?,
                encode(&IsolationClass::OsSandbox)?,
            ]))
            .filter(agent_runs::state.eq_any([
                encode(&RunState::Completed)?,
                encode(&RunState::Failed)?,
                encode(&RunState::Cancelled)?,
                encode(&RunState::Paused)?,
            ]))
            .into_boxed();
        if let Some(after) = after {
            query = query.filter(agent_run_process_identity::run_id.gt(after.to_hex()));
        }
        let rows: Vec<(String, i64, i64)> = query
            .select((
                agent_run_process_identity::run_id,
                agent_run_process_identity::attempt,
                agent_run_process_identity::fence,
            ))
            .order(agent_run_process_identity::run_id.asc())
            .limit(page_limit(limit)? - i64::from(PAGE_PROBE))
            .load(connection)
            .map_err(|error| map_backend_error(RECONCILE_OPERATION, AGENT_RUNS_TABLE, error))?;
        rows.into_iter()
            .map(|(run_id, attempt, fence)| {
                Ok((
                    AgentRunId::try_from(run_id).map_err(|_| persistence())?,
                    RunAttempt::new(positive_u64(attempt)?),
                    positive_u64(fence)?,
                ))
            })
            .collect()
    }

    pub fn clear_process_identity(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<()> {
        diesel::delete(
            agent_run_process_identity::table
                .find(run_id.to_hex())
                .filter(agent_run_process_identity::attempt.eq(positive_i64(attempt.value())?))
                .filter(agent_run_process_identity::fence.eq(positive_i64(fence)?)),
        )
        .execute(connection)
        .map_err(process_identity_backend_error)?;
        Ok(())
    }

    pub fn unread_output_count(connection: &mut SqliteConnection) -> Result<usize> {
        let count: i64 = agent_run_unread_output::table
            .filter(agent_run_unread_output::state.eq(OUTPUT_UNREAD))
            .count()
            .get_result(connection)
            .map_err(run_backend_error)?;
        usize::try_from(count).map_err(|_| persistence())
    }

    pub fn has_unread_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<bool> {
        let found: Option<String> = agent_run_unread_output::table
            .find(run_id.to_hex())
            .filter(agent_run_unread_output::state.eq(OUTPUT_UNREAD))
            .select(agent_run_unread_output::run_id)
            .first(connection)
            .optional()
            .map_err(run_backend_error)?;
        Ok(found.is_some())
    }

    fn reserved_output_count(connection: &mut SqliteConnection) -> Result<usize> {
        let count: i64 = agent_run_unread_output::table
            .count()
            .get_result(connection)
            .map_err(run_backend_error)?;
        usize::try_from(count).map_err(|_| persistence())
    }

    fn insert_pending_output(connection: &mut SqliteConnection, run_id: AgentRunId) -> Result<()> {
        diesel::insert_into(agent_run_unread_output::table)
            .values((
                agent_run_unread_output::run_id.eq(run_id.to_hex()),
                agent_run_unread_output::state.eq(OUTPUT_PENDING),
            ))
            .execute(connection)
            .map_err(run_backend_error)?;
        Ok(())
    }

    pub fn reserve_pending_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        capacity: usize,
    ) -> Result<()> {
        write_transaction(connection, OUTPUT_RESERVE_OPERATION, AGENT_RUNS_TABLE, |connection| {
            if agent_run_unread_output::table
                .find(run_id.to_hex())
                .select(agent_run_unread_output::run_id)
                .first::<String>(connection)
                .optional()
                .map_err(run_backend_error)?
                .is_some()
            {
                return Err(run_error(AgentRunError::OutputUnread { run_id: run_id.to_hex() }));
            }
            if Self::reserved_output_count(connection)? >= capacity {
                return Err(run_error(AgentRunError::OutputRetentionCapacity));
            }
            Self::insert_pending_output(connection, run_id)
        })
    }

    pub fn release_pending_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<()> {
        diesel::delete(
            agent_run_unread_output::table
                .find(run_id.to_hex())
                .filter(agent_run_unread_output::state.eq(OUTPUT_PENDING)),
        )
        .execute(connection)
        .map_err(run_backend_error)?;
        Ok(())
    }

    pub fn promote_pending_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<()> {
        diesel::update(
            agent_run_unread_output::table
                .find(run_id.to_hex())
                .filter(agent_run_unread_output::state.eq(OUTPUT_PENDING)),
        )
        .set(agent_run_unread_output::state.eq(OUTPUT_UNREAD))
        .execute(connection)
        .map_err(run_backend_error)?;
        Ok(())
    }

    pub fn consume_unread_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<()> {
        let changed = diesel::delete(
            agent_run_unread_output::table
                .find(run_id.to_hex())
                .filter(agent_run_unread_output::state.eq(OUTPUT_UNREAD)),
        )
        .execute(connection)
        .map_err(run_backend_error)?;
        if changed != 1 {
            return Err(persistence());
        }
        Ok(())
    }

    pub fn terminal_output_reservations(
        connection: &mut SqliteConnection,
    ) -> Result<Vec<AgentRunId>> {
        let terminal = encoded_terminal_states()?;
        let run_ids: Vec<String> = agent_run_unread_output::table
            .filter(
                agent_run_unread_output::run_id.eq_any(
                    agent_runs::table
                        .filter(agent_runs::state.eq_any(terminal))
                        .select(agent_runs::run_id),
                ),
            )
            .select(agent_run_unread_output::run_id)
            .order(agent_run_unread_output::run_id.asc())
            .load(connection)
            .map_err(run_backend_error)?;
        run_ids
            .into_iter()
            .map(|run_id| AgentRunId::try_from(run_id).map_err(|_| persistence()))
            .collect()
    }

    pub fn release_terminal_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
    ) -> Result<()> {
        write_transaction(connection, OUTPUT_RELEASE_OPERATION, AGENT_RUNS_TABLE, |connection| {
            let state: String = agent_runs::table
                .find(run_id.to_hex())
                .select(agent_runs::state)
                .first(connection)
                .map_err(run_backend_error)?;
            if !encoded_terminal_states()?.contains(&state) {
                return Err(invalid_request());
            }
            diesel::delete(agent_run_unread_output::table.find(run_id.to_hex()))
                .execute(connection)
                .map_err(run_backend_error)?;
            Ok(())
        })
    }

    pub fn insert(connection: &mut SqliteConnection, record: &AgentRunRecord) -> Result<()> {
        let row = DbAgentRun::from_record(record)?;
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
        let admission = NewAgentRunStep::from_step(&AgentRunStep {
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
        })?;
        write_transaction(connection, INSERT_OPERATION, AGENT_RUNS_TABLE, |connection| {
            diesel::insert_into(agent_runs::table)
                .values(&row)
                .execute(connection)
                .map_err(run_backend_error)?;
            diesel::insert_into(agent_run_steps::table)
                .values(admission)
                .execute(connection)
                .map_err(run_backend_error)?;
            Ok(())
        })
    }

    pub fn get(connection: &mut SqliteConnection, run_id: AgentRunId) -> Result<AgentRunRecord> {
        let row: Option<DbAgentRun> = agent_runs::table
            .find(run_id.to_hex())
            .first(connection)
            .optional()
            .map_err(run_backend_error)?;
        row.ok_or_else(|| run_error(AgentRunError::NotFound { run_id: run_id.to_hex() }))?
            .into_record()
    }

    pub fn transition(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
    ) -> Result<AgentRun> {
        Self::transition_with_output_capacity(
            connection,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                capacity: None,
                retain_unread: false,
                requeue_output: false,
                admission_capacity: None,
            },
        )
    }

    pub(crate) fn transition_in_transaction(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
    ) -> Result<AgentRun> {
        Self::transition_uncommitted(
            connection,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                capacity: None,
                retain_unread: false,
                requeue_output: false,
                admission_capacity: None,
            },
        )
    }

    pub fn transition_admitting(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
        capacity: usize,
        output_capacity: usize,
    ) -> Result<AgentRun> {
        Self::transition_with_output_capacity(
            connection,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                capacity: Some(output_capacity),
                retain_unread: false,
                requeue_output: false,
                admission_capacity: Some(capacity),
            },
        )
    }

    pub fn transition_requeueing_output(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
        retain_unread: bool,
    ) -> Result<AgentRun> {
        Self::transition_with_output_capacity(
            connection,
            run_id,
            revision,
            next,
            step,
            TransitionOutputPolicy {
                capacity: None,
                retain_unread,
                requeue_output: true,
                admission_capacity: None,
            },
        )
    }

    fn transition_with_output_capacity(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
        output: TransitionOutputPolicy,
    ) -> Result<AgentRun> {
        write_transaction(connection, TRANSITION_OPERATION, AGENT_RUNS_TABLE, |connection| {
            Self::transition_uncommitted(connection, run_id, revision, next, step, output)
        })
    }

    fn transition_uncommitted(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
        output: TransitionOutputPolicy,
    ) -> Result<AgentRun> {
        let TransitionOutputPolicy { capacity, retain_unread, requeue_output, admission_capacity } =
            output;
        let row = DbAgentRun::from_record(next)?;
        if next.run.run_id != run_id
            || step.run_id != run_id
            || step.event_sequence != NO_EVENT_SEQUENCE
        {
            return Err(invalid_request());
        }
        {
            let current = Self::get(connection, run_id)?;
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
                || next.run.required_isolation == IsolationClass::MicroVm
                    && matches!(
                        next.run.actual_isolation,
                        Some(IsolationClass::DirectProcess | IsolationClass::OsSandbox)
                    )
                || step.finished_at_ms.is_some_and(|finished| finished < step.started_at_ms)
                || (current.run.worktree_id.is_none() && next.run.worktree_id.is_some())
                    && (!matches!(
                        current.run.state,
                        RunState::Preparing | RunState::RecoveryBlocked
                    ) || next.run.state != RunState::Preparing
                        || step.kind != RunStepKind::WorktreeCreate)
                || matches!(
                    current.run.state,
                    RunState::Completed | RunState::Failed | RunState::Cancelled
                ) && (current.run.state != next.run.state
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
            if let Some(admission_limit) = admission_capacity {
                if current.run.state != RunState::Queued
                    || next.run.state != RunState::Preparing
                    || step.kind != RunStepKind::Admission
                    || next.owner_instance_id.is_none()
                {
                    return Err(invalid_request());
                }
                let occupied = OCCUPIED_STATES
                    .into_iter()
                    .map(|state| encode(&state))
                    .collect::<Result<Vec<_>>>()?;
                let stopped_microvm = encode(&MicroVmState::Stopped)?;
                let recovery_blocked = encode(&RunState::RecoveryBlocked)?;
                let microvm = encode(&IsolationClass::MicroVm)?;
                let active: i64 = agent_runs::table
                    .filter(
                        agent_runs::state.eq_any(&occupied).or(agent_runs::state
                            .eq(&recovery_blocked)
                            .and(
                                agent_runs::required_isolation.ne(&microvm).or(agent_runs::run_id
                                    .eq_any(
                                        microvm_sessions::table
                                            .filter(microvm_sessions::state.ne(&stopped_microvm))
                                            .select(microvm_sessions::run_id),
                                    )),
                            )),
                    )
                    .filter(agent_runs::owner_instance_id.is_not_null())
                    .count()
                    .get_result(connection)
                    .map_err(run_backend_error)?;
                let mut repository_occupants = agent_runs::table
                    .filter(
                        agent_runs::state.eq_any(&occupied).or(agent_runs::state
                            .eq(&recovery_blocked)
                            .and(
                                agent_runs::required_isolation.ne(&microvm).or(agent_runs::run_id
                                    .eq_any(
                                        microvm_sessions::table
                                            .filter(microvm_sessions::state.ne(&stopped_microvm))
                                            .select(microvm_sessions::run_id),
                                    )),
                            )),
                    )
                    .filter(agent_runs::owner_instance_id.is_not_null())
                    .filter(agent_runs::repository_id.eq(&next.run.repository_id))
                    .into_boxed();
                if next.run.kind == RunKind::Author
                    && next.run.required_isolation == IsolationClass::MicroVm
                {
                    repository_occupants = repository_occupants.filter(
                        agent_runs::kind
                            .ne(encode(&RunKind::Author)?)
                            .or(agent_runs::required_isolation
                                .ne(encode(&IsolationClass::MicroVm)?))
                            .or(agent_runs::state
                                .ne(encode(&RunState::Preparing)?)
                                .and(agent_runs::state.ne(encode(&RunState::Running)?))),
                    );
                }
                let repository_conflicts: i64 = repository_occupants
                    .count()
                    .get_result(connection)
                    .map_err(run_backend_error)?;
                if active >= i64::try_from(admission_limit).map_err(|_| invalid_request())?
                    || repository_conflicts > 0
                {
                    return Err(run_error(AgentRunError::Capacity));
                }
                let output_capacity = capacity.ok_or_else(invalid_request)?;
                let existing = agent_run_unread_output::table
                    .find(run_id.to_hex())
                    .select(agent_run_unread_output::state)
                    .first::<String>(connection)
                    .optional()
                    .map_err(run_backend_error)?;
                match existing.as_deref() {
                    Some(OUTPUT_PENDING) => {}
                    Some(_) => {
                        return Err(run_error(AgentRunError::OutputUnread {
                            run_id: run_id.to_hex(),
                        }));
                    }
                    None => {
                        if Self::reserved_output_count(connection)? >= output_capacity {
                            return Err(run_error(AgentRunError::OutputRetentionCapacity));
                        }
                        Self::insert_pending_output(connection, run_id)?;
                    }
                }
            }
            if current.run.state == RunState::Running
                && matches!(next.run.state, RunState::Queued | RunState::WaitingForAccount)
            {
                diesel::delete(agent_run_unread_output::table.find(run_id.to_hex()))
                    .execute(connection)
                    .map_err(run_backend_error)?;
            }
            if requeue_output {
                if !matches!(current.run.state, RunState::Paused | RunState::Idle)
                    || next.run.state != RunState::Queued
                    || step.kind != RunStepKind::Reconcile
                {
                    return Err(invalid_request());
                }
                let existing = agent_run_unread_output::table
                    .find(run_id.to_hex())
                    .select(agent_run_unread_output::state)
                    .first::<String>(connection)
                    .optional()
                    .map_err(run_backend_error)?;
                match existing.as_deref() {
                    Some(OUTPUT_UNREAD) if retain_unread && current.run.state == RunState::Idle => {
                        diesel::delete(agent_run_unread_output::table.find(run_id.to_hex()))
                            .execute(connection)
                            .map_err(run_backend_error)?;
                    }
                    Some(_) => {
                        return Err(run_error(AgentRunError::OutputUnread {
                            run_id: run_id.to_hex(),
                        }));
                    }
                    None => {}
                }
            }
            let last: Option<i64> = agent_run_steps::table
                .filter(agent_run_steps::run_id.eq(run_id.to_hex()))
                .select(max(agent_run_steps::sequence))
                .first(connection)
                .map_err(run_backend_error)?;
            let last = last.ok_or_else(persistence)?;
            let sequence = positive_u64(last)?.checked_add(1).ok_or_else(persistence)?;
            if step.sequence != sequence {
                return Err(run_error(AgentRunError::StepConflict { run_id: run_id.to_hex() }));
            }
            let changed = diesel::update(
                agent_runs::table
                    .filter(agent_runs::run_id.eq(run_id.to_hex()))
                    .filter(agent_runs::revision.eq(positive_i64(revision)?))
                    .filter(agent_runs::state.eq(encode(&current.run.state)?)),
            )
            .set(&row)
            .execute(connection)
            .map_err(run_backend_error)?;
            if changed != 1 {
                return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
            }
            diesel::insert_into(agent_run_steps::table)
                .values(NewAgentRunStep::from_step(step)?)
                .execute(connection)
                .map_err(|error| {
                    let unique = matches!(
                        &error,
                        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _)
                    );
                    let mapped = run_backend_error(error);
                    match &mapped {
                        Error::StoreBusy { .. } => mapped,
                        _ if unique => {
                            run_error(AgentRunError::StepConflict { run_id: run_id.to_hex() })
                        }
                        _ => mapped,
                    }
                })?;
            if next.run.state == RunState::Running {
                Self::promote_pending_output(connection, run_id)?;
            } else if matches!(next.run.state, RunState::Failed | RunState::Cancelled) {
                Self::release_pending_output(connection, run_id)?;
            }
            Ok(next.run.clone())
        }
    }

    pub fn list(
        connection: &mut SqliteConnection,
        repository_id: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        validate_repository_id(repository_id)?;
        let query_limit = page_limit(limit)?;
        let cursor = parse_cursor(cursor)?;
        let mut query =
            agent_runs::table.filter(agent_runs::repository_id.eq(repository_id)).into_boxed();
        if let Some((timestamp, run_id)) = cursor {
            query =
                query.filter(agent_runs::created_at_ms.lt(timestamp).or(
                    agent_runs::created_at_ms.eq(timestamp).and(agent_runs::run_id.lt(run_id)),
                ));
        }
        let rows: Vec<DbAgentRun> = query
            .order((agent_runs::created_at_ms.desc(), agent_runs::run_id.desc()))
            .limit(query_limit)
            .load(connection)
            .map_err(run_backend_error)?;
        page(rows, limit)
    }

    pub fn list_reconcile(
        connection: &mut SqliteConnection,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<AgentRunRecordPage> {
        let query_limit = page_limit(limit)?;
        let cursor = parse_cursor(cursor)?;
        let mut query = agent_runs::table
            .filter(agent_runs::state.ne(encode(&RunState::Completed)?))
            .filter(agent_runs::state.ne(encode(&RunState::Failed)?))
            .filter(agent_runs::state.ne(encode(&RunState::Cancelled)?))
            .into_boxed();
        if let Some((timestamp, run_id)) = cursor {
            query =
                query.filter(agent_runs::created_at_ms.lt(timestamp).or(
                    agent_runs::created_at_ms.eq(timestamp).and(agent_runs::run_id.lt(run_id)),
                ));
        }
        let rows: Vec<DbAgentRun> = query
            .order((agent_runs::created_at_ms.desc(), agent_runs::run_id.desc()))
            .limit(query_limit)
            .load(connection)
            .map_err(|error| map_backend_error(RECONCILE_OPERATION, AGENT_RUNS_TABLE, error))?;
        page_records(rows, limit)
    }

    pub fn list_queued_in_admission_order(
        connection: &mut SqliteConnection,
    ) -> Result<Vec<AgentRunRecord>> {
        let rows: Vec<DbAgentRun> = agent_runs::table
            .inner_join(agent_run_steps::table)
            .filter(agent_runs::state.eq(encode(&RunState::Queued)?))
            .filter(agent_runs::kind.ne(encode(&RunKind::UserLayerBuild)?))
            .filter(agent_run_steps::run_state.eq(encode(&RunState::Queued)?))
            .filter(agent_run_steps::attempt.eq(agent_runs::attempt))
            .group_by(agent_runs::run_id)
            .order(min(agent_run_steps::event_sequence).asc())
            .select(agent_runs::all_columns)
            .load(connection)
            .map_err(|error| map_backend_error(RECONCILE_OPERATION, AGENT_RUNS_TABLE, error))?;
        rows.into_iter().map(DbAgentRun::into_record).collect()
    }

    pub fn steps_since(
        connection: &mut SqliteConnection,
        run_id: AgentRunId,
        after_sequence: Option<u64>,
        limit: u32,
    ) -> Result<Vec<AgentRunStep>> {
        Self::get(connection, run_id)?;
        let query_limit = page_limit(limit)? - i64::from(PAGE_PROBE);
        let mut query =
            agent_run_steps::table.filter(agent_run_steps::run_id.eq(run_id.to_hex())).into_boxed();
        if let Some(after) = after_sequence {
            query = query.filter(agent_run_steps::sequence.gt(positive_i64(after)?));
        }
        let rows: Vec<DbAgentRunStep> = query
            .order(agent_run_steps::sequence.asc())
            .limit(query_limit)
            .load(connection)
            .map_err(run_backend_error)?;
        rows.into_iter().map(DbAgentRunStep::into_step).collect()
    }

    pub fn events_since(
        connection: &mut SqliteConnection,
        repository_id: &str,
        sequence: u64,
        limit: u32,
    ) -> Result<Vec<AgentRunEvent>> {
        validate_repository_id(repository_id)?;
        let query_limit = page_limit(limit)? - i64::from(PAGE_PROBE);
        let rows: Vec<(String, String, i64, i64, Option<String>)> = agent_run_steps::table
            .inner_join(agent_runs::table)
            .filter(agent_runs::repository_id.eq(repository_id))
            .filter(agent_run_steps::event_sequence.gt(positive_i64(sequence)?))
            .select((
                agent_run_steps::run_id,
                agent_run_steps::run_state,
                agent_run_steps::revision,
                agent_run_steps::event_sequence,
                agent_run_steps::failure_code,
            ))
            .order(agent_run_steps::event_sequence.asc())
            .limit(query_limit)
            .load(connection)
            .map_err(run_backend_error)?;
        rows.into_iter()
            .map(|(run_id, state, revision, sequence, failure)| {
                Ok(AgentRunEvent {
                    run_id: AgentRunId::try_from(run_id).map_err(|_| persistence())?,
                    state: decode(state)?,
                    revision: positive_u64(revision)?,
                    sequence: positive_u64(sequence)?,
                    failure: decode_optional_failure(failure)?,
                })
            })
            .collect()
    }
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

impl SqlStore {
    pub async fn list_terminal_direct_process_identities(
        &self,
        after: Option<AgentRunId>,
        limit: u32,
    ) -> Result<Vec<(AgentRunId, RunAttempt, u64)>> {
        self.read(move |connection| {
            AgentRunRepository::list_terminal_direct_process_identities(connection, after, limit)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn record_agent_run_process_identity(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
        identity_json: String,
    ) -> Result<()> {
        self.write(
            payload_bytes_of(&(&attempt, &fence, &identity_json, &run_id))?,
            move |connection| {
                AgentRunRepository::record_process_identity(
                    connection,
                    run_id,
                    attempt,
                    fence,
                    &identity_json,
                )
            },
        )
        .await
        .map_err(typed_store_error)
    }

    pub async fn record_agent_run_process_exit(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&attempt, &fence, &run_id))?, move |connection| {
            AgentRunRepository::record_process_exit(connection, run_id, attempt, fence)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn get_agent_run_process_identity(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<Option<AgentRunProcessIdentity>> {
        self.read(move |connection| {
            AgentRunRepository::get_process_identity(connection, run_id, attempt, fence)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn clear_agent_run_process_identity(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: u64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&attempt, &fence, &run_id))?, move |connection| {
            AgentRunRepository::clear_process_identity(connection, run_id, attempt, fence)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn pending_agent_run_inbox_wake(
        &self,
        run_id: AgentRunId,
        revision: u64,
    ) -> Result<Option<String>> {
        let revision = positive_i64(revision)?;
        let run_id = run_id.to_hex();
        self.write(payload_bytes_of(&(&revision, &run_id))?, move |connection| {
            bus_deliveries::table
                .inner_join(
                    bus_principals::table.on(bus_principals::id.eq(bus_deliveries::recipient_id)),
                )
                .inner_join(
                    agent_runs::table.on(bus_principals::run_id.eq(agent_runs::run_id.nullable())),
                )
                .left_join(
                    agent_run_inbox_wakes::table.on(agent_run_inbox_wakes::run_id
                        .eq(&run_id)
                        .and(agent_run_inbox_wakes::delivery_id.eq(bus_deliveries::id))),
                )
                .filter(bus_principals::run_id.eq(&run_id))
                .filter(bus_principals::retired_at_ms.is_null())
                .filter(
                    bus_principals::kind
                        .eq(AGENT_RUN_PRINCIPAL)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_PRINCIPAL)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                )
                .filter(bus_deliveries::state.eq(PENDING_BUS_DELIVERY))
                .filter(
                    agent_run_inbox_wakes::delivery_id
                        .is_null()
                        .or(agent_run_inbox_wakes::wake_revision.eq(revision)),
                )
                .order(bus_deliveries::message_seq.desc())
                .select(bus_deliveries::id)
                .first::<String>(connection)
                .optional()
                .map_err(run_backend_error)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn record_agent_run_inbox_wake(
        &self,
        run_id: AgentRunId,
        delivery_id: String,
        revision: u64,
    ) -> Result<()> {
        let revision = positive_i64(revision)?;
        self.write(payload_bytes_of(&(&delivery_id, &revision, &run_id))?, move |connection| {
            diesel::insert_into(agent_run_inbox_wakes::table)
                .values((
                    agent_run_inbox_wakes::run_id.eq(run_id.to_hex()),
                    agent_run_inbox_wakes::delivery_id.eq(delivery_id),
                    agent_run_inbox_wakes::wake_revision.eq(revision),
                ))
                .on_conflict((agent_run_inbox_wakes::run_id, agent_run_inbox_wakes::delivery_id))
                .do_update()
                .set(agent_run_inbox_wakes::wake_revision.eq(revision))
                .execute(connection)
                .map(|_| ())
                .map_err(run_backend_error)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn agent_run_has_active_inbox_wake(&self, run_id: AgentRunId) -> Result<bool> {
        self.read(move |connection| {
            let run_id = run_id.to_hex();
            let idle_revision: Option<i64> = agent_run_steps::table
                .filter(agent_run_steps::run_id.eq(&run_id))
                .filter(agent_run_steps::run_state.eq(IDLE_RUN_STATE))
                .select(max(agent_run_steps::revision))
                .first(connection)
                .map_err(run_backend_error)?;
            let Some(idle_revision) = idle_revision else { return Ok(false) };
            let resumed_revision =
                idle_revision.checked_add(NEXT_INBOX_REVISION).ok_or_else(persistence)?;
            diesel::select(diesel::dsl::exists(
                agent_run_steps::table
                    .filter(agent_run_steps::run_id.eq(run_id))
                    .filter(agent_run_steps::revision.eq(resumed_revision))
                    .filter(agent_run_steps::run_state.eq(QUEUED_RUN_STATE)),
            ))
            .get_result(connection)
            .map_err(run_backend_error)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn unread_agent_run_output_count(&self) -> Result<usize> {
        self.read(AgentRunRepository::unread_output_count).await.map_err(typed_store_error)
    }

    pub async fn agent_run_has_unread_output(&self, run_id: AgentRunId) -> Result<bool> {
        self.read(move |connection| AgentRunRepository::has_unread_output(connection, run_id))
            .await
            .map_err(typed_store_error)
    }

    pub async fn reserve_agent_run_pending_output(
        &self,
        run_id: AgentRunId,
        capacity: usize,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&capacity, &run_id))?, move |connection| {
            AgentRunRepository::reserve_pending_output(connection, run_id, capacity)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn release_agent_run_pending_output(&self, run_id: AgentRunId) -> Result<()> {
        self.write(payload_bytes_of(&run_id)?, move |connection| {
            AgentRunRepository::release_pending_output(connection, run_id)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn terminal_agent_run_output_reservations(&self) -> Result<Vec<AgentRunId>> {
        self.write(payload_bytes_of(&())?, AgentRunRepository::terminal_output_reservations)
            .await
            .map_err(typed_store_error)
    }

    pub async fn release_terminal_agent_run_output(&self, run_id: AgentRunId) -> Result<()> {
        self.write(payload_bytes_of(&run_id)?, move |connection| {
            AgentRunRepository::release_terminal_output(connection, run_id)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn consume_agent_run_unread_output(&self, run_id: AgentRunId) -> Result<()> {
        self.write(payload_bytes_of(&run_id)?, move |connection| {
            AgentRunRepository::consume_unread_output(connection, run_id)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn insert_agent_run(&self, record: AgentRunRecord) -> Result<()> {
        self.write(payload_bytes_of(&record)?, move |connection| {
            AgentRunRepository::insert(connection, &record)
        })
        .await
        .map_err(typed_store_error)
    }

    fn sync_bus_session(&self, current: &AgentRunRecord, next: &AgentRunRecord) -> Result<()> {
        sync_session_principal(
            self.durable(),
            &next.run.run_id.to_hex(),
            current.resume_session_id.as_ref().map(CliSessionId::as_str),
            next.resume_session_id.as_ref().map(CliSessionId::as_str),
            matches!(next.run.state, RunState::Completed | RunState::Failed | RunState::Cancelled),
            next.run.updated_at_ms,
        )
    }

    pub async fn get_agent_run(&self, run_id: AgentRunId) -> Result<AgentRunRecord> {
        self.read(move |connection| AgentRunRepository::get(connection, run_id))
            .await
            .map_err(typed_store_error)
    }

    pub async fn transition_agent_run(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
    ) -> Result<AgentRun> {
        let (run, retired, current, next) = self
            .write(payload_bytes_of(&(&next, &revision, &run_id, &step))?, move |connection| {
                let current = AgentRunRepository::get(connection, run_id)?;
                let retired = retires_bus_recipients(&current, &next);
                let run =
                    AgentRunRepository::transition(connection, run_id, revision, &next, &step)?;
                Ok((run, retired, current, next))
            })
            .await
            .map_err(typed_store_error)?;
        self.sync_bus_session(&current, &next)?;
        if retired {
            self.notify_bus_receipt_changes()?;
        }
        Ok(run)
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
        let (run, current, next) = self
            .write(
                payload_bytes_of(&(&capacity, &next, &output_capacity, &revision, &run_id, &step))?,
                move |connection| {
                    let current = AgentRunRepository::get(connection, run_id)?;
                    let run = AgentRunRepository::transition_admitting(
                        connection,
                        run_id,
                        revision,
                        &next,
                        &step,
                        capacity,
                        output_capacity,
                    )?;
                    Ok((run, current, next))
                },
            )
            .await
            .map_err(typed_store_error)?;
        self.sync_bus_session(&current, &next)?;
        Ok(run)
    }

    pub async fn transition_agent_run_requeueing_output(
        &self,
        run_id: AgentRunId,
        revision: u64,
        next: AgentRunRecord,
        step: AgentRunStep,
        retain_unread: bool,
    ) -> Result<AgentRun> {
        let (run, retired, current, next) = self
            .write(
                payload_bytes_of(&(&next, &retain_unread, &revision, &run_id, &step))?,
                move |connection| {
                    let current = AgentRunRepository::get(connection, run_id)?;
                    let retired = retires_bus_recipients(&current, &next);
                    let run = AgentRunRepository::transition_requeueing_output(
                        connection,
                        run_id,
                        revision,
                        &next,
                        &step,
                        retain_unread,
                    )?;
                    Ok((run, retired, current, next))
                },
            )
            .await
            .map_err(typed_store_error)?;
        self.sync_bus_session(&current, &next)?;
        if retired {
            self.notify_bus_receipt_changes()?;
        }
        Ok(run)
    }

    pub async fn list_agent_runs(
        &self,
        repository_id: String,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        self.read(move |connection| {
            AgentRunRepository::list(connection, &repository_id, cursor.as_deref(), limit)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn list_agent_runs_for_reconcile(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunRecordPage> {
        self.read(move |connection| {
            AgentRunRepository::list_reconcile(connection, cursor.as_deref(), limit)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn list_queued_agent_runs_in_admission_order(&self) -> Result<Vec<AgentRunRecord>> {
        self.read(AgentRunRepository::list_queued_in_admission_order)
            .await
            .map_err(typed_store_error)
    }

    pub async fn list_agent_run_steps(
        &self,
        run_id: AgentRunId,
        after_sequence: u64,
        limit: u32,
    ) -> Result<Vec<AgentRunStep>> {
        self.read(move |connection| {
            AgentRunRepository::steps_since(connection, run_id, Some(after_sequence), limit)
        })
        .await
        .map_err(typed_store_error)
    }

    pub async fn agent_run_events_since(
        &self,
        repository_id: String,
        sequence: u64,
        limit: u32,
    ) -> Result<Vec<AgentRunEvent>> {
        self.read(move |connection| {
            AgentRunRepository::events_since(connection, &repository_id, sequence, limit)
        })
        .await
        .map_err(typed_store_error)
    }
}
