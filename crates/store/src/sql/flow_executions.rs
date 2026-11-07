use diesel::prelude::*;
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowExecutionState, FlowVersion};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::flows::{get_flow, synchronize_remote_flow_version_in_transaction};
use crate::sql::schema::{flow_execution_agent_runs, flow_executions};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const EXECUTION_TABLE: &str = "flow_executions";
const EXECUTION_RUN_TABLE: &str = "flow_execution_agent_runs";
const EXECUTION_CREATE_OPERATION: &str = "flow_execution_create";
const EXECUTION_GET_OPERATION: &str = "flow_execution_get";
const EXECUTION_LIST_OPERATION: &str = "flow_execution_list";
const EXECUTION_RECOVERY_LIST_OPERATION: &str = "flow_execution_recovery_list";
const EXECUTION_UPDATE_OPERATION: &str = "flow_execution_update";
pub const MAX_EXECUTION_JSON_BYTES: usize = 1_000_000;
pub const FLOW_EXECUTION_PAGE_SIZE: usize = 16;

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = flow_executions)]
pub(crate) struct ExecutionRow {
    id: String,
    flow_id: String,
    created_at_ms: i64,
    revision: i64,
    execution_json: String,
}

#[derive(Insertable)]
#[diesel(table_name = flow_execution_agent_runs)]
struct ExecutionRunRow<'a> {
    run_id: &'a str,
    execution_id: &'a str,
}

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn execution_json(execution: &FlowExecution) -> Result<String> {
    let json = serde_json::to_string(execution).map_err(|_| rejected(FlowRejection::Size))?;
    if json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    Ok(json)
}

pub(crate) fn decode_execution(row: ExecutionRow) -> Result<FlowExecution> {
    if row.execution_json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    let execution: FlowExecution =
        serde_json::from_str(&row.execution_json).map_err(|_| rejected(FlowRejection::Yaml))?;
    if execution.id != row.id
        || execution.flow_id != row.flow_id
        || execution.created_at_ms != row.created_at_ms
        || i64::try_from(execution.revision)
            .map_err(|_| rejected(FlowRejection::SimulationLimit))?
            != row.revision
    {
        return Err(rejected(FlowRejection::Identity));
    }
    Ok(execution)
}

pub fn create_flow_execution(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
) -> Result<FlowExecution> {
    let record = get_flow(connection, &execution.flow_id)?;
    if record.summary.archived {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    if !record.versions.iter().any(|version| {
        version.number == execution.version && version.definition == execution.definition
    }) {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    let row = ExecutionRow {
        id: execution.id.clone(),
        flow_id: execution.flow_id.clone(),
        created_at_ms: execution.created_at_ms,
        revision: i64::try_from(execution.revision)
            .map_err(|_| rejected(FlowRejection::SimulationLimit))?,
        execution_json: execution_json(execution)?,
    };
    diesel::insert_into(flow_executions::table)
        .values(&row)
        .execute(connection)
        .map_err(sql_err(EXECUTION_CREATE_OPERATION, EXECUTION_TABLE))?;
    Ok(execution.clone())
}

pub fn get_flow_execution(connection: &mut SqliteConnection, id: &str) -> Result<FlowExecution> {
    let row = flow_executions::table
        .find(id)
        .select(ExecutionRow::as_select())
        .first(connection)
        .optional()
        .map_err(sql_err(EXECUTION_GET_OPERATION, EXECUTION_TABLE))?
        .ok_or_else(|| rejected(FlowRejection::ExecutionNotFound))?;
    decode_execution(row)
}

pub fn get_flow_execution_for_run(
    connection: &mut SqliteConnection,
    run_id: &str,
) -> Result<Option<FlowExecution>> {
    shared_types::agent_runtime::AgentRunId::try_from(run_id.to_owned())?;
    let execution_id: Option<String> = flow_execution_agent_runs::table
        .find(run_id)
        .select(flow_execution_agent_runs::execution_id)
        .first(connection)
        .optional()
        .map_err(sql_err(EXECUTION_GET_OPERATION, EXECUTION_RUN_TABLE))?;
    execution_id.map(|id| get_flow_execution(connection, &id)).transpose()
}

pub fn list_flow_executions(
    connection: &mut SqliteConnection,
    flow_id: &str,
) -> Result<Vec<FlowExecution>> {
    let mut executions = Vec::new();
    loop {
        let offset = u64::try_from(executions.len()).map_err(|_| rejected(FlowRejection::Size))?;
        let page = list_flow_executions_page(connection, flow_id, offset)?;
        let page_len = page.len();
        executions.extend(page);
        if page_len < FLOW_EXECUTION_PAGE_SIZE {
            return Ok(executions);
        }
    }
}

pub fn list_flow_executions_page(
    connection: &mut SqliteConnection,
    flow_id: &str,
    offset: u64,
) -> Result<Vec<FlowExecution>> {
    let offset = i64::try_from(offset).map_err(|_| rejected(FlowRejection::Size))?;
    let limit =
        i64::try_from(FLOW_EXECUTION_PAGE_SIZE).map_err(|_| rejected(FlowRejection::Size))?;
    let rows: Vec<ExecutionRow> = flow_executions::table
        .filter(flow_executions::flow_id.eq(flow_id))
        .order((flow_executions::created_at_ms.desc(), flow_executions::id.desc()))
        .limit(limit)
        .offset(offset)
        .select(ExecutionRow::as_select())
        .load(connection)
        .map_err(sql_err(EXECUTION_LIST_OPERATION, EXECUTION_TABLE))?;
    rows.into_iter().map(decode_execution).collect()
}

pub fn list_running_flow_executions(
    connection: &mut SqliteConnection,
) -> Result<Vec<FlowExecution>> {
    let limit =
        i64::try_from(FLOW_EXECUTION_PAGE_SIZE).map_err(|_| rejected(FlowRejection::Size))?;
    let mut offset = 0_i64;
    let mut running = Vec::new();
    loop {
        let rows: Vec<ExecutionRow> = flow_executions::table
            .order((flow_executions::created_at_ms.desc(), flow_executions::id.desc()))
            .limit(limit)
            .offset(offset)
            .select(ExecutionRow::as_select())
            .load(connection)
            .map_err(sql_err(EXECUTION_RECOVERY_LIST_OPERATION, EXECUTION_TABLE))?;
        let page_len = rows.len();
        for row in rows {
            let execution = decode_execution(row)?;
            if execution.state == FlowExecutionState::Running {
                running.push(execution);
            }
        }
        if page_len < FLOW_EXECUTION_PAGE_SIZE {
            return Ok(running);
        }
        let page_len = i64::try_from(page_len).map_err(|_| rejected(FlowRejection::Size))?;
        offset = offset.checked_add(page_len).ok_or_else(|| rejected(FlowRejection::Size))?;
    }
}

pub fn update_flow_execution(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    expected_revision: u64,
) -> Result<FlowExecution> {
    write_transaction(connection, EXECUTION_UPDATE_OPERATION, EXECUTION_TABLE, |connection| {
        update_flow_execution_in_transaction(connection, execution, expected_revision)
    })
}

pub(crate) fn update_flow_execution_in_transaction(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
    expected_revision: u64,
) -> Result<FlowExecution> {
    let prior = get_flow_execution(connection, &execution.id)?;
    if prior.flow_id != execution.flow_id
        || prior.created_at_ms != execution.created_at_ms
        || prior.version != execution.version
        || prior.definition != execution.definition
        || prior.package != execution.package
        || prior.multiplan_build_local_pr_id != execution.multiplan_build_local_pr_id
        || (!prior.plan.is_empty() && prior.plan != execution.plan)
        || prior.revision != expected_revision
        || execution.revision <= expected_revision
        || !execution.events.starts_with(&prior.events)
        || prior.nodes.len() != execution.nodes.len()
        || prior.nodes.iter().zip(&execution.nodes).any(|(before, after)| {
            before.node_id != after.node_id
                || !after.agent_run_ids.starts_with(&before.agent_run_ids)
                || !after.local_pull_request_ids.starts_with(&before.local_pull_request_ids)
                || !after.review_verdicts.starts_with(&before.review_verdicts)
                || !after.gate_results.starts_with(&before.gate_results)
        })
    {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    let json = execution_json(execution)?;
    let revision =
        i64::try_from(execution.revision).map_err(|_| rejected(FlowRejection::SimulationLimit))?;
    let expected =
        i64::try_from(expected_revision).map_err(|_| rejected(FlowRejection::SimulationLimit))?;
    let changed = diesel::update(
        flow_executions::table
            .filter(flow_executions::id.eq(&execution.id))
            .filter(flow_executions::revision.eq(expected)),
    )
    .set((flow_executions::revision.eq(revision), flow_executions::execution_json.eq(&json)))
    .execute(connection)
    .map_err(sql_err(EXECUTION_UPDATE_OPERATION, EXECUTION_TABLE))?;
    if changed != 1 {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    for (before, after) in prior.nodes.iter().zip(&execution.nodes) {
        for run_id in &after.agent_run_ids[before.agent_run_ids.len()..] {
            shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
            let link = ExecutionRunRow { run_id, execution_id: &execution.id };
            diesel::insert_into(flow_execution_agent_runs::table)
                .values(&link)
                .execute(connection)
                .map_err(sql_err(EXECUTION_UPDATE_OPERATION, EXECUTION_RUN_TABLE))?;
        }
    }
    Ok(execution.clone())
}

impl SqlStore {
    pub async fn admit_flow_execution(
        &self,
        execution: FlowExecution,
        synchronize: bool,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        self.write(payload_bytes_of(&(&execution, &synchronize))?, move |connection| {
            write_transaction(
                connection,
                EXECUTION_CREATE_OPERATION,
                EXECUTION_TABLE,
                |connection| {
                    if synchronize {
                        let version = FlowVersion {
                            number: execution.version,
                            definition: execution.definition.clone(),
                        };
                        synchronize_remote_flow_version_in_transaction(
                            connection, &version, validate,
                        )?;
                    }
                    let record = get_flow(connection, &execution.flow_id)?;
                    if record.summary.archived {
                        return Err(rejected(FlowRejection::Checkpoint));
                    }
                    create_flow_execution(connection, &execution)
                },
            )
        })
        .await
    }

    pub async fn create_flow_execution(&self, execution: FlowExecution) -> Result<FlowExecution> {
        self.write(payload_bytes_of(&execution)?, move |connection| {
            create_flow_execution(connection, &execution)
        })
        .await
    }

    pub async fn get_flow_execution(&self, id: String) -> Result<FlowExecution> {
        self.read(move |connection| get_flow_execution(connection, &id)).await
    }

    pub async fn get_flow_execution_for_run(
        &self,
        run_id: String,
    ) -> Result<Option<FlowExecution>> {
        self.read(move |connection| get_flow_execution_for_run(connection, &run_id)).await
    }

    pub async fn list_flow_executions(&self, flow_id: String) -> Result<Vec<FlowExecution>> {
        self.read(move |connection| list_flow_executions(connection, &flow_id)).await
    }

    pub async fn list_flow_executions_page(
        &self,
        flow_id: String,
        offset: u64,
    ) -> Result<Vec<FlowExecution>> {
        self.read(move |connection| list_flow_executions_page(connection, &flow_id, offset)).await
    }

    pub async fn list_running_flow_executions(&self) -> Result<Vec<FlowExecution>> {
        self.read(list_running_flow_executions).await
    }

    pub async fn update_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
    ) -> Result<FlowExecution> {
        self.write(payload_bytes_of(&(&execution, &expected_revision))?, move |connection| {
            update_flow_execution(connection, &execution, expected_revision)
        })
        .await
    }
}
