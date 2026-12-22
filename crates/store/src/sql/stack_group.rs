use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, StackRejection};
use shared_types::provider::ProviderKind;
use shared_types::{DroppedEntityChange, NewDroppedEntityChange};

use crate::engine::{
    Engine, Keyspace, Record, RecordKey, RecordVersion, STACK_BRANCH_OWNERS,
    STACK_DROPPED_CHANGE_SEQUENCE, STACK_DROPPED_CHANGES, STACK_GROUP_IMPORTS, STACK_IDENTITIES,
    STACK_OPERATION_GATES, STACK_OPERATION_RESTORE_EDGES, STACK_OPERATIONS, STACK_PLAN_TITLES,
    STACK_RECORDS, STACK_REVISIONS, Snapshot, WriteSet,
};
use crate::sql::dropped_entity_change::validate as validate_dropped_change;
use crate::sql::error::list_limit_exceeded;
use crate::sql::limits::{
    MAX_DROPPED_ENTITY_CHANGES_PER_STACK, STACK_INCOMPLETE_OPERATION_LIST_LIMIT, STACK_LIST_LIMIT,
    STACK_OPERATION_FOR_STACK_LIST_LIMIT, STACK_OPERATION_RETENTION_LIMIT,
};
use crate::sql::stack_records::{
    STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX, StackEdgeRecord, StackImportApplication,
    StackImportRecord, StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    StackProvenanceRecord, StackProviderBindingDetails, StackRecord, StackRestackCompletion,
    StackWithImport, StoredStackStepAction, validate_step_timestamp, validate_steps_from,
};
use crate::sql::subjects::{DROPPED_ENTITY_CHANGE_TABLE, STACK_OPERATION_TABLE, STACK_TABLE};
use crate::sql::types::{
    RecordId, StoredProviderKind, StoredProviderRequestState, StoredStackOperationKind,
    StoredStackOperationStateTag, StoredStackStepState,
};

const LIST_STACKS_OPERATION: &str = "stack_group_list_stacks";
const LIST_INCOMPLETE_OPERATION: &str = "stack_group_list_incomplete_operations";
const LIST_RECOVERABLE_OPERATION: &str = "stack_group_list_recoverable_operations";
const LIST_DROPPED_OPERATION: &str = "stack_group_list_dropped_entity_changes";
const CROSS_REPOSITORY_WRITE: &str = "stack id belongs to another repository identity";
const NON_IMPORTED_PROVENANCE_REQUIRED: &str =
    "write_stack rejects imported provenance; use import_stack";
const IMPORTED_PROVENANCE_REQUIRED: &str =
    "import_stack requires imported provenance; use write_stack";
const SUBMISSION_BINDING_MISMATCH: &str =
    "submission binding does not match its dispatched creation step";
const COMPLETED_STACK_IMPORT_MISMATCH: &str =
    "a completed restack carries an import record exactly when the stack is imported";
const COMPLETED_STACK_OPERATION_MISMATCH: &str =
    "the completed stack is not the restacked stack of the completing operation";
const IMPORT_REPOSITORY_MISMATCH: &str =
    "apply_stack_import received a stack of another repository identity";
const IMPORT_REVISION_CHANGED: &str = "stack import preview no longer matches the store revision";
const REPLACEMENT_STACK_MISMATCH: &str =
    "replacement stack identity or provenance differs from the observed stack";
const RENAME_STACK_OPERATION: &str = "rename_stack";
const OPERATION_NOT_FOUND: &str = "stack operation was not found for the given scope";
const OPERATION_EXISTS: &str = "stack operation already exists";
const OPERATION_ALREADY_TERMINAL: &str = "stack operation state is already terminal";
const DISALLOWED_TRANSITION: &str = "stack operation transition is not allowed from its state";
const STEP_NOT_FOUND: &str = "stack operation step was not found";
const FIRST_COUNT: i64 = 1;
const NO_COUNT: i64 = 0;
const UNREPRESENTABLE_LIMIT: &str = "stack group limit is unrepresentable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDroppedChange {
    change: DroppedEntityChange,
    committed: bool,
}

pub struct StackGroup<'engine> {
    engine: &'engine Engine,
}

fn bound(limit: i64) -> Result<usize> {
    usize::try_from(limit).map_err(|_| rejected(UNREPRESENTABLE_LIMIT))
}

fn rejected(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn scoped_key(repository_identity: &str, name: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(name)
}

fn repository_key(repository_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_identity)
}

fn gate_key(repository_identity: &str, stack_id: &str) -> RecordKey {
    scoped_key(repository_identity, stack_id)
}

fn dropped_change_key(change: &NewDroppedEntityChange) -> RecordKey {
    RecordKey::new()
        .text(&change.repository_identity)
        .text(&change.stack_id)
        .text(&change.operation_id)
        .text(&change.branch_name)
        .text(&change.entity_kind)
        .text(&change.qualified_name)
        .text(&change.file_path)
        .text(&change.trunk_commit_oid)
        .text(&change.resolved_commit_oid)
        .text(&change.content_sha256)
}

fn counter_value(snapshot: &Snapshot, keyspace: &Keyspace<i64>, key: &RecordKey) -> Result<i64> {
    match snapshot.get(keyspace, key)? {
        Some(record) => Ok(record.value),
        None => Ok(NO_COUNT),
    }
}

fn bump_counter(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    keyspace: &Keyspace<i64>,
    key: &RecordKey,
) -> Result<()> {
    match snapshot.get(keyspace, key)? {
        Some(record) => {
            writes.put_if(keyspace, key, record.version, &record.value.saturating_add(1))
        }
        None => writes.put_if(keyspace, key, RecordVersion::ABSENT, &FIRST_COUNT),
    }
}

fn is_incomplete(tag: StoredStackOperationStateTag) -> bool {
    matches!(
        tag,
        StoredStackOperationStateTag::Planned
            | StoredStackOperationStateTag::Running
            | StoredStackOperationStateTag::Paused
    )
}

fn is_recoverable(tag: StoredStackOperationStateTag) -> bool {
    matches!(
        tag,
        StoredStackOperationStateTag::Paused
            | StoredStackOperationStateTag::Failed
            | StoredStackOperationStateTag::Aborted
    )
}

fn is_allowed_transition(
    current: StoredStackOperationStateTag,
    next: StoredStackOperationStateTag,
) -> bool {
    use StoredStackOperationStateTag::{Aborted, Completed, Failed, Paused, Planned, Running};
    matches!(
        (current, next),
        (Planned, Running | Aborted)
            | (Running, Paused | Completed | Aborted | Failed)
            | (Paused, Running | Aborted | Failed)
            | (Failed, Aborted | Completed)
    )
}

fn operations_of(
    snapshot: &Snapshot,
    repository_identity: &str,
) -> Result<Vec<(RecordKey, Record<StackOperationRecord>)>> {
    snapshot.scan_prefix(&STACK_OPERATIONS, &repository_key(repository_identity))
}

fn operation_values_of(
    snapshot: &Snapshot,
    repository_identity: &str,
) -> Result<Vec<StackOperationRecord>> {
    snapshot.scan_values(&STACK_OPERATIONS, &repository_key(repository_identity))
}

fn has_incomplete(
    operations: &[(RecordKey, Record<StackOperationRecord>)],
    stack_id: &str,
    excluding: Option<&RecordId>,
) -> bool {
    operations.iter().any(|(_, record)| {
        record.value.stack_id == stack_id
            && excluding != Some(&record.value.id)
            && is_incomplete(record.value.state.tag())
    })
}

fn sorted_stack(record: &StackRecord) -> StackRecord {
    let mut sorted = record.clone();
    sorted.nodes.sort_by(|left, right| left.branch_name.cmp(&right.branch_name));
    sorted.edges.sort_by(|left, right| {
        (&left.child_branch, &left.parent_branch).cmp(&(&right.child_branch, &right.parent_branch))
    });
    sorted.native_chain_overrides.sort_by(|left, right| left.fork_branch.cmp(&right.fork_branch));
    sorted.frozen_branches.sort();
    sorted
}

type BranchOwnerOverlay = HashMap<String, Option<String>>;

fn branch_owner(
    snapshot: &Snapshot,
    overlay: &BranchOwnerOverlay,
    repository: &str,
    branch_name: &str,
) -> Result<Option<String>> {
    match overlay.get(branch_name) {
        Some(staged) => Ok(staged.clone()),
        None => Ok(snapshot
            .get(&STACK_BRANCH_OWNERS, &scoped_key(repository, branch_name))?
            .map(|owner| owner.value)),
    }
}

fn stage_branch_release(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    overlay: &mut BranchOwnerOverlay,
    repository: &str,
    branch_name: &str,
) -> Result<()> {
    let owner_key = scoped_key(repository, branch_name);
    writes.delete_if(
        &STACK_BRANCH_OWNERS,
        &owner_key,
        snapshot.version(&STACK_BRANCH_OWNERS, &owner_key)?,
    )?;
    writes.delete(&STACK_PLAN_TITLES, &owner_key)?;
    overlay.insert(branch_name.to_owned(), None);
    Ok(())
}

fn load_with_import(
    snapshot: &Snapshot,
    id: &str,
    repository_identity: &str,
) -> Result<Option<StackWithImport>> {
    let Some(stack) = snapshot.get(&STACK_RECORDS, &scoped_key(repository_identity, id))? else {
        return Ok(None);
    };
    let import = snapshot.get(&STACK_GROUP_IMPORTS, &RecordKey::new().text(id))?;
    Ok(Some(StackWithImport { stack: stack.value, import: import.map(|record| record.value) }))
}

fn stage_removal(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    overlay: &mut BranchOwnerOverlay,
    repository_identity: &str,
    stack_id: &str,
) -> Result<()> {
    let stored_key = scoped_key(repository_identity, stack_id);
    let Some(existing) = snapshot.get(&STACK_RECORDS, &stored_key)? else {
        return Ok(());
    };
    writes.delete_if(&STACK_RECORDS, &stored_key, existing.version)?;
    writes.delete(&STACK_IDENTITIES, &RecordKey::new().text(stack_id))?;
    writes.delete(&STACK_GROUP_IMPORTS, &RecordKey::new().text(stack_id))?;
    for node in &existing.value.nodes {
        stage_branch_release(snapshot, writes, overlay, repository_identity, &node.branch_name)?;
    }
    bump_counter(snapshot, writes, &STACK_REVISIONS, &repository_key(repository_identity))?;
    bump_counter(snapshot, writes, &STACK_OPERATION_GATES, &gate_key(repository_identity, stack_id))
}

fn stage_stack_upsert(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &StackRecord,
) -> Result<()> {
    let mut overlay = BranchOwnerOverlay::new();
    stage_stack_upsert_overlaid(snapshot, writes, record, &mut overlay, StackTitleWrite::Preserve)
}

#[derive(Clone, Copy)]
enum StackTitleWrite {
    Preserve,
    Replace,
}

fn stage_stack_upsert_overlaid(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    record: &StackRecord,
    overlay: &mut BranchOwnerOverlay,
    title: StackTitleWrite,
) -> Result<()> {
    record.validated()?;
    let repository = record.repository_identity.as_str();
    let identity_key = RecordKey::new().text(&record.id);
    match snapshot.get(&STACK_IDENTITIES, &identity_key)? {
        Some(owner) if owner.value != repository => {
            return Err(Error::Validation {
                reason: format!("{CROSS_REPOSITORY_WRITE}: {}", record.id),
            });
        }
        Some(_) => {}
        None => writes.put_if(
            &STACK_IDENTITIES,
            &identity_key,
            RecordVersion::ABSENT,
            &repository.to_owned(),
        )?,
    }
    let stored_key = scoped_key(repository, &record.id);
    let existing = snapshot.get(&STACK_RECORDS, &stored_key)?;
    for node in &record.nodes {
        match branch_owner(snapshot, overlay, repository, &node.branch_name)? {
            Some(owner) if owner != record.id => {
                return Err(Error::Stack {
                    reason: StackRejection::BranchInTwoStacks {
                        branch_name: node.branch_name.clone(),
                        stack_id: owner,
                        other_stack_id: record.id.clone(),
                    },
                });
            }
            Some(_) => {}
            None => {
                let owner_key = scoped_key(repository, &node.branch_name);
                writes.put_if(
                    &STACK_BRANCH_OWNERS,
                    &owner_key,
                    snapshot.version(&STACK_BRANCH_OWNERS, &owner_key)?,
                    &record.id,
                )?;
                overlay.insert(node.branch_name.clone(), Some(record.id.clone()));
            }
        }
    }
    let mut stored = sorted_stack(record);
    let stored_version = match &existing {
        Some(existing) => {
            for node in &existing.value.nodes {
                if record.nodes.iter().all(|next| next.branch_name != node.branch_name) {
                    stage_branch_release(snapshot, writes, overlay, repository, &node.branch_name)?;
                }
            }
            if let StackTitleWrite::Preserve = title {
                stored.display_name.clone_from(&existing.value.display_name);
            }
            existing.version
        }
        None => RecordVersion::ABSENT,
    };
    writes.put_if(&STACK_RECORDS, &stored_key, stored_version, &stored)?;
    bump_counter(snapshot, writes, &STACK_REVISIONS, &repository_key(repository))?;
    bump_counter(snapshot, writes, &STACK_OPERATION_GATES, &gate_key(repository, &record.id))
}

fn stage_import(
    writes: &mut WriteSet,
    stack_id: &str,
    import: Option<&StackImportRecord>,
) -> Result<()> {
    let key = RecordKey::new().text(stack_id);
    match import {
        Some(import) => {
            import.validated()?;
            writes.put(&STACK_GROUP_IMPORTS, &key, import)
        }
        None => {
            writes.delete(&STACK_GROUP_IMPORTS, &key)?;
            Ok(())
        }
    }
}

fn block_write(stack_id: &str) -> Error {
    Error::Stack {
        reason: StackRejection::IncompleteOperationsBlockWrite { stack_id: stack_id.to_owned() },
    }
}

fn stage_prune(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    repository_identity: &str,
    overlay: Option<&StackOperationRecord>,
) -> Result<usize> {
    let mut terminal: Vec<(RecordKey, i64, String)> = Vec::new();
    for (key, record) in operations_of(snapshot, repository_identity)? {
        let operation = match overlay {
            Some(overlay) if overlay.id == record.value.id => overlay,
            Some(_) | None => &record.value,
        };
        if operation.state.tag().is_terminal() {
            terminal.push((key, operation.updated_at_unix_ms, operation.id.as_str().to_owned()));
        }
    }
    if let Some(overlay) = overlay {
        let known = terminal.iter().any(|(_, _, id)| id == overlay.id.as_str());
        if !known && overlay.state.tag().is_terminal() {
            terminal.push((
                scoped_key(repository_identity, overlay.id.as_str()),
                overlay.updated_at_unix_ms,
                overlay.id.as_str().to_owned(),
            ));
        }
    }
    terminal.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let retained = bound(STACK_OPERATION_RETENTION_LIMIT)?;
    let mut pruned = 0;
    for (key, _, id) in terminal.into_iter().skip(retained) {
        if overlay.is_some_and(|overlay| overlay.id.as_str() == id) {
            continue;
        }
        writes.delete(&STACK_OPERATIONS, &key)?;
        writes.delete(&STACK_OPERATION_RESTORE_EDGES, &key)?;
        pruned += 1;
    }
    Ok(pruned)
}

fn stage_transition(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    id: &RecordId,
    repository_identity: &str,
    next_state: &StackOperationStateRecord,
    updated_at: i64,
) -> Result<StackOperationRecord> {
    next_state.validated()?;
    let key = scoped_key(repository_identity, id.as_str());
    let current =
        snapshot.get(&STACK_OPERATIONS, &key)?.ok_or_else(|| rejected(OPERATION_NOT_FOUND))?;
    let current_tag = current.value.state.tag();
    let next_tag = next_state.tag();
    let reopened_failure = current_tag == StoredStackOperationStateTag::Failed
        && matches!(
            next_tag,
            StoredStackOperationStateTag::Aborted | StoredStackOperationStateTag::Completed
        );
    if current_tag.is_terminal() && !reopened_failure {
        return Err(rejected(OPERATION_ALREADY_TERMINAL));
    }
    if !is_allowed_transition(current_tag, next_tag) {
        return Err(rejected(DISALLOWED_TRANSITION));
    }
    let mut record = current.value;
    record.state = next_state.clone();
    record.updated_at_unix_ms = updated_at;
    writes.put_if(&STACK_OPERATIONS, &key, current.version, &record)?;
    if next_tag.is_terminal() {
        stage_prune(snapshot, writes, repository_identity, Some(&record))?;
    }
    Ok(record)
}

fn open_operation(
    snapshot: &Snapshot,
    id: &RecordId,
    repository_identity: &str,
) -> Result<Record<StackOperationRecord>> {
    snapshot
        .get(&STACK_OPERATIONS, &scoped_key(repository_identity, id.as_str()))?
        .ok_or_else(|| rejected(OPERATION_NOT_FOUND))
}

fn excluded_by_operation(
    snapshot: &Snapshot,
    repository_identity: &str,
    operation_id: &str,
) -> Result<bool> {
    let operation =
        snapshot.get(&STACK_OPERATIONS, &scoped_key(repository_identity, operation_id))?;
    Ok(operation
        .is_some_and(|record| record.value.state.tag() != StoredStackOperationStateTag::Completed))
}

fn newest_first(left: &DroppedEntityChange, right: &DroppedEntityChange) -> std::cmp::Ordering {
    (right.recorded_at_unix_ms, right.id).cmp(&(left.recorded_at_unix_ms, left.id))
}

fn submission_action_matches(
    action: &StoredStackStepAction,
    branch_name: &str,
    binding: &StackProviderBindingDetails,
) -> bool {
    matches!(
        action,
        StoredStackStepAction::CreateChangeRequest {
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
                (ProviderKind::GitHub, StoredProviderKind::GitHub)
                    | (ProviderKind::GitLab, StoredProviderKind::GitLab)
                    | (ProviderKind::Forgejo, StoredProviderKind::Forgejo)
            )
    )
}

impl<'engine> StackGroup<'engine> {
    pub fn new(engine: &'engine Engine) -> Self {
        Self { engine }
    }

    pub fn stack_revision(&self, repository_identity: &str) -> Result<i64> {
        counter_value(
            &self.engine.snapshot()?,
            &STACK_REVISIONS,
            &repository_key(repository_identity),
        )
    }

    pub fn load_stack(&self, id: &str, repository_identity: &str) -> Result<Option<StackRecord>> {
        let record =
            self.engine.snapshot()?.get(&STACK_RECORDS, &scoped_key(repository_identity, id))?;
        Ok(record.map(|record| record.value))
    }

    pub fn load_stack_with_import(
        &self,
        id: &str,
        repository_identity: &str,
    ) -> Result<Option<StackWithImport>> {
        load_with_import(&self.engine.snapshot()?, id, repository_identity)
    }

    pub fn list_stacks_for_repository(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<StackRecord>> {
        let mut stacks = self
            .engine
            .snapshot()?
            .scan_values(&STACK_RECORDS, &repository_key(repository_identity))?;
        stacks.sort_by(|left, right| {
            (right.updated_at_unix_ms, &right.id).cmp(&(left.updated_at_unix_ms, &left.id))
        });
        if stacks.len() > bound(STACK_LIST_LIMIT)? {
            return Err(list_limit_exceeded(LIST_STACKS_OPERATION, STACK_TABLE, STACK_LIST_LIMIT));
        }
        Ok(stacks)
    }

    pub fn create_stack(
        &self,
        stack: &StackRecord,
        import: Option<&StackImportRecord>,
    ) -> Result<bool> {
        if matches!(stack.provenance, StackProvenanceRecord::Imported) != import.is_some() {
            return Err(rejected(if import.is_some() {
                IMPORTED_PROVENANCE_REQUIRED
            } else {
                NON_IMPORTED_PROVENANCE_REQUIRED
            }));
        }
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            if snapshot.get(&STACK_IDENTITIES, &RecordKey::new().text(&stack.id))?.is_some() {
                return Ok((writes, false));
            }
            stage_stack_upsert(snapshot, &mut writes, stack)?;
            if import.is_some() {
                stage_import(&mut writes, &stack.id, import)?;
            }
            Ok((writes, true))
        })
    }

    pub fn write_stack(&self, record: &StackRecord) -> Result<()> {
        if matches!(record.provenance, StackProvenanceRecord::Imported) {
            return Err(rejected(NON_IMPORTED_PROVENANCE_REQUIRED));
        }
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let operations = operations_of(snapshot, &record.repository_identity)?;
            if has_incomplete(&operations, &record.id, None) {
                return Err(block_write(&record.id));
            }
            stage_stack_upsert(snapshot, &mut writes, record)?;
            stage_import(&mut writes, &record.id, None)?;
            Ok((writes, ()))
        })
    }

    pub fn write_stack_at_revision(
        &self,
        record: &StackRecord,
        import: Option<&StackImportRecord>,
        expected_revision: i64,
    ) -> Result<()> {
        if matches!(record.provenance, StackProvenanceRecord::Imported) != import.is_some() {
            return Err(rejected(if import.is_some() {
                IMPORTED_PROVENANCE_REQUIRED
            } else {
                NON_IMPORTED_PROVENANCE_REQUIRED
            }));
        }
        self.engine.commit_optimistic(|snapshot| {
            let revision = counter_value(
                snapshot,
                &STACK_REVISIONS,
                &repository_key(&record.repository_identity),
            )?;
            if revision != expected_revision {
                return Err(Error::Stack {
                    reason: StackRejection::StackRecoveryPreviewStale {
                        stack_id: record.id.clone(),
                    },
                });
            }
            let operations = operations_of(snapshot, &record.repository_identity)?;
            if has_incomplete(&operations, &record.id, None) {
                return Err(block_write(&record.id));
            }
            let mut writes = WriteSet::new();
            stage_stack_upsert(snapshot, &mut writes, record)?;
            stage_import(&mut writes, &record.id, import)?;
            Ok((writes, ()))
        })
    }

    pub fn delete_stack(&self, id: &str, repository_identity: &str) -> Result<bool> {
        self.engine.commit_optimistic(|snapshot| {
            let operations = operations_of(snapshot, repository_identity)?;
            if has_incomplete(&operations, id, None) {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockDelete {
                        stack_id: id.to_owned(),
                    },
                });
            }
            let mut writes = WriteSet::new();
            let stored_key = scoped_key(repository_identity, id);
            let Some(existing) = snapshot.get(&STACK_RECORDS, &stored_key)? else {
                return Ok((writes, false));
            };
            writes.delete_if(&STACK_RECORDS, &stored_key, existing.version)?;
            writes.delete(&STACK_IDENTITIES, &RecordKey::new().text(id))?;
            writes.delete(&STACK_GROUP_IMPORTS, &RecordKey::new().text(id))?;
            for node in &existing.value.nodes {
                writes.delete(
                    &STACK_BRANCH_OWNERS,
                    &scoped_key(repository_identity, &node.branch_name),
                )?;
                writes.delete(
                    &STACK_PLAN_TITLES,
                    &scoped_key(repository_identity, &node.branch_name),
                )?;
            }
            bump_counter(
                snapshot,
                &mut writes,
                &STACK_REVISIONS,
                &repository_key(repository_identity),
            )?;
            bump_counter(
                snapshot,
                &mut writes,
                &STACK_OPERATION_GATES,
                &gate_key(repository_identity, id),
            )?;
            Ok((writes, true))
        })
    }

    pub fn record_submission_binding(
        &self,
        operation_id: &RecordId,
        repository_identity: &str,
        branch_name: &str,
        binding: &StackProviderBindingDetails,
        updated_at: i64,
    ) -> Result<()> {
        binding.validated()?;
        self.engine.commit_optimistic(|snapshot| {
            let operation = open_operation(snapshot, operation_id, repository_identity)
                .map_err(|_| rejected(SUBMISSION_BINDING_MISMATCH))?
                .value;
            let tag = operation.state.tag();
            let valid_step = operation.steps.iter().any(|step| {
                let valid_step_state = matches!(
                    (tag, step.state),
                    (StoredStackOperationStateTag::Running, StoredStackStepState::Dispatching)
                        | (StoredStackOperationStateTag::Failed, StoredStackStepState::Uncertain)
                );
                valid_step_state
                    && step.branch_name == branch_name
                    && submission_action_matches(&step.action, branch_name, binding)
            });
            let valid_state = matches!(
                tag,
                StoredStackOperationStateTag::Running | StoredStackOperationStateTag::Failed
            );
            if operation.kind != StoredStackOperationKind::Submit || !valid_state || !valid_step {
                return Err(rejected(SUBMISSION_BINDING_MISMATCH));
            }
            let mut stack = snapshot
                .get(&STACK_RECORDS, &scoped_key(repository_identity, &operation.stack_id))?
                .ok_or_else(|| rejected(SUBMISSION_BINDING_MISMATCH))?
                .value;
            let node = stack
                .nodes
                .iter_mut()
                .find(|node| node.branch_name == branch_name)
                .ok_or_else(|| rejected(SUBMISSION_BINDING_MISMATCH))?;
            if binding.source_repository_id.is_some()
                || binding.state != StoredProviderRequestState::Open
                || node.tip_oid != binding.last_seen_head_oid
                || node.provider_binding.as_ref().is_some_and(|current| current != binding)
            {
                return Err(rejected(SUBMISSION_BINDING_MISMATCH));
            }
            node.provider_binding = Some(binding.clone());
            stack.updated_at_unix_ms = updated_at;
            let mut writes = WriteSet::new();
            stage_stack_upsert(snapshot, &mut writes, &stack)?;
            Ok((writes, ()))
        })
    }

    pub fn begin_stack_operation(&self, record: &StackOperationRecord) -> Result<()> {
        record.validated()?;
        let repository = record.repository_identity.as_str();
        self.engine.commit_optimistic(|snapshot| {
            let key = scoped_key(repository, record.id.as_str());
            if snapshot.get(&STACK_OPERATIONS, &key)?.is_some() {
                return Err(rejected(OPERATION_EXISTS));
            }
            let mut writes = WriteSet::new();
            writes.put_if(&STACK_OPERATIONS, &key, RecordVersion::ABSENT, record)?;
            if record.kind == StoredStackOperationKind::Restack {
                let stack =
                    snapshot.get(&STACK_RECORDS, &scoped_key(repository, &record.stack_id))?;
                let edges: Vec<StackEdgeRecord> = match stack {
                    Some(stack) => stack.value.edges,
                    None => Vec::new(),
                };
                writes.put(&STACK_OPERATION_RESTORE_EDGES, &key, &edges)?;
            }
            bump_counter(
                snapshot,
                &mut writes,
                &STACK_OPERATION_GATES,
                &gate_key(repository, &record.stack_id),
            )?;
            stage_prune(snapshot, &mut writes, repository, Some(record))?;
            Ok((writes, ()))
        })
    }

    pub fn transition_stack_operation_state(
        &self,
        id: &RecordId,
        repository_identity: &str,
        next_state: &StackOperationStateRecord,
        updated_at: i64,
    ) -> Result<StackOperationRecord> {
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let record = stage_transition(
                snapshot,
                &mut writes,
                id,
                repository_identity,
                next_state,
                updated_at,
            )?;
            Ok((writes, record))
        })
    }

    pub fn complete_stack_restack(
        &self,
        completion: &StackRestackCompletion,
    ) -> Result<StackOperationRecord> {
        let imported = matches!(completion.stack.provenance, StackProvenanceRecord::Imported);
        if imported != completion.import.is_some() {
            return Err(rejected(COMPLETED_STACK_IMPORT_MISMATCH));
        }
        if completion.stack.repository_identity != completion.repository_identity {
            return Err(rejected(COMPLETED_STACK_OPERATION_MISMATCH));
        }
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let completed = stage_transition(
                snapshot,
                &mut writes,
                &completion.operation_id,
                &completion.repository_identity,
                &StackOperationStateRecord::Completed,
                completion.updated_at_unix_ms,
            )?;
            if completed.kind != StoredStackOperationKind::Restack
                || completed.stack_id != completion.stack.id
            {
                return Err(rejected(COMPLETED_STACK_OPERATION_MISMATCH));
            }
            let operations = operations_of(snapshot, &completion.repository_identity)?;
            if has_incomplete(&operations, &completion.stack.id, Some(&completion.operation_id)) {
                return Err(block_write(&completion.stack.id));
            }
            stage_stack_upsert(snapshot, &mut writes, &completion.stack)?;
            stage_import(&mut writes, &completion.stack.id, completion.import.as_ref())?;
            Ok((writes, completed))
        })
    }

    pub fn set_stack_operation_step_state(
        &self,
        operation_id: &RecordId,
        repository_identity: &str,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at: i64,
    ) -> Result<()> {
        self.engine.commit_optimistic(|snapshot| {
            let current = open_operation(snapshot, operation_id, repository_identity)?;
            let tag = current.value.state.tag();
            let rolled_back_failure = tag == StoredStackOperationStateTag::Failed
                && state == StoredStackStepState::RolledBack;
            if tag.is_terminal() && !rolled_back_failure {
                return Err(rejected(OPERATION_ALREADY_TERMINAL));
            }
            let mut record = current.value;
            let step = record
                .steps
                .iter_mut()
                .find(|step| step.ordinal == ordinal)
                .ok_or_else(|| rejected(STEP_NOT_FOUND))?;
            step.state = state;
            record.updated_at_unix_ms = updated_at;
            let mut writes = WriteSet::new();
            writes.put_if(
                &STACK_OPERATIONS,
                &scoped_key(repository_identity, operation_id.as_str()),
                current.version,
                &record,
            )?;
            Ok((writes, ()))
        })
    }

    pub fn append_stack_operation_steps(
        &self,
        operation_id: &RecordId,
        repository_identity: &str,
        steps: &[StackOperationStepRecord],
        updated_at: i64,
    ) -> Result<()> {
        validate_step_timestamp(updated_at)?;
        self.engine.commit_optimistic(|snapshot| {
            let current = open_operation(snapshot, operation_id, repository_identity)?;
            if current.value.state.tag().is_terminal() {
                return Err(rejected(OPERATION_ALREADY_TERMINAL));
            }
            validate_steps_from(current.value.kind, current.value.steps.len(), steps)?;
            let mut writes = WriteSet::new();
            if steps.is_empty() {
                return Ok((writes, ()));
            }
            let mut record = current.value;
            record.steps.extend(steps.iter().cloned());
            record.updated_at_unix_ms = updated_at;
            writes.put_if(
                &STACK_OPERATIONS,
                &scoped_key(repository_identity, operation_id.as_str()),
                current.version,
                &record,
            )?;
            Ok((writes, ()))
        })
    }

    pub fn find_stack_operation(
        &self,
        id: &RecordId,
        repository_identity: &str,
    ) -> Result<Option<StackOperationRecord>> {
        let record = self
            .engine
            .snapshot()?
            .get(&STACK_OPERATIONS, &scoped_key(repository_identity, id.as_str()))?;
        Ok(record.map(|record| record.value))
    }

    pub fn stack_operation_restore_edges(
        &self,
        operation_id: &RecordId,
        repository_identity: &str,
    ) -> Result<Vec<StackEdgeRecord>> {
        let edges = self.engine.snapshot()?.get(
            &STACK_OPERATION_RESTORE_EDGES,
            &scoped_key(repository_identity, operation_id.as_str()),
        )?;
        match edges {
            Some(edges) => Ok(edges.value),
            None => Ok(Vec::new()),
        }
    }

    pub fn list_incomplete_stack_operations(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<StackOperationRecord>> {
        self.list_operations(repository_identity, is_incomplete, false, LIST_INCOMPLETE_OPERATION)
    }

    pub fn list_recoverable_stack_operations(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<StackOperationRecord>> {
        self.list_operations(repository_identity, is_recoverable, true, LIST_RECOVERABLE_OPERATION)
    }

    fn list_operations(
        &self,
        repository_identity: &str,
        wanted: fn(StoredStackOperationStateTag) -> bool,
        stack_must_exist: bool,
        operation: &'static str,
    ) -> Result<Vec<StackOperationRecord>> {
        let snapshot = self.engine.snapshot()?;
        let mut records = Vec::new();
        for (_, record) in operations_of(&snapshot, repository_identity)? {
            if !wanted(record.value.state.tag()) {
                continue;
            }
            let stack_present = !stack_must_exist
                || snapshot
                    .get(&STACK_RECORDS, &scoped_key(repository_identity, &record.value.stack_id))?
                    .is_some();
            if stack_present {
                records.push(record.value);
            }
        }
        records.sort_by(|left, right| {
            (left.created_at_unix_ms, left.id.as_str())
                .cmp(&(right.created_at_unix_ms, right.id.as_str()))
        });
        if records.len() > bound(STACK_INCOMPLETE_OPERATION_LIST_LIMIT)? {
            return Err(list_limit_exceeded(
                operation,
                STACK_OPERATION_TABLE,
                STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
            ));
        }
        Ok(records)
    }

    pub fn stack_operation_in_flight(
        &self,
        stack_id: &str,
        repository_identity: &str,
    ) -> Result<Option<String>> {
        let snapshot = self.engine.snapshot()?;
        let newest = operation_values_of(&snapshot, repository_identity)?
            .into_iter()
            .filter(|record| record.stack_id == stack_id && is_incomplete(record.state.tag()))
            .max_by(|left, right| {
                (left.created_at_unix_ms, left.id.as_str())
                    .cmp(&(right.created_at_unix_ms, right.id.as_str()))
            });
        Ok(newest.map(|record| record.id.as_str().to_owned()))
    }

    pub fn import_stack(&self, stack: &StackRecord, import: &StackImportRecord) -> Result<()> {
        if !matches!(stack.provenance, StackProvenanceRecord::Imported) {
            return Err(rejected(IMPORTED_PROVENANCE_REQUIRED));
        }
        self.engine.commit_optimistic(|snapshot| {
            let operations = operations_of(snapshot, &stack.repository_identity)?;
            if has_incomplete(&operations, &stack.id, None) {
                return Err(block_write(&stack.id));
            }
            let mut writes = WriteSet::new();
            stage_stack_upsert(snapshot, &mut writes, stack)?;
            stage_import(&mut writes, &stack.id, Some(import))?;
            Ok((writes, ()))
        })
    }

    pub fn replace_stack_if_unchanged(
        &self,
        expected: &StackWithImport,
        replacement: &StackRecord,
    ) -> Result<()> {
        if replacement.id != expected.stack.id
            || replacement.repository_identity != expected.stack.repository_identity
            || replacement.provenance != expected.stack.provenance
        {
            return Err(rejected(REPLACEMENT_STACK_MISMATCH));
        }
        self.engine.commit_optimistic(|snapshot| {
            let current = load_with_import(
                snapshot,
                &expected.stack.id,
                &expected.stack.repository_identity,
            )?;
            if current.as_ref() != Some(expected) {
                return Err(Error::Stack {
                    reason: StackRejection::StackSubmissionPreviewStale {
                        stack_id: expected.stack.id.clone(),
                    },
                });
            }
            let operations = operations_of(snapshot, &replacement.repository_identity)?;
            if has_incomplete(&operations, &replacement.id, None) {
                return Err(block_write(&replacement.id));
            }
            let mut writes = WriteSet::new();
            stage_stack_upsert(snapshot, &mut writes, replacement)?;
            stage_import(&mut writes, &replacement.id, expected.import.as_ref())?;
            Ok((writes, ()))
        })
    }

    pub fn rename_stack(
        &self,
        stack_id: &str,
        repository_identity: &str,
        expected_display_name: Option<&str>,
        display_name: &str,
        updated_at: i64,
    ) -> Result<StackWithImport> {
        self.engine.commit_optimistic(|snapshot| {
            let mut current = load_with_import(snapshot, stack_id, repository_identity)?
                .ok_or_else(|| Error::RecordNotFound {
                    table: STACK_TABLE,
                    detail: format!("{RENAME_STACK_OPERATION}: {stack_id}"),
                })?;
            if current.stack.display_name.as_deref() != expected_display_name {
                return Err(Error::Stack {
                    reason: StackRejection::StackSyncStale { stack_id: stack_id.to_owned() },
                });
            }
            let operations = operations_of(snapshot, repository_identity)?;
            if has_incomplete(&operations, stack_id, None) {
                return Err(block_write(stack_id));
            }
            current.stack.display_name = Some(display_name.to_owned());
            current.stack.updated_at_unix_ms = updated_at;
            current.stack.validated()?;
            let mut writes = WriteSet::new();
            let mut overlay = BranchOwnerOverlay::new();
            stage_stack_upsert_overlaid(
                snapshot,
                &mut writes,
                &current.stack,
                &mut overlay,
                StackTitleWrite::Replace,
            )?;
            Ok((writes, current))
        })
    }

    pub fn apply_stack_import(&self, application: &StackImportApplication) -> Result<()> {
        let identity = application.repository_identity.as_str();
        let records: Vec<&StackRecord> = application
            .imported
            .iter()
            .map(|write| &write.stack)
            .chain(&application.rewritten)
            .collect();
        if application
            .imported
            .iter()
            .any(|write| !matches!(write.stack.provenance, StackProvenanceRecord::Imported))
        {
            return Err(rejected(IMPORTED_PROVENANCE_REQUIRED));
        }
        if records.iter().any(|record| record.repository_identity != identity) {
            return Err(rejected(IMPORT_REPOSITORY_MISMATCH));
        }
        self.engine.commit_optimistic(|snapshot| {
            let revision = counter_value(snapshot, &STACK_REVISIONS, &repository_key(identity))?;
            if revision != application.expected_revision {
                return Err(rejected(IMPORT_REVISION_CHANGED));
            }
            let operations = operations_of(snapshot, identity)?;
            if let Some(record) =
                records.iter().find(|record| has_incomplete(&operations, &record.id, None))
            {
                return Err(block_write(&record.id));
            }
            if let Some(stack_id) = application
                .removed_stack_ids
                .iter()
                .find(|stack_id| has_incomplete(&operations, stack_id, None))
            {
                return Err(Error::Stack {
                    reason: StackRejection::IncompleteOperationsBlockDelete {
                        stack_id: stack_id.clone(),
                    },
                });
            }
            let mut writes = WriteSet::new();
            let mut overlay = BranchOwnerOverlay::new();
            for stack_id in &application.removed_stack_ids {
                stage_removal(snapshot, &mut writes, &mut overlay, identity, stack_id)?;
            }
            for record in &records {
                let stored = snapshot.get(&STACK_RECORDS, &scoped_key(identity, &record.id))?;
                for node in stored.iter().flat_map(|stored| &stored.value.nodes) {
                    stage_branch_release(
                        snapshot,
                        &mut writes,
                        &mut overlay,
                        identity,
                        &node.branch_name,
                    )?;
                }
            }
            for write in &application.imported {
                stage_stack_upsert_overlaid(
                    snapshot,
                    &mut writes,
                    &write.stack,
                    &mut overlay,
                    StackTitleWrite::Preserve,
                )?;
                stage_import(&mut writes, &write.stack.id, Some(&write.import))?;
            }
            for record in &application.rewritten {
                stage_stack_upsert_overlaid(
                    snapshot,
                    &mut writes,
                    record,
                    &mut overlay,
                    StackTitleWrite::Preserve,
                )?;
                if !matches!(record.provenance, StackProvenanceRecord::Imported) {
                    stage_import(&mut writes, &record.id, None)?;
                }
            }
            Ok((writes, ()))
        })
    }

    pub fn resolve_uncertain_submission_step(
        &self,
        operation_id: &RecordId,
        repository_identity: &str,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at: i64,
    ) -> Result<StackOperationRecord> {
        validate_step_timestamp(updated_at)?;
        if !matches!(
            state,
            StoredStackStepState::Applied
                | StoredStackStepState::NotApplied
                | StoredStackStepState::Diverged
                | StoredStackStepState::Failed
        ) {
            return Err(rejected(DISALLOWED_TRANSITION));
        }
        self.engine.commit_optimistic(|snapshot| {
            let current = open_operation(snapshot, operation_id, repository_identity)?;
            let mut record = current.value;
            if record.kind != StoredStackOperationKind::Submit
                || record.state.tag() != StoredStackOperationStateTag::Failed
            {
                return Err(rejected(OPERATION_ALREADY_TERMINAL));
            }
            let step = record
                .steps
                .iter_mut()
                .find(|step| step.ordinal == ordinal)
                .ok_or_else(|| rejected(STEP_NOT_FOUND))?;
            let retarget =
                matches!(step.action, StoredStackStepAction::SubmissionRetargetBase { .. });
            let resolvable = retarget
                || matches!(
                    step.action,
                    StoredStackStepAction::LeasePush { .. }
                        | StoredStackStepAction::CreateChangeRequest { .. }
                );
            if !resolvable || (state == StoredStackStepState::Failed && !retarget) {
                return Err(rejected(DISALLOWED_TRANSITION));
            }
            if step.state == state {
                return Ok((WriteSet::new(), record));
            }
            if step.state != StoredStackStepState::Uncertain {
                return Err(rejected(DISALLOWED_TRANSITION));
            }
            step.state = state;
            record.state = StackOperationStateRecord::Failed {
                detail: format!("{STACK_SUBMISSION_RECOVERY_DETAIL_PREFIX}{}", state.as_str()),
            };
            record.updated_at_unix_ms = updated_at;
            let mut writes = WriteSet::new();
            writes.put_if(
                &STACK_OPERATIONS,
                &scoped_key(repository_identity, operation_id.as_str()),
                current.version,
                &record,
            )?;
            Ok((writes, record))
        })
    }

    pub fn list_stack_operation_ids_for_stack(
        &self,
        stack_id: &str,
        repository_identity: &str,
    ) -> Result<Vec<RecordId>> {
        let mut matching: Vec<StackOperationRecord> =
            operation_values_of(&self.engine.snapshot()?, repository_identity)?
                .into_iter()
                .filter(|record| record.stack_id == stack_id)
                .collect();
        matching.sort_by(|left, right| {
            (right.updated_at_unix_ms, right.id.as_str())
                .cmp(&(left.updated_at_unix_ms, left.id.as_str()))
        });
        Ok(matching
            .into_iter()
            .take(bound(STACK_OPERATION_FOR_STACK_LIST_LIMIT)?)
            .map(|record| record.id)
            .collect())
    }

    pub fn prune_stack_operation_retention(&self, repository_identity: &str) -> Result<usize> {
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let pruned = stage_prune(snapshot, &mut writes, repository_identity, None)?;
            Ok((writes, pruned))
        })
    }

    pub fn insert_dropped_entity_changes(&self, records: &[NewDroppedEntityChange]) -> Result<()> {
        for record in records {
            validate_dropped_change(record)?;
        }
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let sequence = snapshot.get(&STACK_DROPPED_CHANGE_SEQUENCE, &RecordKey::new())?;
            let (sequence_version, mut last_id) = match sequence {
                Some(sequence) => (sequence.version, sequence.value),
                None => (RecordVersion::ABSENT, NO_COUNT),
            };
            let mut staged = HashSet::new();
            for record in records {
                let key = dropped_change_key(record);
                if snapshot.get(&STACK_DROPPED_CHANGES, &key)?.is_some()
                    || !staged.insert(key.clone())
                {
                    continue;
                }
                last_id += 1;
                let change = DroppedEntityChange {
                    id: last_id,
                    repository_identity: record.repository_identity.clone(),
                    stack_id: record.stack_id.clone(),
                    operation_id: record.operation_id.clone(),
                    branch_name: record.branch_name.clone(),
                    entity_kind: record.entity_kind.clone(),
                    qualified_name: record.qualified_name.clone(),
                    file_path: record.file_path.clone(),
                    trunk_commit_oid: record.trunk_commit_oid.clone(),
                    resolved_commit_oid: record.resolved_commit_oid.clone(),
                    content_sha256: record.content_sha256.clone(),
                    dropped_text: record.dropped_text.clone(),
                    recorded_at_unix_ms: record.recorded_at_unix_ms,
                    reviewed_at_unix_ms: None,
                };
                writes.put_if(
                    &STACK_DROPPED_CHANGES,
                    &key,
                    RecordVersion::ABSENT,
                    &StoredDroppedChange { change, committed: false },
                )?;
            }
            if !staged.is_empty() {
                writes.put_if(
                    &STACK_DROPPED_CHANGE_SEQUENCE,
                    &RecordKey::new(),
                    sequence_version,
                    &last_id,
                )?;
            }
            Ok((writes, ()))
        })
    }

    pub fn commit_dropped_entity_changes(
        &self,
        repository_identity: &str,
        operation_id: &str,
    ) -> Result<()> {
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let mut entries = snapshot
                .scan_prefix(&STACK_DROPPED_CHANGES, &repository_key(repository_identity))?;
            let mut flipped = HashSet::new();
            for (key, record) in &mut entries {
                if !record.value.committed && record.value.change.operation_id == operation_id {
                    record.value.committed = true;
                    flipped.insert(key.clone());
                }
            }
            let mut stacks: Vec<String> = entries
                .iter()
                .filter(|(_, record)| record.value.committed)
                .map(|(_, record)| record.value.change.stack_id.clone())
                .collect();
            stacks.sort();
            stacks.dedup();
            let retained = bound(MAX_DROPPED_ENTITY_CHANGES_PER_STACK)?;
            for stack_id in stacks {
                let mut committed: Vec<&(RecordKey, Record<StoredDroppedChange>)> = entries
                    .iter()
                    .filter(|(_, record)| {
                        record.value.committed && record.value.change.stack_id == stack_id
                    })
                    .collect();
                committed.sort_by(|left, right| {
                    newest_first(&left.1.value.change, &right.1.value.change)
                });
                for (position, (key, record)) in committed.into_iter().enumerate() {
                    match (position < retained, flipped.contains(key)) {
                        (true, true) => writes.put_if(
                            &STACK_DROPPED_CHANGES,
                            key,
                            record.version,
                            &record.value,
                        )?,
                        (false, _) => {
                            writes.delete_if(&STACK_DROPPED_CHANGES, key, record.version)?
                        }
                        (true, false) => {}
                    }
                }
            }
            Ok((writes, ()))
        })
    }

    pub fn delete_pending_dropped_entity_changes(
        &self,
        repository_identity: &str,
        operation_id: &str,
        branch_name: Option<&str>,
    ) -> Result<()> {
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            for (key, record) in snapshot
                .scan_prefix(&STACK_DROPPED_CHANGES, &repository_key(repository_identity))?
            {
                let change = &record.value.change;
                let branch_matches = branch_name.is_none_or(|branch| change.branch_name == branch);
                if !record.value.committed && change.operation_id == operation_id && branch_matches
                {
                    writes.delete_if(&STACK_DROPPED_CHANGES, &key, record.version)?;
                }
            }
            Ok((writes, ()))
        })
    }

    pub fn list_dropped_entity_changes(
        &self,
        repository_identity: &str,
        stack_id: &str,
    ) -> Result<Vec<DroppedEntityChange>> {
        let snapshot = self.engine.snapshot()?;
        let mut changes = Vec::new();
        for (_, record) in snapshot
            .scan_prefix(&STACK_DROPPED_CHANGES, &scoped_key(repository_identity, stack_id))?
        {
            if record.value.committed
                && !excluded_by_operation(
                    &snapshot,
                    repository_identity,
                    &record.value.change.operation_id,
                )?
            {
                changes.push(record.value.change);
            }
        }
        changes.sort_by(newest_first);
        if changes.len() > bound(MAX_DROPPED_ENTITY_CHANGES_PER_STACK)? {
            return Err(list_limit_exceeded(
                LIST_DROPPED_OPERATION,
                DROPPED_ENTITY_CHANGE_TABLE,
                MAX_DROPPED_ENTITY_CHANGES_PER_STACK,
            ));
        }
        Ok(changes)
    }

    pub fn mark_dropped_entity_change_reviewed(
        &self,
        repository_identity: &str,
        stack_id: &str,
        id: i64,
        reviewed_at_unix_ms: i64,
    ) -> Result<bool> {
        self.engine.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            for (key, record) in snapshot
                .scan_prefix(&STACK_DROPPED_CHANGES, &scoped_key(repository_identity, stack_id))?
            {
                if record.value.change.id != id {
                    continue;
                }
                let reviewable = record.value.committed
                    && record.value.change.reviewed_at_unix_ms.is_none()
                    && !excluded_by_operation(
                        snapshot,
                        repository_identity,
                        &record.value.change.operation_id,
                    )?;
                if !reviewable {
                    return Ok((writes, false));
                }
                let mut reviewed = record.value;
                reviewed.change.reviewed_at_unix_ms = Some(reviewed_at_unix_ms);
                writes.put_if(&STACK_DROPPED_CHANGES, &key, record.version, &reviewed)?;
                return Ok((writes, true));
            }
            Ok((writes, false))
        })
    }
}

pub(crate) fn branches_by_repository_identity(
    snapshot: &Snapshot,
) -> Result<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>> {
    let mut index: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for (_, record) in snapshot.scan_prefix(&STACK_RECORDS, &RecordKey::new())? {
        index
            .entry(record.value.repository_identity)
            .or_default()
            .extend(record.value.nodes.into_iter().map(|node| node.branch_name));
    }
    Ok(index)
}
