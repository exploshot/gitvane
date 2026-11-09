// see NGG-374: SqlStore-backed StackOperationJournal for git-engine restack.
use std::future::Future;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::{
    NewDroppedEntityChange, StackId, StackOperation, StackOperationId, StackOperationState,
    StackOperationStep, StackStepState,
};

use crate::stack_convert::{
    STEP_ORDINAL_OUT_OF_RANGE, stack_operation_state_to_stored, stack_operation_step_to_stored,
    stack_operation_to_stored, stack_step_state_to_stored,
};

const NO_TOKIO_RUNTIME: &str = "stack operation journal requires an active tokio runtime";

pub struct SqlStackOperationJournal {
    store: Arc<store::SqlStore>,
    repository_identity: String,
}

impl SqlStackOperationJournal {
    pub fn new(store: Arc<store::SqlStore>, repository_identity: String) -> Self {
        Self { store, repository_identity }
    }

    fn parse_operation_id(operation_id: &StackOperationId) -> Result<store::RecordId> {
        store::RecordId::parse(operation_id.as_str())
    }
}

pub fn block_on<T, F>(future: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| Error::Ipc { detail: NO_TOKIO_RUNTIME.to_string() })?;
    tokio::task::block_in_place(|| handle.block_on(future))
}

impl git_engine::StackOperationJournal for SqlStackOperationJournal {
    fn record_dropped_entities(
        &mut self,
        stack_id: &StackId,
        operation_id: &StackOperationId,
        recorded_at_unix_ms: i64,
        entities: &[git_engine::RestackDroppedEntity],
    ) -> Result<()> {
        if entities.is_empty() {
            return Ok(());
        }
        let records = entities
            .iter()
            .map(|entry| NewDroppedEntityChange {
                repository_identity: self.repository_identity.clone(),
                stack_id: stack_id.as_str().to_string(),
                operation_id: operation_id.as_str().to_string(),
                branch_name: entry.branch_name.clone(),
                entity_kind: entry.entity.entity_kind.clone(),
                qualified_name: entry.entity.qualified_name.clone(),
                file_path: entry.entity.file_path.clone(),
                trunk_commit_oid: entry.trunk_commit_oid.clone(),
                resolved_commit_oid: entry.resolved_commit_oid.clone(),
                content_sha256: entry.entity.content_sha256.clone(),
                dropped_text: entry.entity.dropped_text.clone(),
                recorded_at_unix_ms,
            })
            .collect();
        block_on(self.store.insert_dropped_entity_changes(records))
    }

    fn commit_dropped_entities(&mut self, operation_id: &StackOperationId) -> Result<()> {
        block_on(self.store.commit_dropped_entity_changes_for_operation(
            self.repository_identity.clone(),
            operation_id.as_str().to_string(),
        ))
    }

    fn delete_dropped_entities(
        &mut self,
        operation_id: &StackOperationId,
        branch_name: Option<&str>,
    ) -> Result<()> {
        match branch_name {
            Some(branch_name) => block_on(self.store.delete_dropped_entity_changes_for_branch(
                self.repository_identity.clone(),
                operation_id.as_str().to_string(),
                branch_name.to_string(),
            )),
            None => block_on(self.store.delete_dropped_entity_changes_for_operation(
                self.repository_identity.clone(),
                operation_id.as_str().to_string(),
            )),
        }
    }

    fn load_resolution(&self, key: &git_engine::StackResolutionKey) -> Result<Option<String>> {
        store::load_stack_resolution(
            &self.store,
            &self.repository_identity,
            &key.ancestor_tree.to_string(),
            &key.ours_tree.to_string(),
            &key.theirs_tree.to_string(),
        )
    }

    fn record_resolution(
        &mut self,
        key: &git_engine::StackResolutionKey,
        tree: String,
    ) -> Result<()> {
        store::record_stack_resolution(
            &self.store,
            &self.repository_identity,
            &key.ancestor_tree.to_string(),
            &key.ours_tree.to_string(),
            &key.theirs_tree.to_string(),
            &tree,
        )
    }

    fn begin(&mut self, operation: &StackOperation) -> Result<()> {
        let record = stack_operation_to_stored(operation, self.repository_identity.clone())?;
        block_on(self.store.begin_stack_operation(record))
    }

    fn append_steps(
        &mut self,
        operation_id: &StackOperationId,
        steps: &[StackOperationStep],
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        let id = Self::parse_operation_id(operation_id)?;
        let mut records = Vec::with_capacity(steps.len());
        for step in steps {
            records.push(stack_operation_step_to_stored(step)?);
        }
        block_on(self.store.append_stack_operation_steps(
            id,
            self.repository_identity.clone(),
            records,
            updated_at_unix_ms,
        ))
    }

    fn set_step_state(
        &mut self,
        operation_id: &StackOperationId,
        ordinal: u32,
        state: StackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        let id = Self::parse_operation_id(operation_id)?;
        let ordinal = i32::try_from(ordinal)
            .map_err(|_| Error::Validation { reason: STEP_ORDINAL_OUT_OF_RANGE.to_string() })?;
        let stored_state = stack_step_state_to_stored(state);
        block_on(self.store.set_stack_operation_step_state(
            id,
            self.repository_identity.clone(),
            ordinal,
            stored_state,
            updated_at_unix_ms,
        ))
    }

    fn transition(
        &mut self,
        operation_id: &StackOperationId,
        state: &StackOperationState,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        let id = Self::parse_operation_id(operation_id)?;
        let stored_state = stack_operation_state_to_stored(state);
        block_on(self.store.transition_stack_operation_state(
            id,
            self.repository_identity.clone(),
            stored_state,
            updated_at_unix_ms,
        ))
        .map(|_| ())
    }
}
