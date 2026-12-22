use shared_errors::{Error, FlowRejection, MultiplanRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowVersion, MultiplanFlowApproval,
};
use shared_types::multiplan::MultiplanPrStatus;

use crate::durable_engine::DurableEngine;
use crate::engine::{FLOW_EXECUTIONS_BY_MULTIPLAN_PR, RecordKey, Snapshot, WriteSet};
use crate::sql::flow_executions::{
    get_flow_execution, multiplan_executions, stage_create_execution, stage_new_execution,
    stage_update_execution,
};
use crate::sql::flows::stage_remote_flow_version;
use crate::sql::multiplan::{
    LoadedMultiplan, PrRow, StoredMultiplan, load_stored, stage_multiplan, status_from, status_text,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

struct MultiplanPrState {
    status: MultiplanPrStatus,
    content_hash: String,
    provider_backed: bool,
}

impl MultiplanPrState {
    fn status_after_flow(&self, status: MultiplanPrStatus) -> MultiplanPrStatus {
        if self.status == MultiplanPrStatus::Merged {
            MultiplanPrStatus::Merged
        } else if status == MultiplanPrStatus::Merged && self.provider_backed {
            MultiplanPrStatus::ReadyMerge
        } else {
            status
        }
    }
}

struct PlanState {
    loaded: LoadedMultiplan,
    current: StoredMultiplan,
    dirty: bool,
}

impl PlanState {
    fn load(snapshot: &Snapshot, multiplan_id: &str) -> Result<Self> {
        let loaded = load_stored(snapshot, multiplan_id)?
            .ok_or_else(|| rejected(MultiplanRejection::NotFound))?;
        Ok(Self { current: loaded.stored.clone(), loaded, dirty: false })
    }

    fn revision(&self) -> i64 {
        self.current.multiplan.revision
    }

    fn pr(&self, gate: &MultiplanFlowApproval) -> Result<&PrRow> {
        self.current
            .prs
            .iter()
            .find(|pr| pr.id == gate.pr_id)
            .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))
    }

    fn pr_state(&self, gate: &MultiplanFlowApproval) -> Result<MultiplanPrState> {
        let pr = self.pr(gate)?;
        Ok(MultiplanPrState {
            status: status_from(&pr.status)?,
            content_hash: pr.content_hash.clone(),
            provider_backed: pr.provider_account_id.is_some(),
        })
    }

    fn require_approval(&self, gate: &MultiplanFlowApproval, hash: &str) -> Result<()> {
        let approved = self
            .current
            .approvals
            .iter()
            .find(|approval| approval.pr_id == gate.pr_id)
            .map(|approval| approval.approved_content_hash.as_str());
        if hash != gate.approved_content_hash
            || approved != Some(gate.approved_content_hash.as_str())
        {
            return Err(rejected(MultiplanRejection::ApprovalRequired));
        }
        Ok(())
    }

    fn set_status(
        &mut self,
        gate: &MultiplanFlowApproval,
        status: MultiplanPrStatus,
        at_ms: i64,
    ) -> Result<()> {
        let next = self
            .current
            .multiplan
            .revision
            .checked_add(1)
            .ok_or_else(|| rejected(MultiplanRejection::StaleRevision))?;
        let pr = self
            .current
            .prs
            .iter_mut()
            .find(|pr| pr.id == gate.pr_id)
            .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
        pr.status = status_text(status).to_owned();
        pr.updated_at_ms = at_ms;
        self.current.multiplan.revision = next;
        self.current.multiplan.updated_at_ms = at_ms;
        self.dirty = true;
        Ok(())
    }

    fn stage(&self, writes: &mut WriteSet) -> Result<()> {
        if self.dirty {
            stage_multiplan(writes, Some(&self.loaded), &self.current)?;
        }
        Ok(())
    }
}

fn rejected(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

fn approval(execution: &FlowExecution) -> Result<&MultiplanFlowApproval> {
    execution
        .package
        .multiplan_approval
        .as_ref()
        .ok_or_else(|| rejected(MultiplanRejection::ApprovalRequired))
}

pub(crate) fn is_building(snapshot: &Snapshot, multiplan_id: &str, pr_id: &str) -> Result<bool> {
    snapshot.try_any_in_prefix(
        &FLOW_EXECUTIONS_BY_MULTIPLAN_PR,
        &RecordKey::new().text(multiplan_id).text(pr_id),
        |(_, id)| {
            Ok(matches!(
                get_flow_execution(snapshot, id)?.state,
                FlowExecutionState::Running
                    | FlowExecutionState::WaitingReview
                    | FlowExecutionState::WaitingGateRetry
            ))
        },
    )
}

fn require_latest(snapshot: &Snapshot, execution: &FlowExecution) -> Result<()> {
    let gate = approval(execution)?;
    let latest = multiplan_executions(snapshot, &gate.multiplan_id, &gate.pr_id)?;
    if !latest.first().is_some_and(|latest| latest.id == execution.id) {
        return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
    }
    Ok(())
}

fn reconcile_status(
    plan: &mut PlanState,
    execution: &FlowExecution,
    status: MultiplanPrStatus,
) -> Result<()> {
    let gate = approval(execution)?;
    let current = plan.pr_state(gate)?;
    if status == MultiplanPrStatus::InProgress {
        plan.require_approval(gate, &current.content_hash)?;
    }
    let target = if current.status != MultiplanPrStatus::Merged
        && current.content_hash != gate.approved_content_hash
        && status != MultiplanPrStatus::InProgress
    {
        MultiplanPrStatus::NotStarted
    } else {
        current.status_after_flow(status)
    };
    if current.status != target {
        plan.set_status(gate, target, execution.updated_at_ms)?;
    }
    Ok(())
}

pub(crate) fn require_merge_execution(
    snapshot: &Snapshot,
    multiplan_id: &str,
    execution_id: &str,
) -> Result<()> {
    let execution = get_flow_execution(snapshot, execution_id)?;
    require_latest(snapshot, &execution)?;
    let gate = approval(&execution)?;
    if gate.multiplan_id != multiplan_id {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    let plan = PlanState::load(snapshot, &gate.multiplan_id)?;
    let current = plan.pr_state(gate)?;
    plan.require_approval(gate, &current.content_hash)
}

pub(crate) fn set_latest_status(
    durable: &DurableEngine,
    execution_id: &str,
    status: MultiplanPrStatus,
    updated_at_ms: i64,
    require_current_approval: bool,
) -> Result<()> {
    durable.commit_optimistic(|snapshot| {
        let execution = get_flow_execution(snapshot, execution_id)?;
        require_latest(snapshot, &execution)?;
        let gate = approval(&execution)?;
        let mut plan = PlanState::load(snapshot, &gate.multiplan_id)?;
        let current = plan.pr_state(gate)?;
        if require_current_approval {
            plan.require_approval(gate, &current.content_hash)?;
        }
        let status = if current.provider_backed
            && current.status != MultiplanPrStatus::Merged
            && current.content_hash != gate.approved_content_hash
        {
            MultiplanPrStatus::NotStarted
        } else {
            current.status_after_flow(status)
        };
        if current.status != status {
            plan.set_status(gate, status, updated_at_ms)?;
        }
        let mut writes = WriteSet::new();
        plan.stage(&mut writes)?;
        Ok((writes, ()))
    })
}

fn stage_update_multiplan_execution(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    execution: &FlowExecution,
    expected_revision: u64,
    expected_multiplan_revision: Option<i64>,
    status: MultiplanPrStatus,
) -> Result<()> {
    let mut plan = PlanState::load(snapshot, &approval(execution)?.multiplan_id)?;
    if expected_multiplan_revision.is_some_and(|expected| plan.revision() != expected) {
        return Err(rejected(MultiplanRejection::StaleRevision));
    }
    require_latest(snapshot, execution)?;
    stage_update_execution(snapshot, writes, execution, expected_revision)?;
    reconcile_status(&mut plan, execution, status)?;
    plan.stage(writes)
}

fn stage_create_multiplan_execution(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    plan: &mut PlanState,
    mut execution: FlowExecution,
    expected_multiplan_revision: i64,
    synchronized: bool,
) -> Result<FlowExecution> {
    let gate = approval(&execution)?.clone();
    if plan.revision() != expected_multiplan_revision {
        return Err(rejected(MultiplanRejection::StaleRevision));
    }
    let current = plan.pr_state(&gate)?;
    plan.require_approval(&gate, &current.content_hash)?;
    if matches!(
        current.status,
        MultiplanPrStatus::InProgress | MultiplanPrStatus::ReadyMerge | MultiplanPrStatus::Merged
    ) {
        return Err(rejected(MultiplanRejection::BuildBlocked));
    }
    if let Some(latest) = multiplan_executions(snapshot, &gate.multiplan_id, &gate.pr_id)?.first() {
        let next = latest
            .created_at_ms
            .checked_add(1)
            .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
        execution.created_at_ms = execution.created_at_ms.max(next);
        execution.updated_at_ms = execution.updated_at_ms.max(execution.created_at_ms);
    }
    if synchronized {
        stage_new_execution(snapshot, writes, &execution)?;
    } else {
        stage_create_execution(snapshot, writes, &execution)?;
    }
    plan.set_status(&gate, MultiplanPrStatus::InProgress, execution.updated_at_ms)?;
    Ok(execution)
}

impl SqlStore {
    pub async fn has_multiplan_build(
        &self,
        multiplan_id: String,
        pr_id: String,
        content_hash: String,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            snapshot.try_any_in_prefix(
                &FLOW_EXECUTIONS_BY_MULTIPLAN_PR,
                &RecordKey::new().text(&multiplan_id).text(&pr_id),
                |(_, id)| {
                    let execution = get_flow_execution(&snapshot, id)?;
                    Ok(!matches!(
                        execution.state,
                        FlowExecutionState::Interrupted | FlowExecutionState::Unavailable
                    ) && execution
                        .package
                        .multiplan_approval
                        .as_ref()
                        .is_some_and(|gate| gate.approved_content_hash == content_hash))
                },
            )
        })
        .await
    }

    pub async fn is_multiplan_pr_building(
        &self,
        multiplan_id: String,
        pr_id: String,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.read(move || is_building(&durable.snapshot()?, &multiplan_id, &pr_id)).await
    }

    pub async fn list_multiplan_flow_executions(
        &self,
        multiplan_id: String,
        pr_id: String,
    ) -> Result<Vec<FlowExecution>> {
        let durable = self.durable_handle();
        self.read(move || multiplan_executions(&durable.snapshot()?, &multiplan_id, &pr_id)).await
    }

    pub async fn admit_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_multiplan_revision: i64,
        synchronize: bool,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&execution, &expected_multiplan_revision, &synchronize))?,
            move || {
                durable.commit_optimistic(|snapshot| {
                    let mut writes = WriteSet::new();
                    if synchronize {
                        let version = FlowVersion {
                            number: execution.version,
                            definition: execution.definition.clone(),
                        };
                        stage_remote_flow_version(snapshot, &mut writes, &version, validate)?;
                    }
                    let mut plan = PlanState::load(snapshot, &approval(&execution)?.multiplan_id)?;
                    let saved = stage_create_multiplan_execution(
                        snapshot,
                        &mut writes,
                        &mut plan,
                        execution.clone(),
                        expected_multiplan_revision,
                        synchronize,
                    )?;
                    if saved.state == FlowExecutionState::Unavailable {
                        reconcile_status(&mut plan, &saved, MultiplanPrStatus::NotStarted)?;
                    }
                    plan.stage(&mut writes)?;
                    Ok((writes, saved))
                })
            },
        )
        .await
    }

    pub async fn create_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_multiplan_revision: i64,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution, &expected_multiplan_revision))?, move || {
            durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                let mut plan = PlanState::load(snapshot, &approval(&execution)?.multiplan_id)?;
                let saved = stage_create_multiplan_execution(
                    snapshot,
                    &mut writes,
                    &mut plan,
                    execution.clone(),
                    expected_multiplan_revision,
                    false,
                )?;
                plan.stage(&mut writes)?;
                Ok((writes, saved))
            })
        })
        .await
    }

    pub async fn update_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        status: MultiplanPrStatus,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution, &expected_revision, &status))?, move || {
            durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                stage_update_multiplan_execution(
                    snapshot,
                    &mut writes,
                    &execution,
                    expected_revision,
                    None,
                    status,
                )?;
                Ok((writes, execution.clone()))
            })
        })
        .await
    }

    pub async fn retire_stale_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        expected_multiplan_revision: i64,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&execution, &expected_multiplan_revision, &expected_revision))?,
            move || {
                durable.commit_optimistic(|snapshot| {
                    let mut writes = WriteSet::new();
                    stage_update_multiplan_execution(
                        snapshot,
                        &mut writes,
                        &execution,
                        expected_revision,
                        Some(expected_multiplan_revision),
                        MultiplanPrStatus::NotStarted,
                    )?;
                    Ok((writes, execution.clone()))
                })
            },
        )
        .await
    }

    pub async fn reconcile_multiplan_flow_status(
        &self,
        execution: FlowExecution,
        status: MultiplanPrStatus,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution, &status))?, move || {
            durable.commit_optimistic(|snapshot| {
                require_latest(snapshot, &execution)?;
                let current = get_flow_execution(snapshot, &execution.id)?;
                if current.revision != execution.revision {
                    return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
                }
                let mut plan = PlanState::load(snapshot, &approval(&execution)?.multiplan_id)?;
                reconcile_status(&mut plan, &execution, status)?;
                let mut writes = WriteSet::new();
                plan.stage(&mut writes)?;
                Ok((writes, ()))
            })
        })
        .await
    }

    pub async fn set_multiplan_merged_from_artifact(
        &self,
        execution_id: String,
        updated_at_ms: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution_id, &updated_at_ms))?, move || {
            set_latest_status(
                &durable,
                &execution_id,
                MultiplanPrStatus::Merged,
                updated_at_ms,
                false,
            )
        })
        .await
    }
}
