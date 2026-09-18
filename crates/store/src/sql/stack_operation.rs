use diesel::prelude::*;
use shared_errors::Result;

use crate::sql::error::{unwrap_transaction, SqlTransactionError};
use crate::sql::repositories::stack_operation::StackOperationRepository;
use crate::sql::stack_records::{
    StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
};
use crate::sql::tables::{STACK_OPERATION_STEP_TABLE, STACK_OPERATION_TABLE};
use crate::sql::types::{RecordId, StoredStackStepState};

pub const BEGIN_STACK_OPERATION: &str = "begin_stack_operation";
pub const TRANSITION_STACK_OPERATION: &str = "transition_stack_operation_state";
pub const SET_STACK_OPERATION_STEP_STATE: &str = "set_stack_operation_step_state";
pub const APPEND_STACK_OPERATION_STEPS: &str = "append_stack_operation_steps";
pub const PRUNE_STACK_OPERATION_RETENTION: &str = "prune_stack_operation_retention";

pub fn begin_stack_operation(
    connection: &mut SqliteConnection,
    record: &StackOperationRecord,
) -> Result<()> {
    unwrap_transaction(
        BEGIN_STACK_OPERATION,
        STACK_OPERATION_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            StackOperationRepository::insert(conn, record)?;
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
