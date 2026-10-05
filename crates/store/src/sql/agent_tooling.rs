use diesel::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{McpServerActivation, ModelProvenance, ToolCallRecord};

use crate::sql::error::{list_limit_exceeded, map_backend_error, sql_failure, write_transaction};
use crate::sql::limits::LIST_OVERFLOW_PROBE_ROWS;
use crate::sql::schema::{
    agent_run_provenance, agent_runs, agent_tool_calls, mcp_server_activations,
};
use crate::sql::tables::{
    AGENT_RUN_PROVENANCE_TABLE, AGENT_TOOL_CALLS_TABLE, MCP_SERVER_ACTIVATIONS_TABLE,
};
use crate::sql::worker::SqlStore;

const APPEND_OPERATION: &str = "agent_tool_call_append";
const LIST_OPERATION: &str = "agent_tool_call_list";
const PROVENANCE_OPERATION: &str = "agent_run_provenance_put";
const ACTIVATION_OPERATION: &str = "mcp_server_activation_set";
const INVALID_RECORD: &str = "agent tooling record is invalid";
const CORRUPT_RECORD: &str = "agent tooling record is corrupt";
pub const MAX_TOOL_CALLS_PER_RUN: i64 = 10_000;

#[derive(Insertable)]
#[diesel(table_name = agent_tool_calls)]
struct NewToolCall {
    run_id: String,
    sequence: i64,
    fence: i64,
    record_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = agent_tool_calls)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbToolCall {
    run_id: String,
    sequence: i64,
    fence: i64,
    record_json: String,
}

#[derive(Insertable)]
#[diesel(table_name = agent_run_provenance)]
struct NewProvenance {
    run_id: String,
    fence: i64,
    record_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = agent_run_provenance)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbProvenance {
    run_id: String,
    fence: i64,
    record_json: String,
}

#[derive(Insertable)]
#[diesel(table_name = mcp_server_activations)]
struct NewActivation {
    repository_identity: String,
    server_id: String,
    definition_digest: String,
    active: bool,
    updated_at_ms: i64,
}

fn invalid(operation: &'static str, table: &'static str) -> Error {
    sql_failure(operation, table, INVALID_RECORD.to_owned())
}

fn corrupt(table: &'static str) -> Error {
    sql_failure(LIST_OPERATION, table, CORRUPT_RECORD.to_owned())
}

fn stale() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::StaleGrant }
}

fn encode<T: Serialize + DeserializeOwned>(
    value: &T,
    operation: &'static str,
    table: &'static str,
) -> Result<String> {
    let encoded = serde_json::to_string(value).map_err(|_| invalid(operation, table))?;
    serde_json::from_str::<T>(&encoded).map_err(|_| invalid(operation, table))?;
    Ok(encoded)
}

fn append(connection: &mut SqliteConnection, record: &ToolCallRecord) -> Result<()> {
    let row = NewToolCall {
        run_id: record.run_id().to_hex(),
        sequence: i64::try_from(record.sequence())
            .map_err(|_| invalid(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE))?,
        fence: i64::try_from(record.fence())
            .map_err(|_| invalid(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE))?,
        record_json: encode(record, APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE)?,
    };
    write_transaction(connection, APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE, |connection| {
        let existing = agent_tool_calls::table
            .filter(agent_tool_calls::run_id.eq(&row.run_id))
            .filter(agent_tool_calls::sequence.eq(row.sequence))
            .select(DbToolCall::as_select())
            .first::<DbToolCall>(connection)
            .optional()
            .map_err(|error| map_backend_error(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE, error))?;
        if let Some(stored) = existing {
            if stored.run_id == row.run_id
                && stored.fence == row.fence
                && stored.record_json == row.record_json
            {
                return Ok(());
            }
            return Err(stale());
        }
        let count = agent_tool_calls::table
            .filter(agent_tool_calls::run_id.eq(&row.run_id))
            .count()
            .get_result::<i64>(connection)
            .map_err(|error| map_backend_error(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE, error))?;
        if count >= MAX_TOOL_CALLS_PER_RUN {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded });
        }
        diesel::insert_into(agent_tool_calls::table)
            .values(&row)
            .execute(connection)
            .map_err(|error| map_backend_error(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE, error))?;
        Ok(())
    })
}

fn put_provenance(connection: &mut SqliteConnection, provenance: &ModelProvenance) -> Result<()> {
    let row = NewProvenance {
        run_id: provenance.run_id().to_hex(),
        fence: i64::try_from(provenance.fence())
            .map_err(|_| invalid(PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE))?,
        record_json: encode(provenance, PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE)?,
    };
    diesel::insert_into(agent_run_provenance::table)
        .values(&row)
        .on_conflict_do_nothing()
        .execute(connection)
        .map_err(|error| {
            map_backend_error(PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE, error)
        })?;
    let stored: DbProvenance = agent_run_provenance::table
        .find(&row.run_id)
        .select(DbProvenance::as_select())
        .first(connection)
        .map_err(|error| {
            map_backend_error(PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE, error)
        })?;
    if stored.run_id != row.run_id
        || stored.fence != row.fence
        || stored.record_json != row.record_json
    {
        return Err(stale());
    }
    Ok(())
}

fn list(connection: &mut SqliteConnection, run_id: AgentRunId) -> Result<Vec<ToolCallRecord>> {
    let run_hex = run_id.to_hex();
    let known_run = agent_runs::table
        .find(&run_hex)
        .select(agent_runs::run_id)
        .first::<String>(connection)
        .optional()
        .map_err(|error| map_backend_error(LIST_OPERATION, AGENT_TOOL_CALLS_TABLE, error))?;
    if known_run.is_none() {
        return Err(Error::AgentRun { reason: AgentRunError::NotFound { run_id: run_hex } });
    }
    let rows: Vec<DbToolCall> = agent_tool_calls::table
        .filter(agent_tool_calls::run_id.eq(run_id.to_hex()))
        .order(agent_tool_calls::sequence.asc())
        .limit(MAX_TOOL_CALLS_PER_RUN + LIST_OVERFLOW_PROBE_ROWS)
        .select(DbToolCall::as_select())
        .load(connection)
        .map_err(|error| map_backend_error(LIST_OPERATION, AGENT_TOOL_CALLS_TABLE, error))?;
    if rows.len() > MAX_TOOL_CALLS_PER_RUN as usize {
        return Err(list_limit_exceeded(
            LIST_OPERATION,
            AGENT_TOOL_CALLS_TABLE,
            MAX_TOOL_CALLS_PER_RUN,
        ));
    }
    rows.into_iter()
        .map(|row| {
            let record: ToolCallRecord = serde_json::from_str(&row.record_json)
                .map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?;
            if row.run_id != record.run_id().to_hex()
                || row.sequence
                    != i64::try_from(record.sequence())
                        .map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
                || row.fence
                    != i64::try_from(record.fence()).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
            {
                return Err(corrupt(AGENT_TOOL_CALLS_TABLE));
            }
            Ok(record)
        })
        .collect()
}

fn set_activation(
    connection: &mut SqliteConnection,
    activation: &McpServerActivation,
) -> Result<()> {
    encode(activation, ACTIVATION_OPERATION, MCP_SERVER_ACTIVATIONS_TABLE)?;
    let row = NewActivation {
        repository_identity: activation.repository_identity().to_owned(),
        server_id: activation.server_id().to_owned(),
        definition_digest: activation.definition_digest().to_owned(),
        active: activation.active(),
        updated_at_ms: activation.updated_at_ms(),
    };
    diesel::insert_into(mcp_server_activations::table)
        .values(&row)
        .on_conflict((
            mcp_server_activations::repository_identity,
            mcp_server_activations::server_id,
        ))
        .do_update()
        .set((
            mcp_server_activations::definition_digest.eq(&row.definition_digest),
            mcp_server_activations::active.eq(row.active),
            mcp_server_activations::updated_at_ms.eq(row.updated_at_ms),
        ))
        .execute(connection)
        .map_err(|error| {
            map_backend_error(ACTIVATION_OPERATION, MCP_SERVER_ACTIVATIONS_TABLE, error)
        })?;
    Ok(())
}

pub async fn append_tool_call(store: &SqlStore, record: &ToolCallRecord) -> Result<()> {
    let record = record.clone();
    store.call(move |connection| append(connection, &record)).await
}

pub async fn put_model_provenance(store: &SqlStore, provenance: &ModelProvenance) -> Result<()> {
    let provenance = provenance.clone();
    store.call(move |connection| put_provenance(connection, &provenance)).await
}

pub async fn list_tool_calls(store: &SqlStore, run_id: &AgentRunId) -> Result<Vec<ToolCallRecord>> {
    let run_id = *run_id;
    store.call(move |connection| list(connection, run_id)).await
}

pub async fn set_server_activation(
    store: &SqlStore,
    activation: &McpServerActivation,
) -> Result<()> {
    let activation = activation.clone();
    store.call(move |connection| set_activation(connection, &activation)).await
}
