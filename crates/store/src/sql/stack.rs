use diesel::prelude::*;
use shared_errors::{Error, Result, StackRejection};

use crate::sql::error::{
    SqlTransactionError, immediate_transaction, map_backend_error, unwrap_transaction,
};
use crate::sql::repositories::stack::StackRepository;
use crate::sql::repositories::stack_operation::StackOperationRepository;
use crate::sql::stack_records::{
    StackImportRecord, StackProvenanceRecord, StackProviderBindingDetails, StackRecord,
    StackWithImport,
};
use crate::sql::tables::{STACK_IMPORT_TABLE, STACK_REVISION_TABLE, STACK_TABLE};
use crate::sql::types::{
    RecordId, StoredStackOperationKind, StoredStackOperationStateTag, StoredStackStepState,
};

pub const WRITE_STACK_OPERATION: &str = "write_stack";
pub const WRITE_STACK_AT_REVISION_OPERATION: &str = "write_stack_at_revision";
pub const IMPORT_STACK_OPERATION: &str = "import_stack";
pub const CREATE_STACK_OPERATION: &str = "create_stack";
pub const DELETE_STACK_OPERATION: &str = "delete_stack";
pub const APPLY_STACK_IMPORT_OPERATION: &str = "apply_stack_import";
pub const REPLACE_STACK_IF_UNCHANGED_OPERATION: &str = "replace_stack_if_unchanged";
pub const RENAME_STACK_OPERATION: &str = "rename_stack";
const READ_STACK_REVISION_OPERATION: &str = "read_stack_revision";
pub fn stack_revision(connection: &mut SqliteConnection, repository_identity: &str) -> Result<i64> {
    use crate::sql::schema::stack_revision::dsl;

    let revision: Option<i64> = dsl::stack_revision
        .filter(dsl::repository_identity.eq(repository_identity))
        .select(dsl::revision)
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(READ_STACK_REVISION_OPERATION, STACK_REVISION_TABLE, error)
        })?;
    match revision {
        Some(revision) => Ok(revision),
        None => Ok(0),
    }
}

const NON_IMPORTED_PROVENANCE_REQUIRED: &str =
    "write_stack rejects imported provenance; use import_stack";
const IMPORTED_PROVENANCE_REQUIRED: &str =
    "import_stack requires imported provenance; use write_stack";
const IMPORT_REPOSITORY_MISMATCH: &str =
    "apply_stack_import received a stack of another repository identity";
const IMPORT_REVISION_CHANGED: &str = "stack import preview no longer matches the store revision";
const REPLACEMENT_STACK_MISMATCH: &str =
    "replacement stack identity or provenance differs from the observed stack";
const SUBMISSION_BINDING_MISMATCH: &str =
    "submission binding does not match its dispatched creation step";

#[derive(Debug)]
pub struct StackImportWrite {
    pub stack: StackRecord,
    pub import: StackImportRecord,
}

#[derive(Debug)]
pub struct StackImportApplication {
    pub repository_identity: String,
    pub expected_revision: i64,
    pub imported: Vec<StackImportWrite>,
    pub rewritten: Vec<StackRecord>,
    pub removed_stack_ids: Vec<String>,
}

pub fn write_stack(connection: &mut SqliteConnection, record: &StackRecord) -> Result<()> {
    if matches!(record.provenance, StackProvenanceRecord::Imported) {
        return Err(Error::Validation { reason: NON_IMPORTED_PROVENANCE_REQUIRED.to_string() });
    }
    unwrap_transaction(
        WRITE_STACK_OPERATION,
        STACK_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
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

pub fn write_stack_at_revision(
    connection: &mut SqliteConnection,
    record: &StackRecord,
    import: Option<&StackImportRecord>,
    expected_revision: i64,
) -> Result<()> {
    if matches!(record.provenance, StackProvenanceRecord::Imported) != import.is_some() {
        return Err(Error::Validation {
            reason: if import.is_some() {
                IMPORTED_PROVENANCE_REQUIRED
            } else {
                NON_IMPORTED_PROVENANCE_REQUIRED
            }
            .to_string(),
        });
    }
    unwrap_transaction(
        WRITE_STACK_AT_REVISION_OPERATION,
        STACK_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
            if stack_revision(conn, &record.repository_identity)? != expected_revision {
                return Err(Error::Stack {
                    reason: StackRejection::StackRecoveryPreviewStale {
                        stack_id: record.id.clone(),
                    },
                }
                .into());
            }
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
            match import {
                Some(import) => StackRepository::upsert_import(conn, &record.id, import)?,
                None => StackRepository::delete_import(conn, &record.id)?,
            }
            Ok(())
        }),
    )
}

pub fn record_submission_binding(
    connection: &mut SqliteConnection,
    operation_id: &RecordId,
    repository_identity: &str,
    branch_name: &str,
    binding: &StackProviderBindingDetails,
    updated_at: i64,
) -> Result<()> {
    binding.validated()?;
    unwrap_transaction(
        WRITE_STACK_OPERATION,
        STACK_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
            let operation =
                StackOperationRepository::find_scoped(conn, operation_id, repository_identity)?
                    .ok_or_else(|| Error::Validation {
                        reason: SUBMISSION_BINDING_MISMATCH.to_owned(),
                    })?;
            let valid_state = matches!(
                operation.state.tag(),
                StoredStackOperationStateTag::Running | StoredStackOperationStateTag::Failed
            );
            let valid_step = operation.steps.iter().any(|step| {
                let valid_step_state = matches!(
                    (operation.state.tag(), step.state),
                    (StoredStackOperationStateTag::Running, StoredStackStepState::Dispatching)
                        | (StoredStackOperationStateTag::Failed, StoredStackStepState::Uncertain)
                );
                valid_step_state
                    && step.branch_name == branch_name
                    && matches!(
                        &step.action,
                        crate::sql::stack_records::StoredStackStepAction::CreateChangeRequest {
                            branch_name: action_branch,
                            target_branch,
                            account_id,
                            repository,
                        } if action_branch == branch_name
                            && target_branch == &binding.target_branch
                            && account_id == &binding.account_id
                            && repository.remote_repository_id == binding.remote_repository_id
                            && matches!(
                                (repository.provider, binding.provider),
                                (shared_types::provider::ProviderKind::GitHub, crate::sql::types::StoredProviderKind::GitHub)
                                    | (shared_types::provider::ProviderKind::GitLab, crate::sql::types::StoredProviderKind::GitLab)
                            )
                    )
            });
            if operation.kind != StoredStackOperationKind::Submit || !valid_state || !valid_step {
                return Err(
                    Error::Validation { reason: SUBMISSION_BINDING_MISMATCH.to_owned() }.into()
                );
            }
            let mut stored =
                load_stack_with_import(conn, &operation.stack_id, repository_identity)?
                    .ok_or_else(|| Error::Validation {
                        reason: SUBMISSION_BINDING_MISMATCH.to_owned(),
                    })?;
            let node = stored
                .stack
                .nodes
                .iter_mut()
                .find(|node| node.branch_name == branch_name)
                .ok_or_else(|| Error::Validation {
                reason: SUBMISSION_BINDING_MISMATCH.to_owned(),
            })?;
            if binding.source_repository_id.is_some()
                || binding.state != crate::sql::types::StoredProviderRequestState::Open
                || node.tip_oid != binding.last_seen_head_oid
                || node.provider_binding.as_ref().is_some_and(|current| current != binding)
            {
                return Err(
                    Error::Validation { reason: SUBMISSION_BINDING_MISMATCH.to_owned() }.into()
                );
            }
            node.provider_binding = Some(binding.clone());
            stored.stack.updated_at_unix_ms = updated_at;
            StackRepository::upsert(conn, &stored.stack)?;
            Ok(())
        }),
    )
}

pub fn create_stack(
    connection: &mut SqliteConnection,
    stack: &StackRecord,
    import: Option<&StackImportRecord>,
) -> Result<bool> {
    if matches!(stack.provenance, StackProvenanceRecord::Imported) != import.is_some() {
        return Err(Error::Validation {
            reason: if import.is_some() {
                IMPORTED_PROVENANCE_REQUIRED
            } else {
                NON_IMPORTED_PROVENANCE_REQUIRED
            }
            .to_string(),
        });
    }
    unwrap_transaction(
        CREATE_STACK_OPERATION,
        STACK_TABLE,
        immediate_transaction::<bool, SqlTransactionError, _>(connection, |conn| {
            if !StackRepository::insert_only(conn, stack)? {
                return Ok(false);
            }
            if let Some(import) = import {
                StackRepository::upsert_import(conn, &stack.id, import)?;
            }
            Ok(true)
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
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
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

pub fn replace_stack_if_unchanged(
    connection: &mut SqliteConnection,
    expected: &StackWithImport,
    replacement: &StackRecord,
) -> Result<()> {
    if replacement.id != expected.stack.id
        || replacement.repository_identity != expected.stack.repository_identity
        || replacement.provenance != expected.stack.provenance
    {
        return Err(Error::Validation { reason: REPLACEMENT_STACK_MISMATCH.to_string() });
    }
    unwrap_transaction(
        REPLACE_STACK_IF_UNCHANGED_OPERATION,
        STACK_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
            let current = load_stack_with_import(
                conn,
                &expected.stack.id,
                &expected.stack.repository_identity,
            )?;
            if current.as_ref() != Some(expected) {
                return Err(Error::Stack {
                    reason: StackRejection::StackSubmissionPreviewStale {
                        stack_id: expected.stack.id.clone(),
                    },
                }
                .into());
            }
            if StackOperationRepository::has_incomplete_for_stack(
                conn,
                &replacement.id,
                &replacement.repository_identity,
            )? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockWrite {
                        stack_id: replacement.id.clone(),
                    },
                }
                .into());
            }
            StackRepository::upsert(conn, replacement)?;
            match &expected.import {
                Some(import) => StackRepository::upsert_import(conn, &replacement.id, import)?,
                None => StackRepository::delete_import(conn, &replacement.id)?,
            }
            Ok(())
        }),
    )
}

pub fn rename_stack(
    connection: &mut SqliteConnection,
    stack_id: &str,
    repository_identity: &str,
    expected_display_name: Option<&str>,
    display_name: &str,
    updated_at: i64,
) -> Result<StackWithImport> {
    use crate::sql::schema::stack::dsl as stack_dsl;

    unwrap_transaction(
        RENAME_STACK_OPERATION,
        STACK_TABLE,
        immediate_transaction::<StackWithImport, SqlTransactionError, _>(connection, |conn| {
            let mut current = load_stack_with_import(conn, stack_id, repository_identity)?
                .ok_or_else(|| Error::RecordNotFound {
                    table: STACK_TABLE,
                    detail: format!("{RENAME_STACK_OPERATION}: {stack_id}"),
                })?;
            if current.stack.display_name.as_deref() != expected_display_name {
                return Err(Error::Stack {
                    reason: StackRejection::StackSyncStale { stack_id: stack_id.to_owned() },
                }
                .into());
            }
            if StackOperationRepository::has_incomplete_for_stack(
                conn,
                stack_id,
                repository_identity,
            )? {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockWrite {
                        stack_id: stack_id.to_owned(),
                    },
                }
                .into());
            }
            current.stack.display_name = Some(display_name.to_owned());
            current.stack.updated_at_unix_ms = updated_at;
            current.stack.validated()?;
            diesel::update(
                stack_dsl::stack
                    .find(stack_id)
                    .filter(stack_dsl::repository_identity.eq(repository_identity)),
            )
            .set((
                stack_dsl::display_name.eq(&current.stack.display_name),
                stack_dsl::updated_at.eq(updated_at),
            ))
            .execute(conn)
            .map_err(|error| map_backend_error(RENAME_STACK_OPERATION, STACK_TABLE, error))?;
            Ok(current)
        }),
    )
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

pub fn apply_stack_import(
    connection: &mut SqliteConnection,
    application: &StackImportApplication,
) -> Result<()> {
    let identity = application.repository_identity.as_str();
    for write in &application.imported {
        if !matches!(write.stack.provenance, StackProvenanceRecord::Imported) {
            return Err(Error::Validation { reason: IMPORTED_PROVENANCE_REQUIRED.to_string() });
        }
    }
    for record in
        application.imported.iter().map(|write| &write.stack).chain(&application.rewritten)
    {
        if record.repository_identity != identity {
            return Err(Error::Validation { reason: IMPORT_REPOSITORY_MISMATCH.to_string() });
        }
    }
    unwrap_transaction(
        APPLY_STACK_IMPORT_OPERATION,
        STACK_IMPORT_TABLE,
        immediate_transaction::<(), SqlTransactionError, _>(connection, |conn| {
            if stack_revision(conn, identity)? != application.expected_revision {
                return Err(Error::Validation { reason: IMPORT_REVISION_CHANGED.to_owned() }.into());
            }
            for record in
                application.imported.iter().map(|write| &write.stack).chain(&application.rewritten)
            {
                if StackOperationRepository::has_incomplete_for_stack(conn, &record.id, identity)? {
                    return Err(Error::Stack {
                        reason: StackRejection::IncompleteOperationsBlockWrite {
                            stack_id: record.id.clone(),
                        },
                    }
                    .into());
                }
            }
            for stack_id in &application.removed_stack_ids {
                if StackOperationRepository::has_incomplete_for_stack(conn, stack_id, identity)? {
                    return Err(Error::Stack {
                        reason: StackRejection::IncompleteOperationsBlockDelete {
                            stack_id: stack_id.clone(),
                        },
                    }
                    .into());
                }
            }
            for stack_id in &application.removed_stack_ids {
                StackRepository::delete_scoped(conn, stack_id, identity)?;
            }
            for record in
                application.imported.iter().map(|write| &write.stack).chain(&application.rewritten)
            {
                StackRepository::release_branch_membership(conn, &record.id, identity)?;
            }
            for write in &application.imported {
                StackRepository::upsert(conn, &write.stack)?;
                StackRepository::upsert_import(conn, &write.stack.id, &write.import)?;
            }
            for record in &application.rewritten {
                StackRepository::upsert(conn, record)?;
                if !matches!(record.provenance, StackProvenanceRecord::Imported) {
                    StackRepository::delete_import(conn, &record.id)?;
                }
            }
            Ok(())
        }),
    )
}
