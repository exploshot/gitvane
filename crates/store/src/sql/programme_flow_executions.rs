use diesel::prelude::*;
use shared_errors::{Error, FlowRejection, ProgrammeRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowVersion, ProgrammeFlowApproval,
};
use shared_types::programme::ProgrammePrStatus;

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::flow_executions::{
    ExecutionRow, FLOW_EXECUTION_PAGE_SIZE, create_flow_execution, decode_execution,
    get_flow_execution, update_flow_execution_in_transaction,
};
use crate::sql::flows::synchronize_remote_flow_version_in_transaction;
use crate::sql::programme::{status_from, status_text};
use crate::sql::schema::{flow_executions, programme, programme_approval, programme_pr};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const OPERATION: &str = "programme_flow_execution";
const TABLE: &str = "programme_pr";

struct ProgrammePrState {
    status: ProgrammePrStatus,
    content_hash: String,
    provider_backed: bool,
}

impl ProgrammePrState {
    fn status_after_flow(&self, status: ProgrammePrStatus) -> ProgrammePrStatus {
        if self.status == ProgrammePrStatus::Merged {
            ProgrammePrStatus::Merged
        } else if status == ProgrammePrStatus::Merged && self.provider_backed {
            ProgrammePrStatus::ReadyMerge
        } else {
            status
        }
    }
}

fn rejected(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn approval(execution: &FlowExecution) -> Result<&ProgrammeFlowApproval> {
    execution
        .package
        .programme_approval
        .as_ref()
        .ok_or_else(|| rejected(ProgrammeRejection::ApprovalRequired))
}

fn programme_executions(
    connection: &mut SqliteConnection,
    programme_id: &str,
    pr_id: &str,
) -> Result<Vec<FlowExecution>> {
    let limit = i64::try_from(FLOW_EXECUTION_PAGE_SIZE)
        .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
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
                .programme_approval
                .as_ref()
                .is_some_and(|gate| gate.programme_id == programme_id && gate.pr_id == pr_id)
            {
                executions.push(execution);
            }
        }
        if count < FLOW_EXECUTION_PAGE_SIZE {
            return Ok(executions);
        }
        offset = offset
            .checked_add(limit)
            .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
    }
}

fn require_latest(connection: &mut SqliteConnection, execution: &FlowExecution) -> Result<()> {
    let gate = approval(execution)?;
    let latest = programme_executions(connection, &gate.programme_id, &gate.pr_id)?;
    if !latest.first().is_some_and(|latest| latest.id == execution.id) {
        return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
    }
    Ok(())
}

fn revision(connection: &mut SqliteConnection, gate: &ProgrammeFlowApproval) -> Result<i64> {
    programme::table
        .find(&gate.programme_id)
        .select(programme::revision)
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?
        .ok_or_else(|| rejected(ProgrammeRejection::NotFound))
}

fn pr_state(
    connection: &mut SqliteConnection,
    gate: &ProgrammeFlowApproval,
) -> Result<ProgrammePrState> {
    let (status, content_hash, provider_backed): (String, String, bool) = programme_pr::table
        .find(&gate.pr_id)
        .filter(programme_pr::programme_id.eq(&gate.programme_id))
        .select((
            programme_pr::status,
            programme_pr::content_hash,
            programme_pr::provider_account_id.is_not_null(),
        ))
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?
        .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    Ok(ProgrammePrState { status: status_from(&status)?, content_hash, provider_backed })
}

fn require_approval(
    connection: &mut SqliteConnection,
    gate: &ProgrammeFlowApproval,
    hash: &str,
) -> Result<()> {
    let approved: Option<String> = programme_approval::table
        .find(&gate.pr_id)
        .select(programme_approval::approved_content_hash)
        .first(connection)
        .optional()
        .map_err(sql_err(OPERATION, TABLE))?;
    if hash != gate.approved_content_hash
        || approved.as_deref() != Some(gate.approved_content_hash.as_str())
    {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    Ok(())
}

fn set_status(
    connection: &mut SqliteConnection,
    gate: &ProgrammeFlowApproval,
    status: ProgrammePrStatus,
    at_ms: i64,
) -> Result<()> {
    let current_revision = revision(connection, gate)?;
    let next = current_revision
        .checked_add(1)
        .ok_or_else(|| rejected(ProgrammeRejection::StaleRevision))?;
    let changed = diesel::update(
        programme_pr::table
            .find(&gate.pr_id)
            .filter(programme_pr::programme_id.eq(&gate.programme_id)),
    )
    .set((programme_pr::status.eq(status_text(status)), programme_pr::updated_at_ms.eq(at_ms)))
    .execute(connection)
    .map_err(sql_err(OPERATION, TABLE))?;
    if changed != 1 {
        return Err(rejected(ProgrammeRejection::PullRequestNotFound));
    }
    let changed = diesel::update(
        programme::table.find(&gate.programme_id).filter(programme::revision.eq(current_revision)),
    )
    .set((programme::revision.eq(next), programme::updated_at_ms.eq(at_ms)))
    .execute(connection)
    .map_err(sql_err(OPERATION, TABLE))?;
    if changed != 1 {
        return Err(rejected(ProgrammeRejection::StaleRevision));
    }
    Ok(())
}

fn reconcile_status(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    status: ProgrammePrStatus,
) -> Result<()> {
    let gate = approval(execution)?;
    let current = pr_state(connection, gate)?;
    if status == ProgrammePrStatus::InProgress {
        require_approval(connection, gate, &current.content_hash)?;
    }
    let target = if current.status != ProgrammePrStatus::Merged
        && current.content_hash != gate.approved_content_hash
        && status != ProgrammePrStatus::InProgress
    {
        ProgrammePrStatus::NotStarted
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
    programme_id: &str,
    execution_id: &str,
) -> Result<()> {
    let execution = get_flow_execution(connection, execution_id)?;
    require_latest(connection, &execution)?;
    let gate = approval(&execution)?;
    if gate.programme_id != programme_id {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    let current = pr_state(connection, gate)?;
    require_approval(connection, gate, &current.content_hash)
}

pub(crate) fn set_latest_status(
    connection: &mut SqliteConnection,
    execution_id: &str,
    status: ProgrammePrStatus,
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
        && current.status != ProgrammePrStatus::Merged
        && current.content_hash != gate.approved_content_hash
    {
        ProgrammePrStatus::NotStarted
    } else {
        current.status_after_flow(status)
    };
    if current.status != status {
        set_status(connection, gate, status, updated_at_ms)?;
    }
    Ok(())
}

fn update_programme_execution(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    expected_revision: u64,
    expected_programme_revision: Option<i64>,
    status: ProgrammePrStatus,
) -> Result<FlowExecution> {
    write_transaction(connection, OPERATION, TABLE, |connection| {
        if let Some(expected) = expected_programme_revision
            && revision(connection, approval(execution)?)? != expected
        {
            return Err(rejected(ProgrammeRejection::StaleRevision));
        }
        require_latest(connection, execution)?;
        let saved = update_flow_execution_in_transaction(connection, execution, expected_revision)?;
        reconcile_status(connection, execution, status)?;
        Ok(saved)
    })
}

fn create_programme_execution_in_transaction(
    connection: &mut SqliteConnection,
    mut execution: FlowExecution,
    expected_programme_revision: i64,
) -> Result<FlowExecution> {
    let gate = approval(&execution)?.clone();
    if revision(connection, &gate)? != expected_programme_revision {
        return Err(rejected(ProgrammeRejection::StaleRevision));
    }
    let current = pr_state(connection, &gate)?;
    require_approval(connection, &gate, &current.content_hash)?;
    if matches!(
        current.status,
        ProgrammePrStatus::InProgress | ProgrammePrStatus::ReadyMerge | ProgrammePrStatus::Merged
    ) {
        return Err(rejected(ProgrammeRejection::BuildBlocked));
    }
    if let Some(latest) = programme_executions(connection, &gate.programme_id, &gate.pr_id)?.first()
    {
        let next = latest
            .created_at_ms
            .checked_add(1)
            .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
        execution.created_at_ms = execution.created_at_ms.max(next);
        execution.updated_at_ms = execution.updated_at_ms.max(execution.created_at_ms);
    }
    let saved = create_flow_execution(connection, &execution)?;
    set_status(connection, &gate, ProgrammePrStatus::InProgress, execution.updated_at_ms)?;
    Ok(saved)
}

impl SqlStore {
    pub async fn list_programme_flow_executions(
        &self,
        programme_id: String,
        pr_id: String,
    ) -> Result<Vec<FlowExecution>> {
        self.read(move |connection| programme_executions(connection, &programme_id, &pr_id)).await
    }

    pub async fn admit_programme_flow_execution(
        &self,
        execution: FlowExecution,
        expected_programme_revision: i64,
        synchronize: bool,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_programme_revision, &synchronize))?,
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
                    let saved = create_programme_execution_in_transaction(
                        connection,
                        execution,
                        expected_programme_revision,
                    )?;
                    if saved.state == FlowExecutionState::Unavailable {
                        reconcile_status(connection, &saved, ProgrammePrStatus::NotStarted)?;
                    }
                    Ok(saved)
                })
            },
        )
        .await
    }

    pub async fn create_programme_flow_execution(
        &self,
        execution: FlowExecution,
        expected_programme_revision: i64,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_programme_revision))?,
            move |connection| {
                write_transaction(connection, OPERATION, TABLE, |connection| {
                    create_programme_execution_in_transaction(
                        connection,
                        execution,
                        expected_programme_revision,
                    )
                })
            },
        )
        .await
    }

    pub async fn update_programme_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        status: ProgrammePrStatus,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_revision, &status))?,
            move |connection| {
                update_programme_execution(connection, &execution, expected_revision, None, status)
            },
        )
        .await
    }

    pub async fn retire_stale_programme_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
        expected_programme_revision: i64,
    ) -> Result<FlowExecution> {
        self.write(
            payload_bytes_of(&(&execution, &expected_programme_revision, &expected_revision))?,
            move |connection| {
                update_programme_execution(
                    connection,
                    &execution,
                    expected_revision,
                    Some(expected_programme_revision),
                    ProgrammePrStatus::NotStarted,
                )
            },
        )
        .await
    }

    pub async fn reconcile_programme_flow_status(
        &self,
        execution: FlowExecution,
        status: ProgrammePrStatus,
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

    pub async fn set_programme_merged_from_artifact(
        &self,
        execution_id: String,
        updated_at_ms: i64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&execution_id, &updated_at_ms))?, move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                set_latest_status(
                    connection,
                    &execution_id,
                    ProgrammePrStatus::Merged,
                    updated_at_ms,
                    false,
                )
            })
        })
        .await
    }
}
