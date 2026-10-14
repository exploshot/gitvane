use diesel::dsl::count_star;
use diesel::expression::AsExpression;
use diesel::prelude::*;
use diesel::serialize::{IsNull, Output, ToSql};
use diesel::sql_types::Integer;
use diesel::sqlite::Sqlite;
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowRecord, FlowSimulation, FlowSummary, FlowVersion,
};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::schema::{
    flow_definitions, flow_execution_agent_runs, flow_executions, flow_simulations, flow_versions,
};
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
const ARCHIVED_FALSE: i32 = 0;
const ARCHIVED_TRUE: i32 = 1;
const MAX_STORED_FLOWS_PROBE: i64 = MAX_STORED_FLOWS + 1;

#[derive(AsExpression, Debug)]
#[diesel(sql_type = Integer)]
struct SqliteI64(i64);

impl ToSql<Integer, Sqlite> for SqliteI64 {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> diesel::serialize::Result {
        out.set_value(self.0);
        Ok(IsNull::No)
    }
}

#[derive(Queryable)]
struct SummaryRow {
    id: String,
    name: String,
    archived: bool,
    latest_version: i32,
}

#[derive(Queryable)]
struct FlowRow {
    id: String,
    name: String,
    archived: bool,
    draft_json: String,
    latest_version: i32,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_versions)]
struct VersionRow {
    number: i32,
    definition_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_simulations)]
struct SimulationRow {
    simulation_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_executions)]
struct ExecutionRow {
    execution_json: String,
}

#[derive(Insertable)]
#[diesel(table_name = flow_executions)]
struct NewExecution<'a> {
    id: &'a str,
    flow_id: &'a str,
    created_at_ms: i64,
    revision: SqliteI64,
    execution_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = flow_definitions)]
struct NewFlow<'a> {
    id: &'a str,
    name: &'a str,
    draft_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = flow_versions)]
struct NewVersion<'a> {
    flow_id: &'a str,
    number: i32,
    definition_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = flow_simulations)]
struct NewSimulation<'a> {
    flow_id: &'a str,
    simulation_json: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = flow_execution_agent_runs)]
struct NewExecutionRun<'a> {
    run_id: &'a str,
    execution_id: &'a str,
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
    diesel::insert_into(flow_executions::table)
        .values(NewExecution {
            id: &execution.id,
            flow_id: &execution.flow_id,
            created_at_ms: execution.created_at_ms,
            revision: SqliteI64(revision),
            execution_json: &json,
        })
        .execute(connection)
        .map_err(sql_err(EXECUTION_CREATE_OPERATION, EXECUTION_TABLE))?;
    Ok(execution.clone())
}

pub fn get_flow_execution(connection: &mut SqliteConnection, id: &str) -> Result<FlowExecution> {
    let row: ExecutionRow = flow_executions::table
        .filter(flow_executions::id.eq(id))
        .select(ExecutionRow::as_select())
        .first(connection)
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
    let row: Option<ExecutionRow> = flow_execution_agent_runs::table
        .inner_join(flow_executions::table)
        .filter(flow_execution_agent_runs::run_id.eq(run_id))
        .select(ExecutionRow::as_select())
        .first(connection)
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
    let rows: Vec<ExecutionRow> = flow_executions::table
        .filter(flow_executions::flow_id.eq(flow_id))
        .order((flow_executions::created_at_ms.desc(), flow_executions::id.desc()))
        .limit(limit)
        .offset(offset)
        .select(ExecutionRow::as_select())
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
        let changed = diesel::update(flow_executions::table)
            .filter(flow_executions::id.eq(&execution.id))
            .filter(flow_executions::revision.eq(SqliteI64(expected)))
            .set((
                flow_executions::revision.eq(SqliteI64(revision)),
                flow_executions::execution_json.eq(&json),
            ))
            .execute(connection)
            .map_err(sql_err(EXECUTION_UPDATE_OPERATION, EXECUTION_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        for (before, after) in prior.nodes.iter().zip(&execution.nodes) {
            for run_id in &after.agent_run_ids[before.agent_run_ids.len()..] {
                shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                diesel::insert_into(flow_execution_agent_runs::table)
                    .values(NewExecutionRun { run_id, execution_id: &execution.id })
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
    let rows: Vec<SummaryRow> = flow_definitions::table
        .order((flow_definitions::name, flow_definitions::id))
        .limit(MAX_STORED_FLOWS_PROBE)
        .select((
            flow_definitions::id,
            flow_definitions::name,
            flow_definitions::archived.ne(ARCHIVED_FALSE),
            flow_definitions::latest_version,
        ))
        .load(connection)
        .map_err(sql_err(LIST_OPERATION, FLOW_TABLE))?;
    if i64::try_from(rows.len()).map_err(|_| rejected(FlowRejection::Size))? > MAX_STORED_FLOWS {
        return Err(rejected(FlowRejection::Size));
    }
    rows.into_iter().map(summary).collect()
}

pub fn get_flow(connection: &mut SqliteConnection, id: &str) -> Result<FlowRecord> {
    let row: FlowRow = flow_definitions::table
        .filter(flow_definitions::id.eq(id))
        .select((
            flow_definitions::id,
            flow_definitions::name,
            flow_definitions::archived.ne(ARCHIVED_FALSE),
            flow_definitions::draft_json,
            flow_definitions::latest_version,
        ))
        .first(connection)
        .optional()
        .map_err(sql_err(GET_OPERATION, FLOW_TABLE))?
        .ok_or_else(|| rejected(FlowRejection::NotFound))?;
    let summary = row_summary(&row)?;
    let draft: FlowDefinition = deserialize(&row.draft_json)?;
    if draft.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    let versions: Vec<VersionRow> = flow_versions::table
        .filter(flow_versions::flow_id.eq(id))
        .order(flow_versions::number)
        .select(VersionRow::as_select())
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
    let simulations: Vec<SimulationRow> = flow_simulations::table
        .filter(flow_simulations::flow_id.eq(id))
        .order(flow_simulations::id.desc())
        .limit(MAX_RECORDED_SIMULATIONS)
        .select(SimulationRow::as_select())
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
        let count: i64 = flow_definitions::table
            .select(count_star())
            .get_result(connection)
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if count >= MAX_STORED_FLOWS {
            return Err(rejected(FlowRejection::Size));
        }
        let existing: Option<FlowRow> = flow_definitions::table
            .filter(flow_definitions::id.eq(&definition.id))
            .select((
                flow_definitions::id,
                flow_definitions::name,
                flow_definitions::archived.ne(ARCHIVED_FALSE),
                flow_definitions::draft_json,
                flow_definitions::latest_version,
            ))
            .first(connection)
            .optional()
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if existing.is_some() {
            return Err(rejected(FlowRejection::DuplicateId));
        }
        diesel::insert_into(flow_definitions::table)
            .values(NewFlow { id: &definition.id, name: &definition.name, draft_json: &json })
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
        let changed =
            diesel::update(flow_definitions::table.filter(flow_definitions::id.eq(&definition.id)))
                .set((
                    flow_definitions::name.eq(&definition.name),
                    flow_definitions::draft_json.eq(&json),
                ))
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
        diesel::insert_into(flow_versions::table)
            .values(NewVersion { flow_id: id, number: sql_number, definition_json: &json })
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, VERSION_TABLE))?;
        diesel::update(flow_definitions::table.filter(flow_definitions::id.eq(id)))
            .set(flow_definitions::latest_version.eq(sql_number))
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
    let archived_value = if archived { ARCHIVED_TRUE } else { ARCHIVED_FALSE };
    let changed = diesel::update(flow_definitions::table.filter(flow_definitions::id.eq(id)))
        .set(flow_definitions::archived.eq(archived_value))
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
        diesel::insert_into(flow_simulations::table)
            .values(NewSimulation { flow_id: id, simulation_json: &json })
            .execute(connection)
            .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        let retained = diesel::alias!(crate::sql::schema::flow_simulations as retained);
        let retained_ids = retained
            .filter(retained.field(flow_simulations::flow_id).eq(id))
            .order(retained.field(flow_simulations::id).desc())
            .limit(MAX_RECORDED_SIMULATIONS)
            .select(retained.field(flow_simulations::id));
        diesel::delete(flow_simulations::table)
            .filter(flow_simulations::flow_id.eq(id))
            .filter(flow_simulations::id.ne_all(retained_ids))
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
