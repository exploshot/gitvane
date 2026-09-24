// see NGG-374: SqlStore-backed StackOperationJournal for git-engine restack.
use std::future::Future;
use std::sync::Arc;

use git2::Oid;
use git_engine::{StackOperationJournal, StackResolutionKey};
use shared_errors::{Error, Result};
use shared_types::{
    StackOperation, StackOperationId, StackOperationState, StackOperationStep, StackStepState,
};

use crate::stack_convert::{
    stack_operation_state_to_stored, stack_operation_step_to_stored, stack_operation_to_stored,
    stack_step_state_to_stored, STEP_ORDINAL_OUT_OF_RANGE,
};

const NO_TOKIO_RUNTIME: &str = "stack operation journal requires an active tokio runtime";
const INVALID_RECORDED_TREE: &str = "recorded stack resolution has invalid tree oid";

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

pub(crate) fn block_on<T, F>(future: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| Error::Ipc { detail: NO_TOKIO_RUNTIME.to_string() })?;
    handle.block_on(future)
}

impl StackOperationJournal for SqlStackOperationJournal {
    fn load_resolution(&self, key: &StackResolutionKey) -> Result<Option<Oid>> {
        let recorded = block_on(self.store.load_stack_resolution(
            self.repository_identity.clone(),
            key.ancestor_tree.to_string(),
            key.ours_tree.to_string(),
            key.theirs_tree.to_string(),
        ))?;
        recorded
            .map(|oid| {
                Oid::from_str(&oid).map_err(|error| Error::Validation {
                    reason: format!("{INVALID_RECORDED_TREE}: {error}"),
                })
            })
            .transpose()
    }

    fn record_resolution(&mut self, key: &StackResolutionKey, tree: Oid) -> Result<()> {
        block_on(self.store.record_stack_resolution(
            self.repository_identity.clone(),
            key.ancestor_tree.to_string(),
            key.ours_tree.to_string(),
            key.theirs_tree.to_string(),
            tree.to_string(),
        ))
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
