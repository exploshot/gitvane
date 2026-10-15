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
const ARCHIVE_OPERATION: &str = "flow_archive";
const SIMULATION_OPERATION: &str = "flow_simulation_record";
const MAX_STORED_FLOWS: i64 = 1_000;
const MAX_RECORDED_SIMULATIONS: i64 = 100;
const MAX_STORED_JSON_BYTES: usize = 250_000;
const ARCHIVED_FALSE: i32 = 0;
const ARCHIVED_TRUE: i32 = 1;

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = flow_definitions)]
struct FlowRow {
    id: String,
    name: String,
    archived: i32,
    draft_json: String,
    latest_version: i32,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_definitions)]
struct FlowSummaryRow {
    id: String,
    name: String,
    archived: i32,
    latest_version: i32,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = flow_versions)]
struct VersionRow {
    flow_id: String,
    number: i32,
    definition_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = flow_simulations)]
struct SimulationRow {
    id: Option<i32>,
    flow_id: String,
    simulation_json: String,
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

fn summary(id: &str, name: &str, archived: i32, latest_version: i32) -> Result<FlowSummary> {
    Ok(FlowSummary {
        id: id.to_owned(),
        name: name.to_owned(),
        archived: archived == ARCHIVED_TRUE,
        latest_version: u32::try_from(latest_version)
            .map_err(|_| rejected(FlowRejection::Version))?,
    })
}

pub fn list_flows(connection: &mut SqliteConnection) -> Result<Vec<FlowSummary>> {
    let rows: Vec<FlowSummaryRow> = flow_definitions::table
        .order((flow_definitions::name.asc(), flow_definitions::id.asc()))
        .limit(MAX_STORED_FLOWS + 1)
        .select(FlowSummaryRow::as_select())
        .load(connection)
        .map_err(sql_err(LIST_OPERATION, FLOW_TABLE))?;
    if i64::try_from(rows.len()).map_err(|_| rejected(FlowRejection::Size))? > MAX_STORED_FLOWS {
        return Err(rejected(FlowRejection::Size));
    }
    rows.iter().map(|row| summary(&row.id, &row.name, row.archived, row.latest_version)).collect()
}

pub fn get_flow(connection: &mut SqliteConnection, id: &str) -> Result<FlowRecord> {
    let row: FlowRow = flow_definitions::table
        .find(id)
        .select(FlowRow::as_select())
        .first(connection)
        .optional()
        .map_err(sql_err(GET_OPERATION, FLOW_TABLE))?
        .ok_or_else(|| rejected(FlowRejection::NotFound))?;
    let summary = summary(&row.id, &row.name, row.archived, row.latest_version)?;
    let draft: FlowDefinition = deserialize(&row.draft_json)?;
    if draft.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    let versions: Vec<VersionRow> = flow_versions::table
        .filter(flow_versions::flow_id.eq(id))
        .order(flow_versions::number.asc())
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
    let row = FlowRow {
        id: definition.id.clone(),
        name: definition.name.clone(),
        archived: ARCHIVED_FALSE,
        draft_json: serialize(definition)?,
        latest_version: 0,
    };
    write_transaction(connection, CREATE_OPERATION, FLOW_TABLE, |connection| {
        let count: i64 = flow_definitions::table
            .count()
            .get_result(connection)
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if count >= MAX_STORED_FLOWS {
            return Err(rejected(FlowRejection::Size));
        }
        let existing: Option<String> = flow_definitions::table
            .find(&definition.id)
            .select(flow_definitions::id)
            .first(connection)
            .optional()
            .map_err(sql_err(CREATE_OPERATION, FLOW_TABLE))?;
        if existing.is_some() {
            return Err(rejected(FlowRejection::DuplicateId));
        }
        diesel::insert_into(flow_definitions::table)
            .values(&row)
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
        let changed = diesel::update(flow_definitions::table.find(&definition.id))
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
        let row = VersionRow {
            flow_id: id.to_owned(),
            number: sql_number,
            definition_json: serialize(&record.draft)?,
        };
        diesel::insert_into(flow_versions::table)
            .values(&row)
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, VERSION_TABLE))?;
        let changed = diesel::update(flow_definitions::table.find(id))
            .set(flow_definitions::latest_version.eq(sql_number))
            .execute(connection)
            .map_err(sql_err(VERSION_OPERATION, FLOW_TABLE))?;
        if changed != 1 {
            return Err(rejected(FlowRejection::NotFound));
        }
        Ok(FlowVersion { number, definition: record.draft })
    })
}

pub fn set_flow_archived(
    connection: &mut SqliteConnection,
    id: &str,
    archived: bool,
) -> Result<FlowSummary> {
    let changed = diesel::update(flow_definitions::table.find(id))
        .set(flow_definitions::archived.eq(if archived { ARCHIVED_TRUE } else { ARCHIVED_FALSE }))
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
            .values((flow_simulations::flow_id.eq(id), flow_simulations::simulation_json.eq(&json)))
            .execute(connection)
            .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        let old_ids: Vec<Option<i32>> = flow_simulations::table
            .filter(flow_simulations::flow_id.eq(id))
            .order(flow_simulations::id.desc())
            .limit(i64::MAX)
            .offset(MAX_RECORDED_SIMULATIONS)
            .select(flow_simulations::id)
            .load(connection)
            .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        for old_id in old_ids {
            let old_id = old_id.ok_or_else(|| rejected(FlowRejection::Identity))?;
            diesel::delete(flow_simulations::table.filter(flow_simulations::id.eq(Some(old_id))))
                .execute(connection)
                .map_err(sql_err(SIMULATION_OPERATION, SIMULATION_TABLE))?;
        }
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
