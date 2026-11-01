use diesel::dsl::count_star;
use diesel::prelude::*;
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowRecord, FlowSimulation, FlowSummary, FlowVersion};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::schema::{flow_definitions, flow_simulations, flow_versions};
use crate::sql::worker::SqlStore;

const FLOW_TABLE: &str = "flow_definitions";
const VERSION_TABLE: &str = "flow_versions";
const SIMULATION_TABLE: &str = "flow_simulations";
const LIST_OPERATION: &str = "flow_list";
const GET_OPERATION: &str = "flow_get";
const CREATE_OPERATION: &str = "flow_create";
const DRAFT_OPERATION: &str = "flow_draft_save";
const VERSION_OPERATION: &str = "flow_version_save";
const REMOTE_VERSION_OPERATION: &str = "flow_remote_version_save";
const ARCHIVE_OPERATION: &str = "flow_archive";
const SIMULATION_OPERATION: &str = "flow_simulation_record";
const MAX_STORED_FLOWS: i64 = 1_000;
const MAX_RECORDED_SIMULATIONS: i64 = 100;
const MAX_STORED_JSON_BYTES: usize = 250_000;
const ARCHIVED_FALSE: i32 = 0;
const ARCHIVED_TRUE: i32 = 1;
const MAX_STORED_FLOWS_PROBE: i64 = MAX_STORED_FLOWS + 1;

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
    flow_id: String,
    number: i32,
    definition_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_simulations)]
struct SimulationRow {
    id: Option<i64>,
    flow_id: String,
    simulation_json: String,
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
            if definition.id != id || entry.flow_id != id {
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
        .map(|entry| {
            if entry.flow_id != id || entry.id.is_none() {
                return Err(rejected(FlowRejection::Identity));
            }
            deserialize(&entry.simulation_json)
        })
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
        let changed = diesel::update(flow_definitions::table.filter(flow_definitions::id.eq(id)))
            .set(flow_definitions::latest_version.eq(sql_number))
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, FLOW_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::NotFound));
        }
        Ok(FlowVersion { number, definition: record.draft })
    })
}

pub fn synchronize_remote_flow_version(
    connection: &mut SqliteConnection,
    version: &FlowVersion,
    validate: fn(&FlowDefinition) -> Result<()>,
) -> Result<()> {
    write_transaction(connection, REMOTE_VERSION_OPERATION, VERSION_TABLE, |connection| {
        synchronize_remote_flow_version_in_transaction(connection, version, validate)
    })
}

pub(crate) fn synchronize_remote_flow_version_in_transaction(
    connection: &mut SqliteConnection,
    version: &FlowVersion,
    validate: fn(&FlowDefinition) -> Result<()>,
) -> Result<()> {
    validate(&version.definition)?;
    if version.number == 0 {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    let id = &version.definition.id;
    let sql_number = i32::try_from(version.number).map_err(|_| rejected(FlowRejection::Version))?;
    let json = serialize(&version.definition)?;
    let existing = match get_flow(connection, id) {
        Ok(record) => Some(record),
        Err(Error::Flow { reason: FlowRejection::NotFound }) => None,
        Err(error) => return Err(error),
    };
    if let Some(record) = &existing {
        if record.summary.archived {
            return Err(rejected(FlowRejection::Checkpoint));
        }
        if let Some(saved) = record.versions.iter().find(|saved| saved.number == version.number) {
            if saved.definition != version.definition {
                return Err(rejected(FlowRejection::ExecutionChanged));
            }
            return Ok(());
        }
    } else {
        let count: i64 = flow_definitions::table
            .select(count_star())
            .get_result(connection)
            .map_err(sql_err(REMOTE_VERSION_OPERATION, FLOW_TABLE))?;
        if count >= MAX_STORED_FLOWS {
            return Err(rejected(FlowRejection::Size));
        }
        diesel::insert_into(flow_definitions::table)
            .values(NewFlow { id, name: &version.definition.name, draft_json: &json })
            .execute(connection)
            .map_err(sql_err(REMOTE_VERSION_OPERATION, FLOW_TABLE))?;
    }
    diesel::insert_into(flow_versions::table)
        .values(NewVersion { flow_id: id, number: sql_number, definition_json: &json })
        .execute(connection)
        .map_err(sql_err(REMOTE_VERSION_OPERATION, VERSION_TABLE))?;
    if existing.as_ref().is_none_or(|record| record.summary.latest_version < version.number) {
        let changed = diesel::update(flow_definitions::table.filter(flow_definitions::id.eq(id)))
            .set(flow_definitions::latest_version.eq(sql_number))
            .execute(connection)
            .map_err(sql_err(REMOTE_VERSION_OPERATION, FLOW_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::NotFound));
        }
    }
    Ok(())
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

    pub async fn synchronize_remote_flow_version(
        &self,
        version: FlowVersion,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<()> {
        self.call(move |connection| synchronize_remote_flow_version(connection, &version, validate))
            .await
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
