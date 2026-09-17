use diesel::prelude::*;
use shared_errors::{Error, Result, StackRejection};

use crate::sql::error::{unwrap_transaction, SqlTransactionError};
use crate::sql::repositories::stack::StackRepository;
use crate::sql::repositories::stack_operation::StackOperationRepository;
use crate::sql::stack_records::{
    StackImportRecord, StackProvenanceRecord, StackRecord, StackWithImport,
};
use crate::sql::tables::{STACK_IMPORT_TABLE, STACK_TABLE};

pub const WRITE_STACK_OPERATION: &str = "write_stack";
pub const IMPORT_STACK_OPERATION: &str = "import_stack";
pub const DELETE_STACK_OPERATION: &str = "delete_stack";

const NON_IMPORTED_PROVENANCE_REQUIRED: &str =
    "write_stack rejects imported provenance; use import_stack";
const IMPORTED_PROVENANCE_REQUIRED: &str =
    "import_stack requires imported provenance; use write_stack";

pub fn write_stack(connection: &mut SqliteConnection, record: &StackRecord) -> Result<()> {
    if matches!(record.provenance, StackProvenanceRecord::Imported) {
        return Err(Error::Validation { reason: NON_IMPORTED_PROVENANCE_REQUIRED.to_string() });
    }
    unwrap_transaction(
        WRITE_STACK_OPERATION,
        STACK_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            if StackOperationRepository::has_incomplete_for_stack(
                conn,
                &record.id,
                &record.repository_identity,
            )? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockWrite {
                        stack_id: record.id.clone(),
                    },
                }
                .into());
            }
            StackRepository::upsert(conn, record)?;
            StackRepository::delete_import(conn, &record.id)?;
            Ok(())
        }),
    )
}

pub fn import_stack(
    connection: &mut SqliteConnection,
    stack: &StackRecord,
    import: &StackImportRecord,
) -> Result<()> {
    if !matches!(stack.provenance, StackProvenanceRecord::Imported) {
        return Err(Error::Validation { reason: IMPORTED_PROVENANCE_REQUIRED.to_string() });
    }
    unwrap_transaction(
        IMPORT_STACK_OPERATION,
        STACK_IMPORT_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            if StackOperationRepository::has_incomplete_for_stack(
                conn,
                &stack.id,
                &stack.repository_identity,
            )? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockWrite {
                        stack_id: stack.id.clone(),
                    },
                }
                .into());
            }
            StackRepository::upsert(conn, stack)?;
            StackRepository::upsert_import(conn, &stack.id, import)?;
            Ok(())
        }),
    )
}

pub fn load_stack(
    connection: &mut SqliteConnection,
    id: &str,
    repository_identity: &str,
) -> Result<Option<StackRecord>> {
    StackRepository::find_scoped(connection, id, repository_identity)
}

pub fn load_stack_with_import(
    connection: &mut SqliteConnection,
    id: &str,
    repository_identity: &str,
) -> Result<Option<StackWithImport>> {
    let Some(stack) = StackRepository::find_scoped(connection, id, repository_identity)? else {
        return Ok(None);
    };
    let import = StackRepository::find_import(connection, id)?;
    Ok(Some(StackWithImport { stack, import }))
}

pub fn list_stacks_for_repository(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<Vec<StackRecord>> {
    StackRepository::list_for_repository(connection, repository_identity)
}

pub fn delete_stack(
    connection: &mut SqliteConnection,
    id: &str,
    repository_identity: &str,
) -> Result<bool> {
    unwrap_transaction(
        DELETE_STACK_OPERATION,
        STACK_TABLE,
        connection.transaction::<bool, SqlTransactionError, _>(|conn| {
            if StackOperationRepository::has_incomplete_for_stack(conn, id, repository_identity)? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockDelete {
                        stack_id: id.to_string(),
                    },
                }
                .into());
            }
            Ok(StackRepository::delete_scoped(conn, id, repository_identity)?)
        }),
    )
}
