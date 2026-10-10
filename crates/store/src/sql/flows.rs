use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowRecord, FlowSimulation, FlowSummary, FlowVersion,
};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::worker::SqlStore;

const FLOW_TABLE: &str = "flow_definitions";
const VERSION_TABLE: &str = "flow_versions";
const SIMULATION_TABLE: &str = "flow_simulations";
const EXECUTION_TABLE: &str = "flow_executions";
const EXECUTION_RUN_TABLE: &str = "flow_execution_agent_runs";
const LIST_OPERATION: &str = "flow_list";
const GET_OPERATION: &str = "flow_get";
const CREATE_OPERATION: &str = "flow_create";
const DRAFT_OPERATION: &str = "flow_draft_save";
const VERSION_OPERATION: &str = "flow_version_save";
const ARCHIVE_OPERATION: &str = "flow_archive";
const SIMULATION_OPERATION: &str = "flow_simulation_record";
const MAX_STORED_FLOWS: i64 = 1_000;
const MAX_RECORDED_SIMULATIONS: i64 = 100;
const MAX_STORED_JSON_BYTES: usize = 250_000;
const MAX_EXECUTION_JSON_BYTES: usize = 1_000_000;
pub const FLOW_EXECUTION_PAGE_SIZE: usize = 100;
const EXECUTION_CREATE_OPERATION: &str = "flow_execution_create";
const EXECUTION_GET_OPERATION: &str = "flow_execution_get";
const EXECUTION_LIST_OPERATION: &str = "flow_execution_list";
const EXECUTION_RECOVERY_LIST_OPERATION: &str = "flow_execution_recovery_list";
const EXECUTION_UPDATE_OPERATION: &str = "flow_execution_update";
const EXECUTION_INSERT_SQL: &str = "INSERT INTO flow_executions (id, flow_id, created_at_ms, revision, execution_json) VALUES (?, ?, ?, ?, ?)";
const EXECUTION_GET_SQL: &str = "SELECT execution_json FROM flow_executions WHERE id = ?";
const EXECUTION_LIST_SQL: &str = "SELECT execution_json FROM flow_executions WHERE flow_id = ? ORDER BY created_at_ms DESC, id DESC LIMIT ? OFFSET ?";
const EXECUTION_RECOVERY_LIST_SQL: &str = "SELECT execution_json FROM flow_executions ORDER BY created_at_ms DESC, id DESC LIMIT ? OFFSET ?";
const EXECUTION_UPDATE_SQL: &str =
    "UPDATE flow_executions SET revision = ?, execution_json = ? WHERE id = ? AND revision = ?";
const EXECUTION_RUN_INSERT_SQL: &str =
    "INSERT INTO flow_execution_agent_runs (run_id, execution_id) VALUES (?, ?)";
const EXECUTION_FOR_RUN_SQL: &str = "SELECT execution_json FROM flow_executions WHERE id = (SELECT execution_id FROM flow_execution_agent_runs WHERE run_id = ?)";

const LIST_SQL: &str =
    "SELECT id, name, archived, latest_version FROM flow_definitions ORDER BY name, id LIMIT ?";
const GET_SQL: &str =
    "SELECT id, name, archived, draft_json, latest_version FROM flow_definitions WHERE id = ?";
const VERSIONS_SQL: &str =
    "SELECT number, definition_json FROM flow_versions WHERE flow_id = ? ORDER BY number";
const SIMULATIONS_SQL: &str =
    "SELECT simulation_json FROM flow_simulations WHERE flow_id = ? ORDER BY id DESC LIMIT ?";
const COUNT_SQL: &str = "SELECT COUNT(*) AS value FROM flow_definitions";
const INSERT_SQL: &str = "INSERT INTO flow_definitions (id, name, draft_json) VALUES (?, ?, ?)";
const DRAFT_SQL: &str = "UPDATE flow_definitions SET name = ?, draft_json = ? WHERE id = ?";
const VERSION_SQL: &str =
    "INSERT INTO flow_versions (flow_id, number, definition_json) VALUES (?, ?, ?)";
const VERSION_NUMBER_SQL: &str = "UPDATE flow_definitions SET latest_version = ? WHERE id = ?";
const ARCHIVE_SQL: &str = "UPDATE flow_definitions SET archived = ? WHERE id = ?";
const SIMULATION_SQL: &str =
    "INSERT INTO flow_simulations (flow_id, simulation_json) VALUES (?, ?)";
const PRUNE_SIMULATIONS_SQL: &str = "DELETE FROM flow_simulations WHERE flow_id = ? AND id NOT IN (SELECT id FROM flow_simulations WHERE flow_id = ? ORDER BY id DESC LIMIT ?)";

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(QueryableByName)]
struct SummaryRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    archived: bool,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    latest_version: i32,
}

#[derive(QueryableByName)]
struct FlowRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    archived: bool,
    #[diesel(sql_type = Text)]
    draft_json: String,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    latest_version: i32,
}

#[derive(QueryableByName)]
struct VersionRow {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    number: i32,
    #[diesel(sql_type = Text)]
    definition_json: String,
}

#[derive(QueryableByName)]
struct SimulationRow {
    #[diesel(sql_type = Text)]
    simulation_json: String,
}

#[derive(QueryableByName)]
struct ExecutionRow {
    #[diesel(sql_type = Text)]
    execution_json: String,
}

fn execution_json(execution: &FlowExecution) -> Result<String> {
    let json = serde_json::to_string(execution).map_err(|_| rejected(FlowRejection::Size))?;
    if json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    Ok(json)
}

fn decode_execution(row: ExecutionRow) -> Result<FlowExecution> {
    if row.execution_json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    serde_json::from_str(&row.execution_json).map_err(|_| rejected(FlowRejection::Yaml))
}

pub fn create_flow_execution(
    connection: &mut SqliteConnection,
    execution: &FlowExecution,
) -> Result<FlowExecution> {
    let record = get_flow(connection, &execution.flow_id)?;
    if !record.versions.iter().any(|version| {
        version.number == execution.version && version.definition == execution.definition
    }) {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    let json = execution_json(execution)?;
    let revision =
        i64::try_from(execution.revision).map_err(|_| rejected(FlowRejection::SimulationLimit))?;
    sql_query(EXECUTION_INSERT_SQL)
        .bind::<Text, _>(&execution.id)
        .bind::<Text, _>(&execution.flow_id)
        .bind::<BigInt, _>(execution.created_at_ms)
        .bind::<BigInt, _>(revision)
        .bind::<Text, _>(&json)
        .execute(connection)
        .map_err(sql_err(EXECUTION_CREATE_OPERATION, EXECUTION_TABLE))?;
    Ok(execution.clone())
}

pub fn get_flow_execution(connection: &mut SqliteConnection, id: &str) -> Result<FlowExecution> {
    let row: ExecutionRow = sql_query(EXECUTION_GET_SQL)
        .bind::<Text, _>(id)
        .get_result(connection)
        .optional()
        .map_err(sql_err(EXECUTION_GET_OPERATION, EXECUTION_TABLE))?
        .ok_or_else(|| rejected(FlowRejection::ExecutionNotFound))?;
    let execution = decode_execution(row)?;
    if execution.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    Ok(execution)
}

pub fn get_flow_execution_for_run(
    connection: &mut SqliteConnection,
    run_id: &str,
) -> Result<Option<FlowExecution>> {
    shared_types::agent_runtime::AgentRunId::try_from(run_id.to_owned())?;
    let row: Option<ExecutionRow> = sql_query(EXECUTION_FOR_RUN_SQL)
        .bind::<Text, _>(run_id)
        .get_result(connection)
        .optional()
        .map_err(sql_err(EXECUTION_GET_OPERATION, EXECUTION_RUN_TABLE))?;
    row.map(decode_execution).transpose()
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
    get_flow(connection, flow_id)?;
    let offset = i64::try_from(offset).map_err(|_| rejected(FlowRejection::Size))?;
    let limit =
        i64::try_from(FLOW_EXECUTION_PAGE_SIZE).map_err(|_| rejected(FlowRejection::Size))?;
    let rows: Vec<ExecutionRow> = sql_query(EXECUTION_LIST_SQL)
        .bind::<Text, _>(flow_id)
        .bind::<BigInt, _>(limit)
        .bind::<BigInt, _>(offset)
        .load(connection)
        .map_err(sql_err(EXECUTION_LIST_OPERATION, EXECUTION_TABLE))?;
    rows.into_iter()
        .map(decode_execution)
        .map(|result| {
            let execution = result?;
            if execution.flow_id != flow_id {
                return Err(rejected(FlowRejection::Identity));
            }
            Ok(execution)
        })
        .collect()
}

pub fn list_running_flow_executions(
    connection: &mut SqliteConnection,
) -> Result<Vec<FlowExecution>> {
    let limit =
        i64::try_from(FLOW_EXECUTION_PAGE_SIZE).map_err(|_| rejected(FlowRejection::Size))?;
    let mut offset = 0_i64;
    let mut running = Vec::new();
    loop {
        let rows: Vec<ExecutionRow> = sql_query(EXECUTION_RECOVERY_LIST_SQL)
            .bind::<BigInt, _>(limit)
            .bind::<BigInt, _>(offset)
            .load(connection)
            .map_err(sql_err(EXECUTION_RECOVERY_LIST_OPERATION, EXECUTION_TABLE))?;
        let page_len = rows.len();
        for row in rows {
            let execution = decode_execution(row)?;
            if execution.state == shared_types::flow::FlowExecutionState::Running {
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
    let prior = get_flow_execution(connection, &execution.id)?;
    if prior.flow_id != execution.flow_id
        || prior.version != execution.version
        || prior.definition != execution.definition
        || prior.package != execution.package
        || prior.revision != expected_revision
        || execution.revision <= expected_revision
        || !execution.events.starts_with(&prior.events)
        || prior.nodes.len() != execution.nodes.len()
        || prior.nodes.iter().zip(&execution.nodes).any(|(before, after)| {
            before.node_id != after.node_id
                || !after.agent_run_ids.starts_with(&before.agent_run_ids)
                || !after.local_pull_request_ids.starts_with(&before.local_pull_request_ids)
        })
    {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    let json = execution_json(execution)?;
    let revision =
        i64::try_from(execution.revision).map_err(|_| rejected(FlowRejection::SimulationLimit))?;
    let expected =
        i64::try_from(expected_revision).map_err(|_| rejected(FlowRejection::SimulationLimit))?;
    write_transaction(connection, EXECUTION_UPDATE_OPERATION, EXECUTION_TABLE, |connection| {
        let changed = sql_query(EXECUTION_UPDATE_SQL)
            .bind::<BigInt, _>(revision)
            .bind::<Text, _>(&json)
            .bind::<Text, _>(&execution.id)
            .bind::<BigInt, _>(expected)
            .execute(connection)
            .map_err(sql_err(EXECUTION_UPDATE_OPERATION, EXECUTION_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        for (before, after) in prior.nodes.iter().zip(&execution.nodes) {
            for run_id in &after.agent_run_ids[before.agent_run_ids.len()..] {
                shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                sql_query(EXECUTION_RUN_INSERT_SQL)
                    .bind::<Text, _>(run_id)
                    .bind::<Text, _>(&execution.id)
                    .execute(connection)
                    .map_err(sql_err(EXECUTION_UPDATE_OPERATION, EXECUTION_RUN_TABLE))?;
            }
        }
        Ok(execution.clone())
    })
}

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn serialize<T: serde::Serialize>(value: &T) -> Result<String> {
    let json = serde_json::to_string(value).map_err(|_| rejected(FlowRejection::Size))?;
    if json.len() > MAX_STORED_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    Ok(json)
}

fn deserialize<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    if json.len() > MAX_STORED_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    serde_json::from_str(json).map_err(|_| rejected(FlowRejection::Yaml))
}

fn summary(row: SummaryRow) -> Result<FlowSummary> {
    Ok(FlowSummary {
        id: row.id,
        name: row.name,
        archived: row.archived,
        latest_version: u32::try_from(row.latest_version)
            .map_err(|_| rejected(FlowRejection::Version))?,
    })
}

fn row_summary(row: &FlowRow) -> Result<FlowSummary> {
    Ok(FlowSummary {
        id: row.id.clone(),
        name: row.name.clone(),
        archived: row.archived,
        latest_version: u32::try_from(row.latest_version)
            .map_err(|_| rejected(FlowRejection::Version))?,
    })
}

pub fn list_flows(connection: &mut SqliteConnection) -> Result<Vec<FlowSummary>> {
    let rows: Vec<SummaryRow> = sql_query(LIST_SQL)
        .bind::<BigInt, _>(MAX_STORED_FLOWS + 1)
        .load(connection)
        .map_err(sql_err(LIST_OPERATION, FLOW_TABLE))?;
    if i64::try_from(rows.len()).map_err(|_| rejected(FlowRejection::Size))? > MAX_STORED_FLOWS {
        return Err(rejected(FlowRejection::Size));
    }
    rows.into_iter().map(summary).collect()
}

pub fn get_flow(connection: &mut SqliteConnection, id: &str) -> Result<FlowRecord> {
    let row: FlowRow = sql_query(GET_SQL)
        .bind::<Text, _>(id)
        .get_result(connection)
        .optional()
        .map_err(sql_err(GET_OPERATION, FLOW_TABLE))?
        .ok_or_else(|| rejected(FlowRejection::NotFound))?;
    let summary = row_summary(&row)?;
    let draft: FlowDefinition = deserialize(&row.draft_json)?;
    if draft.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    let versions: Vec<VersionRow> = sql_query(VERSIONS_SQL)
        .bind::<Text, _>(id)
        .load(connection)
        .map_err(sql_err(GET_OPERATION, VERSION_TABLE))?;
    let versions = versions
        .into_iter()
        .map(|entry| {
            let number =
                u32::try_from(entry.number).map_err(|_| rejected(FlowRejection::Version))?;
            let definition: FlowDefinition = deserialize(&entry.definition_json)?;
            if definition.id != id {
                return Err(rejected(FlowRejection::Identity));
            }
            Ok(FlowVersion { number, definition })
        })
        .collect::<Result<Vec<_>>>()?;
    let simulations: Vec<SimulationRow> = sql_query(SIMULATIONS_SQL)
        .bind::<Text, _>(id)
        .bind::<BigInt, _>(MAX_RECORDED_SIMULATIONS)
        .load(connection)
        .map_err(sql_err(GET_OPERATION, SIMULATION_TABLE))?;
    let simulations = simulations
        .into_iter()
        .map(|entry| deserialize(&entry.simulation_json))
        .collect::<Result<Vec<_>>>()?;
    Ok(FlowRecord { summary, draft, versions, simulations })
}

pub fn create_flow(
    connection: &mut SqliteConnection,
    definition: &FlowDefinition,
) -> Result<FlowRecord> {
    let json = serialize(definition)?;
    write_transaction(connection, CREATE_OPERATION, FLOW_TABLE, |connection| {
        let count: CountRow = sql_query(COUNT_SQL)
            .get_result(connection)
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if count.value >= MAX_STORED_FLOWS {
            return Err(rejected(FlowRejection::Size));
        }
        let existing: Option<FlowRow> = sql_query(GET_SQL)
            .bind::<Text, _>(&definition.id)
            .get_result(connection)
            .optional()
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if existing.is_some() {
            return Err(rejected(FlowRejection::DuplicateId));
        }
        sql_query(INSERT_SQL)
            .bind::<Text, _>(&definition.id)
            .bind::<Text, _>(&definition.name)
            .bind::<Text, _>(&json)
            .execute(connection)
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        get_flow(connection, &definition.id)
    })
}

pub fn save_flow_draft(
    connection: &mut SqliteConnection,
    definition: &FlowDefinition,
) -> Result<FlowRecord> {
    let json = serialize(definition)?;
    write_transaction(connection, DRAFT_OPERATION, FLOW_TABLE, |connection| {
        get_flow(connection, &definition.id)?;
        let changed = sql_query(DRAFT_SQL)
            .bind::<Text, _>(&definition.name)
            .bind::<Text, _>(&json)
            .bind::<Text, _>(&definition.id)
            .execute(connection)
            .map_err(sql_err(DRAFT_OPERATION, FLOW_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::NotFound));
        }
        get_flow(connection, &definition.id)
    })
}

pub fn save_flow_version(
    connection: &mut SqliteConnection,
    id: &str,
    validate: fn(&FlowDefinition) -> Result<()>,
) -> Result<FlowVersion> {
    write_transaction(connection, VERSION_OPERATION, VERSION_TABLE, |connection| {
        let record = get_flow(connection, id)?;
        validate(&record.draft)?;
        let number = record
            .summary
            .latest_version
            .checked_add(1)
            .ok_or_else(|| rejected(FlowRejection::Version))?;
        let sql_number = i32::try_from(number).map_err(|_| rejected(FlowRejection::Version))?;
        let json = serialize(&record.draft)?;
        sql_query(VERSION_SQL)
            .bind::<Text, _>(id)
            .bind::<diesel::sql_types::Integer, _>(sql_number)
            .bind::<Text, _>(&json)
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, VERSION_TABLE))?;
        sql_query(VERSION_NUMBER_SQL)
            .bind::<diesel::sql_types::Integer, _>(sql_number)
            .bind::<Text, _>(id)
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, FLOW_TABLE))?;
        Ok(FlowVersion { number, definition: record.draft })
    })
}

pub fn set_flow_archived(
    connection: &mut SqliteConnection,
    id: &str,
    archived: bool,
) -> Result<FlowSummary> {
    let changed = sql_query(ARCHIVE_SQL)
        .bind::<diesel::sql_types::Bool, _>(archived)
        .bind::<Text, _>(id)
        .execute(connection)
        .map_err(sql_err(ARCHIVE_OPERATION, FLOW_TABLE))?;
    if changed != 1 {
        return Err(rejected(FlowRejection::NotFound));
    }
    Ok(get_flow(connection, id)?.summary)
}

pub fn record_flow_simulation(
    connection: &mut SqliteConnection,
    id: &str,
    simulation: &FlowSimulation,
) -> Result<FlowSimulation> {
    if simulation.definition.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    let json = serialize(simulation)?;
    write_transaction(connection, SIMULATION_OPERATION, SIMULATION_TABLE, |connection| {
        get_flow(connection, id)?;
        sql_query(SIMULATION_SQL)
            .bind::<Text, _>(id)
            .bind::<Text, _>(&json)
            .execute(connection)
            .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        sql_query(PRUNE_SIMULATIONS_SQL)
            .bind::<Text, _>(id)
            .bind::<Text, _>(id)
            .bind::<BigInt, _>(MAX_RECORDED_SIMULATIONS)
            .execute(connection)
            .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        Ok(simulation.clone())
    })
}

impl SqlStore {
    pub async fn create_flow_execution(&self, execution: FlowExecution) -> Result<FlowExecution> {
        self.call(move |connection| create_flow_execution(connection, &execution)).await
    }

    pub async fn get_flow_execution(&self, id: String) -> Result<FlowExecution> {
        self.call(move |connection| get_flow_execution(connection, &id)).await
    }

    pub async fn get_flow_execution_for_run(
        &self,
        run_id: String,
    ) -> Result<Option<FlowExecution>> {
        self.call(move |connection| get_flow_execution_for_run(connection, &run_id)).await
    }

    pub async fn list_flow_executions(&self, flow_id: String) -> Result<Vec<FlowExecution>> {
        self.call(move |connection| list_flow_executions(connection, &flow_id)).await
    }

    pub async fn list_flow_executions_page(
        &self,
        flow_id: String,
        offset: u64,
    ) -> Result<Vec<FlowExecution>> {
        self.call(move |connection| list_flow_executions_page(connection, &flow_id, offset)).await
    }

    pub async fn list_running_flow_executions(&self) -> Result<Vec<FlowExecution>> {
        self.call(list_running_flow_executions).await
    }

    pub async fn update_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
    ) -> Result<FlowExecution> {
        self.call(move |connection| {
            update_flow_execution(connection, &execution, expected_revision)
        })
        .await
    }

    pub async fn list_flows(&self) -> Result<Vec<FlowSummary>> {
        self.call(list_flows).await
    }

    pub async fn get_flow(&self, id: String) -> Result<FlowRecord> {
        self.call(move |connection| get_flow(connection, &id)).await
    }

    pub async fn create_flow(&self, definition: FlowDefinition) -> Result<FlowRecord> {
        self.call(move |connection| create_flow(connection, &definition)).await
    }

    pub async fn save_flow_draft(&self, definition: FlowDefinition) -> Result<FlowRecord> {
        self.call(move |connection| save_flow_draft(connection, &definition)).await
    }

    pub async fn save_flow_version(
        &self,
        id: String,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowVersion> {
        self.call(move |connection| save_flow_version(connection, &id, validate)).await
    }

    pub async fn set_flow_archived(&self, id: String, archived: bool) -> Result<FlowSummary> {
        self.call(move |connection| set_flow_archived(connection, &id, archived)).await
    }

    pub async fn record_flow_simulation(
        &self,
        id: String,
        simulation: FlowSimulation,
    ) -> Result<FlowSimulation> {
        self.call(move |connection| record_flow_simulation(connection, &id, &simulation)).await
    }
}
