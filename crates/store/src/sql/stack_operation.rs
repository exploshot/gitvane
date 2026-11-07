use diesel::prelude::*;
use shared_errors::{Error, Result, StackRejection};

use crate::sql::error::{SqlTransactionError, immediate_transaction, unwrap_transaction};
use crate::sql::repositories::stack::StackRepository;
use crate::sql::repositories::stack_operation::StackOperationRepository;
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportRecord, StackOperationRecord, StackOperationStateRecord,
    StackOperationStepRecord, StackProvenanceRecord, StackRecord,
};
use crate::sql::tables::{
    STACK_OPERATION_RESTORE_EDGE_TABLE, STACK_OPERATION_STEP_TABLE, STACK_OPERATION_TABLE,
};
use crate::sql::types::{RecordId, StoredStackOperationKind, StoredStackStepState};

pub const BEGIN_STACK_OPERATION: &str = "begin_stack_operation";
pub const TRANSITION_STACK_OPERATION: &str = "transition_stack_operation_state";
pub const SET_STACK_OPERATION_STEP_STATE: &str = "set_stack_operation_step_state";
pub const RESOLVE_UNCERTAIN_SUBMISSION_STEP: &str = "resolve_uncertain_submission_step";
pub const STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX: &str = "stack submission recovery observed ";
pub const APPEND_STACK_OPERATION_STEPS: &str = "append_stack_operation_steps";
pub const PRUNE_STACK_OPERATION_RETENTION: &str = "prune_stack_operation_retention";
pub const COMPLETE_STACK_RESTACK: &str = "complete_stack_restack";
pub const LOAD_STACK_OPERATION_RESTORE_EDGES: &str = "load_stack_operation_restore_edges";

const COMPLETED_STACK_IMPORT_MISMATCH: &str =
    "a completed restack carries an import record exactly when the stack is imported";
const COMPLETED_STACK_OPERATION_MISMATCH: &str =
    "the completed stack is not the restacked stack of the completing operation";

#[derive(Debug)]
pub struct StackRestackCompletion {
    pub operation_id: RecordId,
    pub repository_identity: String,
    pub updated_at_unix_ms: i64,
    pub stack: StackRecord,
    pub import: Option<StackImportRecord>,
}

pub fn begin_stack_operation(
    connection: &mut SqliteConnection,
    record: &StackOperationRecord,
) -> Result<()> {
    unwrap_transaction(
        BEGIN_STACK_OPERATION,
        STACK_OPERATION_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            StackOperationRepository::insert(conn, record)?;
            if record.kind == StoredStackOperationKind::Restack {
                StackOperationRepository::snapshot_restore_edges(
                    conn,
                    &record.id,
                    &record.stack_id,
                )?;
            }
            StackOperationRepository::prune_retention(conn, &record.repository_identity)?;
            Ok(())
        }),
    )
}

pub fn transition_stack_operation_state(
    connection: &mut SqliteConnection,
    id: &RecordId,
    repository_identity: &str,
    next_state: &StackOperationStateRecord,
    updated_at_unix_ms: i64,
) -> Result<StackOperationRecord> {
    unwrap_transaction(
        TRANSITION_STACK_OPERATION,
        STACK_OPERATION_TABLE,
        connection.transaction::<StackOperationRecord, SqlTransactionError, _>(|conn| {
            Ok(StackOperationRepository::transition_state(
                conn,
                id,
                repository_identity,
                next_state,
                updated_at_unix_ms,
            )?)
        }),
    )
}

// see NGG-593: the Completed transition and the restacked stack commit in one
// transaction, so an interrupted restack never leaves a stale stack record.
pub fn complete_stack_restack(
    connection: &mut SqliteConnection,
    completion: &StackRestackCompletion,
) -> Result<StackOperationRecord> {
    let imported = matches!(completion.stack.provenance, StackProvenanceRecord::Imported);
    if imported != completion.import.is_some() {
        return Err(Error::Validation { reason: COMPLETED_STACK_IMPORT_MISMATCH.to_string() });
    }
    if completion.stack.repository_identity != completion.repository_identity {
        return Err(Error::Validation { reason: COMPLETED_STACK_OPERATION_MISMATCH.to_string() });
    }
    unwrap_transaction(
        COMPLETE_STACK_RESTACK,
        STACK_OPERATION_TABLE,
        immediate_transaction::<StackOperationRecord, SqlTransactionError, _>(connection, |conn| {
            let completed = StackOperationRepository::transition_state(
                conn,
                &completion.operation_id,
                &completion.repository_identity,
                &StackOperationStateRecord::Completed,
                completion.updated_at_unix_ms,
            )?;
            if completed.kind != StoredStackOperationKind::Restack
                || completed.stack_id != completion.stack.id
            {
                return Err(Error::Validation {
                    reason: COMPLETED_STACK_OPERATION_MISMATCH.to_string(),
                }
                .into());
            }
            if StackOperationRepository::has_incomplete_for_stack(
                conn,
                &completion.stack.id,
                &completion.repository_identity,
            )? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockWrite {
                        stack_id: completion.stack.id.clone(),
                    },
                }
                .into());
            }
            StackRepository::upsert(conn, &completion.stack)?;
            match &completion.import {
                Some(import) => StackRepository::upsert_import(conn, &completion.stack.id, import)?,
                None => StackRepository::delete_import(conn, &completion.stack.id)?,
            }
            Ok(completed)
        }),
    )
}

pub fn load_stack_operation_restore_edges(
    connection: &mut SqliteConnection,
    operation_id: &RecordId,
    repository_identity: &str,
) -> Result<Vec<StackEdgeRecord>> {
    unwrap_transaction(
        LOAD_STACK_OPERATION_RESTORE_EDGES,
        STACK_OPERATION_RESTORE_EDGE_TABLE,
        connection.transaction::<Vec<StackEdgeRecord>, SqlTransactionError, _>(|conn| {
            Ok(StackOperationRepository::restore_edges(conn, operation_id, repository_identity)?)
        }),
    )
}

pub fn set_stack_operation_step_state(
    connection: &mut SqliteConnection,
    operation_id: &RecordId,
    repository_identity: &str,
    ordinal: i32,
    state: StoredStackStepState,
    updated_at_unix_ms: i64,
) -> Result<()> {
    unwrap_transaction(
        SET_STACK_OPERATION_STEP_STATE,
        STACK_OPERATION_STEP_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            StackOperationRepository::set_step_state(
                conn,
                operation_id,
                repository_identity,
                ordinal,
                state,
                updated_at_unix_ms,
            )?;
            Ok(())
        }),
    )
}

pub fn resolve_uncertain_submission_step(
    connection: &mut SqliteConnection,
    operation_id: &RecordId,
    repository_identity: &str,
    ordinal: i32,
    state: StoredStackStepState,
    updated_at_unix_ms: i64,
) -> Result<StackOperationRecord> {
    crate::sql::error::transaction(
        connection,
        RESOLVE_UNCERTAIN_SUBMISSION_STEP,
        STACK_OPERATION_STEP_TABLE,
        |conn| {
            StackOperationRepository::resolve_uncertain_submission_step(
                conn,
                operation_id,
                repository_identity,
                ordinal,
                state,
                updated_at_unix_ms,
            )
        },
    )
}

pub fn append_stack_operation_steps(
    connection: &mut SqliteConnection,
    operation_id: &RecordId,
    repository_identity: &str,
    steps: &[StackOperationStepRecord],
    updated_at_unix_ms: i64,
) -> Result<()> {
    unwrap_transaction(
        APPEND_STACK_OPERATION_STEPS,
        STACK_OPERATION_STEP_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            StackOperationRepository::append_steps(
                conn,
                operation_id,
                repository_identity,
                steps,
                updated_at_unix_ms,
            )?;
            Ok(())
        }),
    )
}

pub fn find_stack_operation(
    connection: &mut SqliteConnection,
    id: &RecordId,
    repository_identity: &str,
) -> Result<Option<StackOperationRecord>> {
    StackOperationRepository::find_scoped(connection, id, repository_identity)
}

pub fn list_incomplete_stack_operations(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<Vec<StackOperationRecord>> {
    StackOperationRepository::list_incomplete_for_repository(connection, repository_identity)
}

pub fn stack_operation_in_flight(
    connection: &mut SqliteConnection,
    stack_id: &str,
    repository_identity: &str,
) -> Result<Option<String>> {
    StackOperationRepository::in_flight_for_stack(connection, stack_id, repository_identity)
}

pub fn list_recoverable_stack_operations(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<Vec<StackOperationRecord>> {
    StackOperationRepository::list_recoverable_for_repository(connection, repository_identity)
}

pub fn list_stack_operation_ids_for_stack(
    connection: &mut SqliteConnection,
    stack_id: &str,
    repository_identity: &str,
) -> Result<Vec<RecordId>> {
    StackOperationRepository::list_ids_for_stack(connection, stack_id, repository_identity)
}

pub fn prune_stack_operation_retention(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<usize> {
    unwrap_transaction(
        PRUNE_STACK_OPERATION_RETENTION,
        STACK_OPERATION_TABLE,
        connection.transaction::<usize, SqlTransactionError, _>(|conn| {
            Ok(StackOperationRepository::prune_retention(conn, repository_identity)?)
        }),
    )
}
