use diesel::prelude::*;
use shared_errors::{Error, FlowRejection, MultiplanRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowVersion, MultiplanFlowApproval,
};
use shared_types::multiplan::MultiplanPrStatus;

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::flow_executions::{
    ExecutionRow, FLOW_EXECUTION_PAGE_SIZE, create_flow_execution, decode_execution,
    get_flow_execution, update_flow_execution_in_transaction,
};
use crate::sql::flows::synchronize_remote_flow_version_in_transaction;
use crate::sql::multiplan::{status_from, status_text};
use crate::sql::schema::{flow_executions, multiplan, multiplan_approval, multiplan_pr};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const OPERATION: &str = "multiplan_flow_execution";
const TABLE: &str = "multiplan_pr";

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

fn multiplan_executions(
    connection: &mut SqliteConnection,
    multiplan_id: &str,
    pr_id: &str,
) -> Result<Vec<FlowExecution>> {
    let limit = i64::try_from(FLOW_EXECUTION_PAGE_SIZE)
        .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
    let mut offset = 0_i64;
    let mut executions = Vec::new();
    loop {
        let rows = flow_executions::table
            .order((flow_executions::created_at_ms.desc(), flow_executions::id.desc()))
            .limit(limit)
            .offset(offset)
            .select(ExecutionRow::as_select())
            .load::<ExecutionRow>(connection)
            .map_err(sql_err(OPERATION, TABLE))?;
        let count = rows.len();
        for row in rows {
            let execution = decode_execution(row)?;
            if execution
                .package
                .multiplan_approval
                .as_ref()
                .is_some_and(|gate| gate.multiplan_id == multiplan_id && gate.pr_id == pr_id)
            {
                executions.push(execution);
            }
        }
        if count < FLOW_EXECUTION_PAGE_SIZE {
            return Ok(executions);
        }
        offset = offset
            .checked_add(limit)
            .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
    }
}

fn require_latest(connection: &mut SqliteConnection, execution: &FlowExecution) -> Result<()> {
    let gate = approval(execution)?;
    let latest = multiplan_executions(connection, &gate.multiplan_id, &gate.pr_id)?;
    if !latest.first().is_some_and(|latest| latest.id == execution.id) {
        return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
    }
    Ok(())
}

fn revision(connection: &mut SqliteConnection, gate: &MultiplanFlowApproval) -> Result<i64> {
    multiplan::table
        .find(&gate.multiplan_id)
        .select(multiplan::revision)
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?
        .ok_or_else(|| rejected(MultiplanRejection::NotFound))
}

fn pr_state(
    connection: &mut SqliteConnection,
    gate: &MultiplanFlowApproval,
) -> Result<MultiplanPrState> {
    let (status, content_hash, provider_backed): (String, String, bool) = multiplan_pr::table
        .find(&gate.pr_id)
        .filter(multiplan_pr::multiplan_id.eq(&gate.multiplan_id))
        .select((
            multiplan_pr::status,
            multiplan_pr::content_hash,
            multiplan_pr::provider_account_id.is_not_null(),
        ))
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    Ok(MultiplanPrState { status: status_from(&status)?, content_hash, provider_backed })
}

fn require_approval(
    connection: &mut SqliteConnection,
    gate: &MultiplanFlowApproval,
    hash: &str,
) -> Result<()> {
    let approved: Option<String> = multiplan_approval::table
        .find(&gate.pr_id)
        .select(multiplan_approval::approved_content_hash)
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?;
    if hash != gate.approved_content_hash
        || approved.as_deref() != Some(gate.approved_content_hash.as_str())
    {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    Ok(())
}

fn set_status(
    connection: &mut SqliteConnection,
    gate: &MultiplanFlowApproval,
    status: MultiplanPrStatus,
    at_ms: i64,
) -> Result<()> {
    let current_revision = revision(connection, gate)?;
    let next = current_revision
        .checked_add(1)
        .ok_or_else(|| rejected(MultiplanRejection::StaleRevision))?;
    let changed = diesel::update(
        multiplan_pr::table
            .find(&gate.pr_id)
            .filter(multiplan_pr::multiplan_id.eq(&gate.multiplan_id)),
    )
    .set((multiplan_pr::status.eq(status_text(status)), multiplan_pr::updated_at_ms.eq(at_ms)))
    .execute(connection)
    .map_err(sql_err(OPERATION, TABLE))?;
    if changed != 1 {
        return Err(rejected(MultiplanRejection::PullRequestNotFound));
    }
    let changed = diesel::update(
        multiplan::table.find(&gate.multiplan_id).filter(multiplan::revision.eq(current_revision)),
    )
    .set((multiplan::revision.eq(next), multiplan::updated_at_ms.eq(at_ms)))
    .execute(connection)
    .map_err(sql_err(OPERATION, TABLE))?;
    if changed != 1 {
        return Err(rejected(MultiplanRejection::StaleRevision));
    }
    Ok(())
}

fn reconcile_status(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    status: MultiplanPrStatus,
) -> Result<()> {
    let gate = approval(execution)?;
    let current = pr_state(connection, gate)?;
    if status == MultiplanPrStatus::InProgress {
        require_approval(connection, gate, &current.content_hash)?;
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
        set_status(connection, gate, target, execution.updated_at_ms)?;
    }
    Ok(())
}

pub(crate) fn require_merge_execution(
    connection: &mut SqliteConnection,
    multiplan_id: &str,
    execution_id: &str,
) -> Result<()> {
    let execution = get_flow_execution(connection, execution_id)?;
    require_latest(connection, &execution)?;
    let gate = approval(&execution)?;
    if gate.multiplan_id != multiplan_id {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    let current = pr_state(connection, gate)?;
    require_approval(connection, gate, &current.content_hash)
}

pub(crate) fn set_latest_status(
    connection: &mut SqliteConnection,
    execution_id: &str,
    status: MultiplanPrStatus,
    updated_at_ms: i64,
    require_current_approval: bool,
) -> Result<()> {
    let execution = get_flow_execution(connection, execution_id)?;
    require_latest(connection, &execution)?;
    let gate = approval(&execution)?;
    let current = pr_state(connection, gate)?;
    if require_current_approval {
        require_approval(connection, gate, &current.content_hash)?;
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
        set_status(connection, gate, status, updated_at_ms)?;
    }
    Ok(())
}

fn update_multiplan_execution(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    expected_revision: u64,
    expected_multiplan_revision: Option<i64>,
    status: MultiplanPrStatus,
) -> Result<FlowExecution> {
    write_transaction(connection, OPERATION, TABLE, |connection| {
        if let Some(expected) = expected_multiplan_revision
            && revision(connection, approval(execution)?)? != expected
        {
            return Err(rejected(MultiplanRejection::StaleRevision));
        }
        require_latest(connection, execution)?;
        let saved = update_flow_execution_in_transaction(connection, execution, expected_revision)?;
        reconcile_status(connection, execution, status)?;
        Ok(saved)
    })
}

fn create_multiplan_execution_in_transaction(
    connection: &mut SqliteConnection,
    mut execution: FlowExecution,
    expected_multiplan_revision: i64,
) -> Result<FlowExecution> {
    let gate = approval(&execution)?.clone();
    if revision(connection, &gate)? != expected_multiplan_revision {
        return Err(rejected(MultiplanRejection::StaleRevision));
    }
    let current = pr_state(connection, &gate)?;
    require_approval(connection, &gate, &current.content_hash)?;
    if matches!(
        current.status,
        MultiplanPrStatus::InProgress | MultiplanPrStatus::ReadyMerge | MultiplanPrStatus::Merged
    ) {
        return Err(rejected(MultiplanRejection::BuildBlocked));
    }
    if let Some(latest) = multiplan_executions(connection, &gate.multiplan_id, &gate.pr_id)?.first()
    {
        let next = latest
            .created_at_ms
            .checked_add(1)
            .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
        execution.created_at_ms = execution.created_at_ms.max(next);
        execution.updated_at_ms = execution.updated_at_ms.max(execution.created_at_ms);
    }
    let saved = create_flow_execution(connection, &execution)?;
    set_status(connection, &gate, MultiplanPrStatus::InProgress, execution.updated_at_ms)?;
    Ok(saved)
}

impl SqlStore {
    pub async fn list_multiplan_flow_executions(
        &self,
        multiplan_id: String,
        pr_id: String,
    ) -> Result<Vec<FlowExecution>> {
        self.read(move |connection| multiplan_executions(connection, &multiplan_id, &pr_id)).await
    }

    pub async fn admit_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_multiplan_revision: i64,
        synchronize: bool,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_multiplan_revision, &synchronize))?,
            move |connection| {
                write_transaction(connection, OPERATION, TABLE, |connection| {
                    if synchronize {
                        let version = FlowVersion {
                            number: execution.version,
                            definition: execution.definition.clone(),
                        };
                        synchronize_remote_flow_version_in_transaction(
                            connection, &version, validate,
                        )?;
                    }
                    let saved = create_multiplan_execution_in_transaction(
                        connection,
                        execution,
                        expected_multiplan_revision,
                    )?;
                    if saved.state == FlowExecutionState::Unavailable {
                        reconcile_status(connection, &saved, MultiplanPrStatus::NotStarted)?;
                    }
                    Ok(saved)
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
        self.write(
            payload_bytes_of(&(&execution, &expected_multiplan_revision))?,
            move |connection| {
                write_transaction(connection, OPERATION, TABLE, |connection| {
                    create_multiplan_execution_in_transaction(
                        connection,
                        execution,
                        expected_multiplan_revision,
                    )
                })
            },
        )
        .await
    }

    pub async fn update_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        status: MultiplanPrStatus,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_revision, &status))?,
            move |connection| {
                update_multiplan_execution(connection, &execution, expected_revision, None, status)
            },
        )
        .await
    }

    pub async fn retire_stale_multiplan_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        expected_multiplan_revision: i64,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_multiplan_revision, &expected_revision))?,
            move |connection| {
                update_multiplan_execution(
                    connection,
                    &execution,
                    expected_revision,
                    Some(expected_multiplan_revision),
                    MultiplanPrStatus::NotStarted,
                )
            },
        )
        .await
    }

    pub async fn reconcile_multiplan_flow_status(
        &self,
        execution: FlowExecution,
        status: MultiplanPrStatus,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&execution, &status))?, move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                require_latest(connection, &execution)?;
                let current = get_flow_execution(connection, &execution.id)?;
                if current.revision != execution.revision {
                    return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
                }
                reconcile_status(connection, &execution, status)
            })
        })
        .await
    }

    pub async fn set_multiplan_merged_from_artifact(
        &self,
        execution_id: String,
        updated_at_ms: i64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&execution_id, &updated_at_ms))?, move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                set_latest_status(
                    connection,
                    &execution_id,
                    MultiplanPrStatus::Merged,
                    updated_at_ms,
                    false,
                )
            })
        })
        .await
    }
}
