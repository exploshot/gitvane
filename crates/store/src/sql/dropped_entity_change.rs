use diesel::dsl::{exists, not};
use diesel::prelude::*;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{DroppedEntityChange, NewDroppedEntityChange};

use crate::sql::error::{list_limit_exceeded, map_backend_error};
use crate::sql::limits::MAX_DROPPED_ENTITY_CHANGES_PER_STACK;
use crate::sql::schema::{dropped_entity_change, stack_operation};
use crate::sql::tables::DROPPED_ENTITY_CHANGE_TABLE;

const INSERT_OPERATION: &str = "dropped_entity_change_insert";
const LIST_OPERATION: &str = "dropped_entity_change_list";
const REVIEW_OPERATION: &str = "dropped_entity_change_review";
const DELETE_OPERATION: &str = "dropped_entity_change_delete";
const COMMIT_OPERATION: &str = "dropped_entity_change_commit";
const INVALID_RECORD: &str = "dropped entity change has invalid fields";
const PENDING: &str = "pending";
const COMMITTED: &str = "committed";
const COMPLETED: &str = "completed";
const MAX_DROPPED_TEXT_BYTES: usize = 1024 * 1024;
const GIT_OID_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
const DROPPED_CHANGE_LIST_OVERFLOW_PROBE_ROWS: i64 = 1;

#[derive(Queryable, Selectable)]
#[diesel(table_name = dropped_entity_change)]
struct Row {
    id: i64,
    repository_identity: String,
    stack_id: String,
    operation_id: String,
    branch_name: String,
    entity_kind: String,
    qualified_name: String,
    file_path: String,
    trunk_commit_oid: String,
    resolved_commit_oid: String,
    content_sha256: String,
    dropped_text: String,
    state: String,
    recorded_at_unix_ms: i64,
    reviewed_at_unix_ms: Option<i64>,
}

impl From<Row> for DroppedEntityChange {
    fn from(row: Row) -> Self {
        let _ = &row.state;
        Self {
            id: row.id,
            repository_identity: row.repository_identity,
            stack_id: row.stack_id,
            operation_id: row.operation_id,
            branch_name: row.branch_name,
            entity_kind: row.entity_kind,
            qualified_name: row.qualified_name,
            file_path: row.file_path,
            trunk_commit_oid: row.trunk_commit_oid,
            resolved_commit_oid: row.resolved_commit_oid,
            content_sha256: row.content_sha256,
            dropped_text: row.dropped_text,
            recorded_at_unix_ms: row.recorded_at_unix_ms,
            reviewed_at_unix_ms: row.reviewed_at_unix_ms,
        }
    }
}

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn validate(record: &NewDroppedEntityChange) -> Result<()> {
    let fields = [
        &record.repository_identity,
        &record.stack_id,
        &record.operation_id,
        &record.branch_name,
        &record.entity_kind,
        &record.qualified_name,
        &record.file_path,
    ];
    if fields.iter().any(|field| field.is_empty())
        || record.dropped_text.len() > MAX_DROPPED_TEXT_BYTES
        || !valid_hex(&record.trunk_commit_oid, GIT_OID_HEX_LENGTH)
        || !valid_hex(&record.resolved_commit_oid, GIT_OID_HEX_LENGTH)
        || !valid_hex(&record.content_sha256, SHA256_HEX_LENGTH)
        || record.content_sha256 != format!("{:x}", Sha256::digest(record.dropped_text.as_bytes()))
    {
        return Err(Error::Validation { reason: INVALID_RECORD.to_string() });
    }
    Ok(())
}

pub fn insert(connection: &mut SqliteConnection, records: &[NewDroppedEntityChange]) -> Result<()> {
    for record in records {
        validate(record)?;
    }
    connection
        .transaction::<_, diesel::result::Error, _>(|connection| {
            for record in records {
                diesel::insert_into(dropped_entity_change::table)
                    .values((
                        dropped_entity_change::repository_identity.eq(&record.repository_identity),
                        dropped_entity_change::stack_id.eq(&record.stack_id),
                        dropped_entity_change::operation_id.eq(&record.operation_id),
                        dropped_entity_change::branch_name.eq(&record.branch_name),
                        dropped_entity_change::entity_kind.eq(&record.entity_kind),
                        dropped_entity_change::qualified_name.eq(&record.qualified_name),
                        dropped_entity_change::file_path.eq(&record.file_path),
                        dropped_entity_change::trunk_commit_oid.eq(&record.trunk_commit_oid),
                        dropped_entity_change::resolved_commit_oid.eq(&record.resolved_commit_oid),
                        dropped_entity_change::content_sha256.eq(&record.content_sha256),
                        dropped_entity_change::dropped_text.eq(&record.dropped_text),
                        dropped_entity_change::state.eq(PENDING),
                        dropped_entity_change::recorded_at_unix_ms.eq(record.recorded_at_unix_ms),
                    ))
                    .on_conflict_do_nothing()
                    .execute(connection)?;
            }
            Ok(())
        })
        .map_err(|error| map_backend_error(INSERT_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))
}

pub fn commit_operation(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    operation_id: &str,
) -> Result<()> {
    connection
        .transaction::<_, diesel::result::Error, _>(|connection| {
            diesel::update(
                dropped_entity_change::table
                    .filter(dropped_entity_change::repository_identity.eq(repository_identity))
                    .filter(dropped_entity_change::operation_id.eq(operation_id))
                    .filter(dropped_entity_change::state.eq(PENDING)),
            )
            .set(dropped_entity_change::state.eq(COMMITTED))
            .execute(connection)?;
            let retained = diesel::alias!(crate::sql::schema::dropped_entity_change as retained);
            let retained_ids = retained
                .filter(
                    retained
                        .field(dropped_entity_change::repository_identity)
                        .eq(dropped_entity_change::repository_identity),
                )
                .filter(
                    retained
                        .field(dropped_entity_change::stack_id)
                        .eq(dropped_entity_change::stack_id),
                )
                .filter(retained.field(dropped_entity_change::state).eq(COMMITTED))
                .order((
                    retained.field(dropped_entity_change::recorded_at_unix_ms).desc(),
                    retained.field(dropped_entity_change::id).desc(),
                ))
                .limit(MAX_DROPPED_ENTITY_CHANGES_PER_STACK)
                .select(retained.field(dropped_entity_change::id));
            diesel::delete(
                dropped_entity_change::table
                    .filter(dropped_entity_change::repository_identity.eq(repository_identity))
                    .filter(dropped_entity_change::state.eq(COMMITTED))
                    .filter(not(dropped_entity_change::id.eq_any(retained_ids))),
            )
            .execute(connection)?;
            Ok(())
        })
        .map_err(|error| map_backend_error(COMMIT_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))?;
    Ok(())
}

pub fn delete_operation(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    operation_id: &str,
) -> Result<()> {
    diesel::delete(
        dropped_entity_change::table
            .filter(dropped_entity_change::repository_identity.eq(repository_identity))
            .filter(dropped_entity_change::operation_id.eq(operation_id))
            .filter(dropped_entity_change::state.eq(PENDING)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(DELETE_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))?;
    Ok(())
}

pub fn delete_branch(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    operation_id: &str,
    branch_name: &str,
) -> Result<()> {
    diesel::delete(
        dropped_entity_change::table
            .filter(dropped_entity_change::repository_identity.eq(repository_identity))
            .filter(dropped_entity_change::operation_id.eq(operation_id))
            .filter(dropped_entity_change::branch_name.eq(branch_name))
            .filter(dropped_entity_change::state.eq(PENDING)),
    )
    .execute(connection)
    .map_err(|error| map_backend_error(DELETE_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))?;
    Ok(())
}

pub fn list(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    stack_id: &str,
) -> Result<Vec<DroppedEntityChange>> {
    let rows: Vec<Row> = dropped_entity_change::table
        .filter(dropped_entity_change::repository_identity.eq(repository_identity))
        .filter(dropped_entity_change::stack_id.eq(stack_id))
        .filter(dropped_entity_change::state.eq(COMMITTED))
        .filter(not(exists(
            stack_operation::table
                .filter(stack_operation::id.eq(dropped_entity_change::operation_id))
                .filter(
                    stack_operation::repository_identity
                        .eq(dropped_entity_change::repository_identity),
                )
                .filter(stack_operation::state.ne(COMPLETED)),
        )))
        .order((
            dropped_entity_change::recorded_at_unix_ms.desc(),
            dropped_entity_change::id.desc(),
        ))
        .limit(MAX_DROPPED_ENTITY_CHANGES_PER_STACK + DROPPED_CHANGE_LIST_OVERFLOW_PROBE_ROWS)
        .select(Row::as_select())
        .load(connection)
        .map_err(|error| map_backend_error(LIST_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))?;
    if rows.len() as i64 > MAX_DROPPED_ENTITY_CHANGES_PER_STACK {
        return Err(list_limit_exceeded(
            LIST_OPERATION,
            DROPPED_ENTITY_CHANGE_TABLE,
            MAX_DROPPED_ENTITY_CHANGES_PER_STACK,
        ));
    }
    Ok(rows.into_iter().map(DroppedEntityChange::from).collect())
}

pub fn mark_reviewed(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    stack_id: &str,
    id: i64,
    reviewed_at_unix_ms: i64,
) -> Result<bool> {
    let count = diesel::update(
        dropped_entity_change::table
            .filter(dropped_entity_change::id.eq(id))
            .filter(dropped_entity_change::repository_identity.eq(repository_identity))
            .filter(dropped_entity_change::stack_id.eq(stack_id))
            .filter(dropped_entity_change::state.eq(COMMITTED))
            .filter(not(exists(
                stack_operation::table
                    .filter(stack_operation::id.eq(dropped_entity_change::operation_id))
                    .filter(
                        stack_operation::repository_identity
                            .eq(dropped_entity_change::repository_identity),
                    )
                    .filter(stack_operation::state.ne(COMPLETED)),
            )))
            .filter(dropped_entity_change::reviewed_at_unix_ms.is_null()),
    )
    .set(dropped_entity_change::reviewed_at_unix_ms.eq(reviewed_at_unix_ms))
    .execute(connection)
    .map_err(|error| map_backend_error(REVIEW_OPERATION, DROPPED_ENTITY_CHANGE_TABLE, error))?;
    Ok(count != 0)
}
