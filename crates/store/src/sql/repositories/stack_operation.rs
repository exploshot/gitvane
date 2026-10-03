use diesel::prelude::*;
use shared_errors::{Error, Result};

use crate::sql::db_models::{
    DbNewStackOperationRestoreEdge, DbNewStackOperationStep, DbStackEdge, DbStackOperation,
    DbStackOperationRestoreEdge, DbStackOperationStep, operation_state_to_columns,
};
use crate::sql::error::{list_limit_exceeded, map_backend_error};
use crate::sql::limits::{
    LIST_OVERFLOW_PROBE_ROWS, STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
    STACK_OPERATION_FOR_STACK_LIST_LIMIT, STACK_OPERATION_RETENTION_LIMIT,
};
use crate::sql::stack_records::{
    StackEdgeRecord, StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    validate_step_timestamp, validate_steps_from,
};
use crate::sql::tables::{
    STACK_EDGE_TABLE, STACK_OPERATION_RESTORE_EDGE_TABLE, STACK_OPERATION_STEP_TABLE,
    STACK_OPERATION_TABLE,
};
use crate::sql::types::{RecordId, StoredStackOperationStateTag};

const INSERT_OPERATION: &str = "stack_operation_insert";
const FIND_OPERATION: &str = "stack_operation_find";
const LIST_INCOMPLETE_OPERATION: &str = "stack_operation_list_incomplete";
const LIST_RECOVERABLE_OPERATION: &str = "stack_operation_list_recoverable";
const LIST_FOR_STACK_OPERATION: &str = "stack_operation_list_for_stack";
const TRANSITION_OPERATION: &str = "stack_operation_transition_state";
const STEP_STATE_OPERATION: &str = "stack_operation_step_transition_state";
const APPEND_STEPS_OPERATION: &str = "stack_operation_append_steps";
const PRUNE_OPERATION: &str = "stack_operation_prune_retention";
const HAS_INCOMPLETE_OPERATION: &str = "stack_operation_has_incomplete_for_stack";
const IN_FLIGHT_OPERATION: &str = "stack_operation_in_flight_for_stack";
const SNAPSHOT_RESTORE_EDGES_OPERATION: &str = "stack_operation_snapshot_restore_edges";
const LOAD_RESTORE_EDGES_OPERATION: &str = "stack_operation_load_restore_edges";
const OPERATION_NOT_FOUND: &str = "stack operation was not found for the given scope";
const OPERATION_ALREADY_TERMINAL: &str = "stack operation state is already terminal";
const DISALLOWED_TRANSITION: &str = "stack operation transition is not allowed from its state";
const STEP_NOT_FOUND: &str = "stack operation step was not found";
const STEP_COUNT_UNREPRESENTABLE: &str = "stack operation step count is unrepresentable";
const RETENTION_LIMIT_UNREPRESENTABLE: &str = "stack operation retention limit is unrepresentable";
const OFFSET_UNREPRESENTABLE: &str = "stack operation retention offset is unrepresentable";

const INCOMPLETE_STATES: [StoredStackOperationStateTag; 3] = [
    StoredStackOperationStateTag::Planned,
    StoredStackOperationStateTag::Running,
    StoredStackOperationStateTag::Paused,
];

const TERMINAL_STATES: [StoredStackOperationStateTag; 3] = [
    StoredStackOperationStateTag::Completed,
    StoredStackOperationStateTag::Aborted,
    StoredStackOperationStateTag::Failed,
];

// see NGG-374, NGG-392: startup also scans incomplete operations for abort.
const RECOVERABLE_STATES: [StoredStackOperationStateTag; 3] = [
    StoredStackOperationStateTag::Paused,
    StoredStackOperationStateTag::Failed,
    StoredStackOperationStateTag::Aborted,
];

fn is_allowed_transition(
    current: StoredStackOperationStateTag,
    next: StoredStackOperationStateTag,
) -> bool {
    matches!(
        (current, next),
        (StoredStackOperationStateTag::Planned, StoredStackOperationStateTag::Running)
            | (StoredStackOperationStateTag::Planned, StoredStackOperationStateTag::Aborted)
            | (StoredStackOperationStateTag::Running, StoredStackOperationStateTag::Paused)
            | (StoredStackOperationStateTag::Running, StoredStackOperationStateTag::Completed)
            | (StoredStackOperationStateTag::Running, StoredStackOperationStateTag::Aborted)
            | (StoredStackOperationStateTag::Running, StoredStackOperationStateTag::Failed)
            | (StoredStackOperationStateTag::Paused, StoredStackOperationStateTag::Running)
            | (StoredStackOperationStateTag::Paused, StoredStackOperationStateTag::Aborted)
            | (StoredStackOperationStateTag::Paused, StoredStackOperationStateTag::Failed)
            | (StoredStackOperationStateTag::Failed, StoredStackOperationStateTag::Aborted)
            | (StoredStackOperationStateTag::Failed, StoredStackOperationStateTag::Completed)
    )
}

pub(crate) struct StackOperationRepository;

impl StackOperationRepository {
    pub(crate) fn insert(conn: &mut SqliteConnection, record: &StackOperationRecord) -> Result<()> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;
        use crate::sql::schema::stack_operation_step::dsl as step_dsl;

        record.validated()?;
        let new_operation = DbStackOperation::from_record(record)?;
        diesel::insert_into(operation_dsl::stack_operation)
            .values(new_operation)
            .execute(conn)
            .map_err(|error| map_backend_error(INSERT_OPERATION, STACK_OPERATION_TABLE, error))?;

        if record.steps.is_empty() {
            return Ok(());
        }
        let step_rows: Result<Vec<DbNewStackOperationStep>> = record
            .steps
            .iter()
            .map(|step| DbNewStackOperationStep::from_record(&record.id, step))
            .collect();
        diesel::insert_into(step_dsl::stack_operation_step)
            .values(step_rows?)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(INSERT_OPERATION, STACK_OPERATION_STEP_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn find_scoped(
        conn: &mut SqliteConnection,
        id: &RecordId,
        repository_identity: &str,
    ) -> Result<Option<StackOperationRecord>> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        let row: Option<DbStackOperation> = operation_dsl::stack_operation
            .find(id)
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .select(DbStackOperation::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, STACK_OPERATION_TABLE, error))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let steps = Self::steps_for_operation(conn, id)?;
        Ok(Some(row.into_record(steps)?))
    }

    fn steps_for_operation(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
    ) -> Result<Vec<StackOperationStepRecord>> {
        use crate::sql::schema::stack_operation_step::dsl as step_dsl;

        let rows: Vec<DbStackOperationStep> = step_dsl::stack_operation_step
            .filter(step_dsl::operation_id.eq(operation_id))
            .select(DbStackOperationStep::as_select())
            .order(step_dsl::ordinal.asc())
            .load(conn)
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, STACK_OPERATION_STEP_TABLE, error)
            })?;
        rows.into_iter().map(DbStackOperationStep::into_record).collect()
    }

    pub(crate) fn list_incomplete_for_repository(
        conn: &mut SqliteConnection,
        repository_identity: &str,
    ) -> Result<Vec<StackOperationRecord>> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        let rows: Vec<DbStackOperation> = operation_dsl::stack_operation
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .filter(operation_dsl::state.eq_any(INCOMPLETE_STATES))
            .select(DbStackOperation::as_select())
            .order(operation_dsl::created_at.asc())
            .limit(STACK_INCOMPLETE_OPERATION_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| {
                map_backend_error(LIST_INCOMPLETE_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        if rows.len() > STACK_INCOMPLETE_OPERATION_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_INCOMPLETE_OPERATION,
                STACK_OPERATION_TABLE,
                STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
            ));
        }
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let steps = Self::steps_for_operation(conn, &row.id)?;
            records.push(row.into_record(steps)?);
        }
        Ok(records)
    }

    pub(crate) fn list_recoverable_for_repository(
        conn: &mut SqliteConnection,
        repository_identity: &str,
    ) -> Result<Vec<StackOperationRecord>> {
        use crate::sql::schema::stack::dsl as stack_dsl;
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        let rows: Vec<DbStackOperation> = operation_dsl::stack_operation
            .inner_join(
                stack_dsl::stack.on(stack_dsl::id
                    .eq(operation_dsl::stack_id)
                    .and(stack_dsl::repository_identity.eq(operation_dsl::repository_identity))),
            )
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .filter(operation_dsl::state.eq_any(RECOVERABLE_STATES))
            .select(DbStackOperation::as_select())
            .order(operation_dsl::created_at.asc())
            .limit(STACK_INCOMPLETE_OPERATION_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| {
                map_backend_error(LIST_RECOVERABLE_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        if rows.len() > STACK_INCOMPLETE_OPERATION_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(
                LIST_RECOVERABLE_OPERATION,
                STACK_OPERATION_TABLE,
                STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
            ));
        }
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let steps = Self::steps_for_operation(conn, &row.id)?;
            records.push(row.into_record(steps)?);
        }
        Ok(records)
    }

    // see NGG-417: any state, ordered newest-first, so a caller can keep the
    // N most recent restore-eligible operations and prune the rest.
    pub(crate) fn list_ids_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
        repository_identity: &str,
    ) -> Result<Vec<RecordId>> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        let ids: Vec<String> = operation_dsl::stack_operation
            .filter(operation_dsl::stack_id.eq(stack_id))
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .select(operation_dsl::id)
            .order(operation_dsl::updated_at.desc())
            .limit(STACK_OPERATION_FOR_STACK_LIST_LIMIT)
            .load(conn)
            .map_err(|error| {
                map_backend_error(LIST_FOR_STACK_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        ids.into_iter().map(|id| RecordId::parse(&id)).collect()
    }

    pub(crate) fn transition_state(
        conn: &mut SqliteConnection,
        id: &RecordId,
        repository_identity: &str,
        next_state: &StackOperationStateRecord,
        updated_at: i64,
    ) -> Result<StackOperationRecord> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        next_state.validated()?;
        let current: Option<DbStackOperation> = operation_dsl::stack_operation
            .find(id)
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .select(DbStackOperation::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(TRANSITION_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        let Some(current) = current else {
            return Err(Error::Validation { reason: OPERATION_NOT_FOUND.to_string() });
        };
        if current.state.is_terminal()
            && !(current.state == StoredStackOperationStateTag::Failed
                && matches!(
                    next_state.tag(),
                    StoredStackOperationStateTag::Aborted | StoredStackOperationStateTag::Completed
                ))
        {
            return Err(Error::Validation { reason: OPERATION_ALREADY_TERMINAL.to_string() });
        }
        if !is_allowed_transition(current.state, next_state.tag()) {
            return Err(Error::Validation { reason: DISALLOWED_TRANSITION.to_string() });
        }

        let (state, paused_json, failure_detail) = operation_state_to_columns(next_state)?;
        diesel::update(operation_dsl::stack_operation.find(id))
            .set((
                operation_dsl::state.eq(state),
                operation_dsl::paused_json.eq(&paused_json),
                operation_dsl::failure_detail.eq(&failure_detail),
                operation_dsl::updated_at.eq(updated_at),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(TRANSITION_OPERATION, STACK_OPERATION_TABLE, error)
            })?;

        let steps = Self::steps_for_operation(conn, id)?;
        let refreshed: DbStackOperation = operation_dsl::stack_operation
            .find(id)
            .select(DbStackOperation::as_select())
            .first(conn)
            .map_err(|error| {
                map_backend_error(TRANSITION_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        let record = refreshed.into_record(steps)?;
        if TERMINAL_STATES.contains(&next_state.tag()) {
            Self::prune_retention(conn, repository_identity)?;
        }
        Ok(record)
    }

    pub(crate) fn set_step_state(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
        repository_identity: &str,
        ordinal: i32,
        state: crate::sql::types::StoredStackStepState,
        updated_at: i64,
    ) -> Result<()> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;
        use crate::sql::schema::stack_operation_step::dsl as step_dsl;

        let current: Option<DbStackOperation> = operation_dsl::stack_operation
            .find(operation_id)
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .select(DbStackOperation::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(STEP_STATE_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        let Some(current) = current else {
            return Err(Error::Validation { reason: OPERATION_NOT_FOUND.to_string() });
        };
        if current.state.is_terminal()
            && !(current.state == StoredStackOperationStateTag::Failed
                && state == crate::sql::types::StoredStackStepState::RolledBack)
        {
            return Err(Error::Validation { reason: OPERATION_ALREADY_TERMINAL.to_string() });
        }

        let updated = diesel::update(
            step_dsl::stack_operation_step
                .filter(step_dsl::operation_id.eq(operation_id))
                .filter(step_dsl::ordinal.eq(ordinal)),
        )
        .set(step_dsl::state.eq(state))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(STEP_STATE_OPERATION, STACK_OPERATION_STEP_TABLE, error)
        })?;
        if updated == 0 {
            return Err(Error::Validation { reason: STEP_NOT_FOUND.to_string() });
        }

        diesel::update(operation_dsl::stack_operation.find(operation_id))
            .set(operation_dsl::updated_at.eq(updated_at))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(STEP_STATE_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn resolve_uncertain_submission_step(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
        repository_identity: &str,
        ordinal: i32,
        state: crate::sql::types::StoredStackStepState,
        updated_at: i64,
    ) -> Result<StackOperationRecord> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;
        use crate::sql::schema::stack_operation_step::dsl as step_dsl;

        validate_step_timestamp(updated_at)?;
        if !matches!(
            state,
            crate::sql::types::StoredStackStepState::Applied
                | crate::sql::types::StoredStackStepState::NotApplied
                | crate::sql::types::StoredStackStepState::Diverged
                | crate::sql::types::StoredStackStepState::Failed
        ) {
            return Err(Error::Validation { reason: DISALLOWED_TRANSITION.to_string() });
        }
        let current = Self::find_scoped(conn, operation_id, repository_identity)?
            .ok_or_else(|| Error::Validation { reason: OPERATION_NOT_FOUND.to_string() })?;
        if current.kind != crate::sql::types::StoredStackOperationKind::Submit
            || current.state.tag() != StoredStackOperationStateTag::Failed
        {
            return Err(Error::Validation { reason: OPERATION_ALREADY_TERMINAL.to_string() });
        }
        let step = current
            .steps
            .iter()
            .find(|step| step.ordinal == ordinal)
            .ok_or_else(|| Error::Validation { reason: STEP_NOT_FOUND.to_string() })?;
        if !matches!(
            &step.action,
            crate::sql::stack_records::StoredStackStepAction::LeasePush { .. }
                | crate::sql::stack_records::StoredStackStepAction::CreateChangeRequest { .. }
                | crate::sql::stack_records::StoredStackStepAction::SubmissionRetargetBase { .. }
        ) || state == crate::sql::types::StoredStackStepState::Failed
            && !matches!(
                &step.action,
                crate::sql::stack_records::StoredStackStepAction::SubmissionRetargetBase { .. }
            )
        {
            return Err(Error::Validation { reason: DISALLOWED_TRANSITION.to_string() });
        }
        if step.state == state {
            return Ok(current);
        }
        if step.state != crate::sql::types::StoredStackStepState::Uncertain {
            return Err(Error::Validation { reason: DISALLOWED_TRANSITION.to_string() });
        }
        let changed = diesel::update(
            step_dsl::stack_operation_step
                .filter(step_dsl::operation_id.eq(operation_id))
                .filter(step_dsl::ordinal.eq(ordinal))
                .filter(step_dsl::state.eq(crate::sql::types::StoredStackStepState::Uncertain)),
        )
        .set(step_dsl::state.eq(state))
        .execute(conn)
        .map_err(|error| {
            map_backend_error(STEP_STATE_OPERATION, STACK_OPERATION_STEP_TABLE, error)
        })?;
        if changed != 1 {
            return Err(Error::Validation { reason: DISALLOWED_TRANSITION.to_string() });
        }
        diesel::update(operation_dsl::stack_operation.find(operation_id))
            .set((
                operation_dsl::updated_at.eq(updated_at),
                operation_dsl::failure_detail.eq(format!(
                    "{}{}",
                    crate::sql::stack_operation::STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX,
                    state.as_str()
                )),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(STEP_STATE_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        Self::find_scoped(conn, operation_id, repository_identity)?
            .ok_or_else(|| Error::Validation { reason: OPERATION_NOT_FOUND.to_string() })
    }

    pub(crate) fn append_steps(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
        repository_identity: &str,
        steps: &[StackOperationStepRecord],
        updated_at: i64,
    ) -> Result<()> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;
        use crate::sql::schema::stack_operation_step::dsl as step_dsl;

        validate_step_timestamp(updated_at)?;
        let current: Option<DbStackOperation> = operation_dsl::stack_operation
            .find(operation_id)
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .select(DbStackOperation::as_select())
            .first(conn)
            .optional()
            .map_err(|error| {
                map_backend_error(APPEND_STEPS_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        let Some(current) = current else {
            return Err(Error::Validation { reason: OPERATION_NOT_FOUND.to_string() });
        };
        if current.state.is_terminal() {
            return Err(Error::Validation { reason: OPERATION_ALREADY_TERMINAL.to_string() });
        }

        let existing: i64 = step_dsl::stack_operation_step
            .filter(step_dsl::operation_id.eq(operation_id))
            .count()
            .get_result(conn)
            .map_err(|error| {
                map_backend_error(APPEND_STEPS_OPERATION, STACK_OPERATION_STEP_TABLE, error)
            })?;
        let existing = usize::try_from(existing)
            .map_err(|_| Error::Validation { reason: STEP_COUNT_UNREPRESENTABLE.to_string() })?;
        validate_steps_from(current.kind, existing, steps)?;
        if steps.is_empty() {
            return Ok(());
        }

        let step_rows = steps
            .iter()
            .map(|step| DbNewStackOperationStep::from_record(operation_id, step))
            .collect::<Result<Vec<DbNewStackOperationStep>>>()?;
        diesel::insert_into(step_dsl::stack_operation_step)
            .values(step_rows)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(APPEND_STEPS_OPERATION, STACK_OPERATION_STEP_TABLE, error)
            })?;
        diesel::update(operation_dsl::stack_operation.find(operation_id))
            .set(operation_dsl::updated_at.eq(updated_at))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(APPEND_STEPS_OPERATION, STACK_OPERATION_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn prune_retention(
        conn: &mut SqliteConnection,
        repository_identity: &str,
    ) -> Result<usize> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        let retention_limit =
            usize::try_from(STACK_OPERATION_RETENTION_LIMIT).map_err(|error| {
                Error::Validation { reason: format!("{RETENTION_LIMIT_UNREPRESENTABLE}: {error}") }
            })?;
        let offset = i64::try_from(retention_limit).map_err(|error| Error::Validation {
            reason: format!("{OFFSET_UNREPRESENTABLE}: {error}"),
        })?;
        let stale: Vec<RecordId> = operation_dsl::stack_operation
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .filter(operation_dsl::state.eq_any(TERMINAL_STATES))
            .order(operation_dsl::updated_at.desc())
            .select(operation_dsl::id)
            .offset(offset)
            .load(conn)
            .map_err(|error| map_backend_error(PRUNE_OPERATION, STACK_OPERATION_TABLE, error))?;
        if stale.is_empty() {
            return Ok(0);
        }
        let deleted =
            diesel::delete(operation_dsl::stack_operation.filter(operation_dsl::id.eq_any(stale)))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(PRUNE_OPERATION, STACK_OPERATION_TABLE, error)
                })?;
        Ok(deleted)
    }

    pub(crate) fn in_flight_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
        repository_identity: &str,
    ) -> Result<Option<String>> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        operation_dsl::stack_operation
            .filter(operation_dsl::stack_id.eq(stack_id))
            .filter(operation_dsl::repository_identity.eq(repository_identity))
            .filter(operation_dsl::state.eq_any(INCOMPLETE_STATES))
            .select(operation_dsl::id)
            .order(operation_dsl::created_at.desc())
            .first::<String>(conn)
            .optional()
            .map_err(|error| map_backend_error(IN_FLIGHT_OPERATION, STACK_OPERATION_TABLE, error))
    }

    pub(crate) fn has_incomplete_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
        repository_identity: &str,
    ) -> Result<bool> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;

        diesel::select(diesel::dsl::exists(
            operation_dsl::stack_operation
                .filter(operation_dsl::stack_id.eq(stack_id))
                .filter(operation_dsl::repository_identity.eq(repository_identity))
                .filter(operation_dsl::state.eq_any(INCOMPLETE_STATES)),
        ))
        .get_result(conn)
        .map_err(|error| map_backend_error(HAS_INCOMPLETE_OPERATION, STACK_OPERATION_TABLE, error))
    }

    pub(crate) fn snapshot_restore_edges(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
        stack_id: &str,
    ) -> Result<()> {
        use crate::sql::schema::stack_edge::dsl as edge_dsl;
        use crate::sql::schema::stack_operation_restore_edge::dsl as restore_dsl;

        let edges: Vec<DbStackEdge> = edge_dsl::stack_edge
            .filter(edge_dsl::stack_id.eq(stack_id))
            .select(DbStackEdge::as_select())
            .load(conn)
            .map_err(|error| {
                map_backend_error(SNAPSHOT_RESTORE_EDGES_OPERATION, STACK_EDGE_TABLE, error)
            })?;
        if edges.is_empty() {
            return Ok(());
        }
        let rows: Vec<DbNewStackOperationRestoreEdge> = edges
            .into_iter()
            .map(|edge| DbNewStackOperationRestoreEdge::from_edge(operation_id, edge))
            .collect();
        diesel::insert_into(restore_dsl::stack_operation_restore_edge)
            .values(rows)
            .execute(conn)
            .map_err(|error| {
            map_backend_error(
                SNAPSHOT_RESTORE_EDGES_OPERATION,
                STACK_OPERATION_RESTORE_EDGE_TABLE,
                error,
            )
        })?;
        Ok(())
    }

    pub(crate) fn restore_edges(
        conn: &mut SqliteConnection,
        operation_id: &RecordId,
        repository_identity: &str,
    ) -> Result<Vec<StackEdgeRecord>> {
        use crate::sql::schema::stack_operation::dsl as operation_dsl;
        use crate::sql::schema::stack_operation_restore_edge::dsl as restore_dsl;

        let scoped: bool = diesel::select(diesel::dsl::exists(
            operation_dsl::stack_operation
                .find(operation_id)
                .filter(operation_dsl::repository_identity.eq(repository_identity)),
        ))
        .get_result(conn)
        .map_err(|error| {
            map_backend_error(LOAD_RESTORE_EDGES_OPERATION, STACK_OPERATION_TABLE, error)
        })?;
        if !scoped {
            return Err(Error::Validation { reason: OPERATION_NOT_FOUND.to_string() });
        }
        let rows: Vec<DbStackOperationRestoreEdge> = restore_dsl::stack_operation_restore_edge
            .filter(restore_dsl::operation_id.eq(operation_id))
            .select(DbStackOperationRestoreEdge::as_select())
            .order((restore_dsl::child_branch.asc(), restore_dsl::parent_branch.asc()))
            .load(conn)
            .map_err(|error| {
                map_backend_error(
                    LOAD_RESTORE_EDGES_OPERATION,
                    STACK_OPERATION_RESTORE_EDGE_TABLE,
                    error,
                )
            })?;
        Ok(rows.into_iter().map(DbStackOperationRestoreEdge::into_record).collect())
    }
}
