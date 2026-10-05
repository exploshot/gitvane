use diesel::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, MAX_ROLE_TOOLS, McpServerActivation, ModelProvenance, ToolApproval,
    ToolApprovalScope, ToolCallRecord,
};
use shared_types::repository_configuration::MAX_MCP_SERVERS;

use crate::sql::error::{list_limit_exceeded, map_backend_error, sql_failure, write_transaction};
use crate::sql::limits::LIST_OVERFLOW_PROBE_ROWS;
use crate::sql::schema::{
    agent_run_provenance, agent_runs, agent_tool_calls, mcp_approval_boundaries,
    mcp_approval_policy_digests, mcp_approval_scope, mcp_server_activations, mcp_tool_approvals,
};
use crate::sql::tables::{
    AGENT_RUN_PROVENANCE_TABLE, AGENT_TOOL_CALLS_TABLE, MCP_APPROVAL_BOUNDARIES_TABLE,
    MCP_APPROVAL_POLICY_DIGESTS_TABLE, MCP_APPROVAL_SCOPE_TABLE, MCP_SERVER_ACTIVATIONS_TABLE,
    MCP_TOOL_APPROVALS_TABLE,
};
use crate::sql::worker::SqlStore;

const APPEND_OPERATION: &str = "agent_tool_call_append";
const LIST_OPERATION: &str = "agent_tool_call_list";
const PROVENANCE_OPERATION: &str = "agent_run_provenance_put";
const ACTIVATION_OPERATION: &str = "mcp_server_activation_set";
const APPROVAL_SCOPE_GET_OPERATION: &str = "mcp_approval_scope_get";
const APPROVAL_SCOPE_SET_OPERATION: &str = "mcp_approval_scope_set";
const APPROVAL_POLICY_SET_OPERATION: &str = "mcp_approval_policy_set";
const APPROVAL_PUT_OPERATION: &str = "mcp_tool_approval_put";
const APPROVAL_REVOKE_OPERATION: &str = "mcp_tool_approval_revoke";
const APPROVAL_MATCH_OPERATION: &str = "mcp_tool_approval_match";
const APPROVAL_SCOPE_MISMATCH: &str = "tool approval scope does not match the configured scope";
const APPROVAL_SINGLETON: i32 = 1;
const EMPTY_SCOPE_KEY: &str = "";
const NO_APPROVAL_BOUNDARY: i64 = 0;
const MAX_MATCHING_APPROVAL_ROWS: i64 = MAX_ROLE_TOOLS as i64 + LIST_OVERFLOW_PROBE_ROWS;
const INVALID_RECORD: &str = "agent tooling record is invalid";
const CORRUPT_RECORD: &str = "agent tooling record is corrupt";
const MISSING_SCOPE_SINGLETON: &str = "tool approval scope singleton is missing";
const EXPECTED_SINGLE_ROW: usize = 1;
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

#[derive(Insertable)]
#[diesel(table_name = mcp_tool_approvals)]
struct NewToolApproval {
    scope: &'static str,
    run_id: String,
    repository_identity: String,
    origin_repository_identity: String,
    configuration_digest: String,
    tool: &'static str,
}

#[derive(Insertable)]
#[diesel(table_name = mcp_approval_policy_digests)]
struct NewPolicyDigest {
    repository_identity: String,
    active_digest: String,
}

#[derive(Insertable)]
#[diesel(table_name = mcp_approval_boundaries)]
struct NewApprovalBoundary {
    repository_identity: String,
    last_invalidated_approval_id: i64,
}

fn scope_name(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => "per_run",
        ToolApprovalScope::PerRepository => "per_repository",
        ToolApprovalScope::Global => "global",
    }
}

fn parse_scope(value: &str) -> Result<ToolApprovalScope> {
    match value {
        "per_run" => Ok(ToolApprovalScope::PerRun),
        "per_repository" => Ok(ToolApprovalScope::PerRepository),
        "global" => Ok(ToolApprovalScope::Global),
        _ => Err(sql_failure(
            APPROVAL_SCOPE_GET_OPERATION,
            MCP_APPROVAL_SCOPE_TABLE,
            CORRUPT_RECORD.to_owned(),
        )),
    }
}

fn tool_name(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => "repository_status",
        GitVaneTool::CommitDiff => "commit_diff",
        GitVaneTool::ReviewSuggestionDraft => "review_suggestion_draft",
        GitVaneTool::CommitProposal => "commit_proposal",
        GitVaneTool::ConflictProposal => "conflict_proposal",
    }
}

fn parse_tool(value: &str) -> Result<GitVaneTool> {
    match value {
        "repository_status" => Ok(GitVaneTool::RepositoryStatus),
        "commit_diff" => Ok(GitVaneTool::CommitDiff),
        "review_suggestion_draft" => Ok(GitVaneTool::ReviewSuggestionDraft),
        "commit_proposal" => Ok(GitVaneTool::CommitProposal),
        "conflict_proposal" => Ok(GitVaneTool::ConflictProposal),
        _ => Err(sql_failure(
            APPROVAL_MATCH_OPERATION,
            MCP_TOOL_APPROVALS_TABLE,
            CORRUPT_RECORD.to_owned(),
        )),
    }
}

fn approval_keys(approval: &ToolApproval) -> (String, String) {
    let run_id = match approval.run_id() {
        Some(run_id) => run_id.to_hex(),
        None => EMPTY_SCOPE_KEY.to_owned(),
    };
    let repository_identity = match approval.repository_identity() {
        Some(identity) => identity.to_owned(),
        None => EMPTY_SCOPE_KEY.to_owned(),
    };
    (run_id, repository_identity)
}

fn validated_approval(approval: &ToolApproval) -> Result<()> {
    ToolApproval::new(
        approval.scope(),
        approval.run_id(),
        approval.repository_identity().map(str::to_owned),
        approval.configuration_digest().to_owned(),
        approval.tool(),
    )?;
    Ok(())
}

fn read_approval_scope(connection: &mut SqliteConnection) -> Result<ToolApprovalScope> {
    let value: String = mcp_approval_scope::table
        .find(APPROVAL_SINGLETON)
        .select(mcp_approval_scope::scope)
        .first(connection)
        .map_err(|error| {
            map_backend_error(APPROVAL_SCOPE_GET_OPERATION, MCP_APPROVAL_SCOPE_TABLE, error)
        })?;
    parse_scope(&value)
}

fn read_active_digest(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<Option<String>> {
    mcp_approval_policy_digests::table
        .find(repository_identity)
        .select(mcp_approval_policy_digests::active_digest)
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(
                APPROVAL_SCOPE_GET_OPERATION,
                MCP_APPROVAL_POLICY_DIGESTS_TABLE,
                error,
            )
        })
}

fn invalidate_global_approvals(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    operation: &'static str,
) -> Result<()> {
    let latest: Option<i64> = mcp_tool_approvals::table
        .select(diesel::dsl::max(mcp_tool_approvals::id))
        .first(connection)
        .map_err(|error| map_backend_error(operation, MCP_TOOL_APPROVALS_TABLE, error))?;
    if let Some(last_invalidated_approval_id) = latest {
        let previous: Option<i64> = mcp_approval_boundaries::table
            .find(repository_identity)
            .select(mcp_approval_boundaries::last_invalidated_approval_id)
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(operation, MCP_APPROVAL_BOUNDARIES_TABLE, error))?;
        let last_invalidated_approval_id = match previous {
            Some(value) => value.max(last_invalidated_approval_id),
            None => last_invalidated_approval_id,
        };
        let row = NewApprovalBoundary {
            repository_identity: repository_identity.to_owned(),
            last_invalidated_approval_id,
        };
        diesel::insert_into(mcp_approval_boundaries::table)
            .values(&row)
            .on_conflict(mcp_approval_boundaries::repository_identity)
            .do_update()
            .set(
                mcp_approval_boundaries::last_invalidated_approval_id
                    .eq(last_invalidated_approval_id),
            )
            .execute(connection)
            .map_err(|error| map_backend_error(operation, MCP_APPROVAL_BOUNDARIES_TABLE, error))?;
    }
    Ok(())
}

fn read_approval_boundary(
    connection: &mut SqliteConnection,
    repository_identity: &str,
) -> Result<i64> {
    let boundary: Option<i64> = mcp_approval_boundaries::table
        .find(repository_identity)
        .select(mcp_approval_boundaries::last_invalidated_approval_id)
        .first(connection)
        .optional()
        .map_err(|error| {
            map_backend_error(APPROVAL_MATCH_OPERATION, MCP_APPROVAL_BOUNDARIES_TABLE, error)
        })?;
    match boundary {
        Some(value) => Ok(value),
        None => Ok(NO_APPROVAL_BOUNDARY),
    }
}

fn set_approval_policy_digest(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    digest: &str,
) -> Result<()> {
    ToolApproval::validate_lookup(repository_identity, digest)?;
    write_transaction(
        connection,
        APPROVAL_POLICY_SET_OPERATION,
        MCP_APPROVAL_SCOPE_TABLE,
        |connection| {
            let changed = diesel::update(mcp_approval_scope::table.find(APPROVAL_SINGLETON))
                .set(mcp_approval_scope::scope.eq(mcp_approval_scope::scope))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(
                        APPROVAL_POLICY_SET_OPERATION,
                        MCP_APPROVAL_SCOPE_TABLE,
                        error,
                    )
                })?;
            if changed != EXPECTED_SINGLE_ROW {
                return Err(sql_failure(
                    APPROVAL_POLICY_SET_OPERATION,
                    MCP_APPROVAL_SCOPE_TABLE,
                    MISSING_SCOPE_SINGLETON.to_owned(),
                ));
            }
            if read_active_digest(connection, repository_identity)?
                .is_some_and(|active| active != digest)
            {
                invalidate_global_approvals(
                    connection,
                    repository_identity,
                    APPROVAL_POLICY_SET_OPERATION,
                )?;
            }
            let row = NewPolicyDigest {
                repository_identity: repository_identity.to_owned(),
                active_digest: digest.to_owned(),
            };
            diesel::insert_into(mcp_approval_policy_digests::table)
                .values(&row)
                .on_conflict(mcp_approval_policy_digests::repository_identity)
                .do_update()
                .set(mcp_approval_policy_digests::active_digest.eq(digest))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(
                        APPROVAL_POLICY_SET_OPERATION,
                        MCP_APPROVAL_POLICY_DIGESTS_TABLE,
                        error,
                    )
                })?;
            diesel::delete(
                mcp_tool_approvals::table
                    .filter(mcp_tool_approvals::origin_repository_identity.eq(repository_identity))
                    .filter(mcp_tool_approvals::configuration_digest.ne(digest)),
            )
            .execute(connection)
            .map_err(|error| {
                map_backend_error(APPROVAL_POLICY_SET_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
            })?;
            Ok(())
        },
    )
}

fn set_approval_scope(connection: &mut SqliteConnection, scope: ToolApprovalScope) -> Result<()> {
    write_transaction(
        connection,
        APPROVAL_SCOPE_SET_OPERATION,
        MCP_APPROVAL_SCOPE_TABLE,
        |connection| {
            if read_approval_scope(connection)? == scope {
                return Ok(());
            }
            diesel::delete(mcp_tool_approvals::table).execute(connection).map_err(|error| {
                map_backend_error(APPROVAL_SCOPE_SET_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
            })?;
            diesel::update(mcp_approval_scope::table.find(APPROVAL_SINGLETON))
                .set(mcp_approval_scope::scope.eq(scope_name(scope)))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(APPROVAL_SCOPE_SET_OPERATION, MCP_APPROVAL_SCOPE_TABLE, error)
                })?;
            Ok(())
        },
    )
}

fn put_approval(
    connection: &mut SqliteConnection,
    repository_identity: &str,
    approval: &ToolApproval,
) -> Result<()> {
    validated_approval(approval)?;
    ToolApproval::validate_lookup(repository_identity, approval.configuration_digest())?;
    write_transaction(connection, APPROVAL_PUT_OPERATION, MCP_TOOL_APPROVALS_TABLE, |connection| {
        if read_approval_scope(connection)? != approval.scope() {
            return Err(Error::Validation { reason: APPROVAL_SCOPE_MISMATCH.to_owned() });
        }
        if approval.repository_identity().is_some_and(|identity| identity != repository_identity)
            || read_active_digest(connection, repository_identity)?.as_deref()
                != Some(approval.configuration_digest())
        {
            return Err(stale());
        }
        let (run_id, scope_repository_identity) = approval_keys(approval);
        let row = NewToolApproval {
            scope: scope_name(approval.scope()),
            run_id,
            repository_identity: scope_repository_identity,
            origin_repository_identity: repository_identity.to_owned(),
            configuration_digest: approval.configuration_digest().to_owned(),
            tool: tool_name(approval.tool()),
        };
        diesel::insert_into(mcp_tool_approvals::table)
            .values(&row)
            .on_conflict_do_nothing()
            .execute(connection)
            .map_err(|error| {
                map_backend_error(APPROVAL_PUT_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
            })?;
        Ok(())
    })
}

fn revoke_approval(
    connection: &mut SqliteConnection,
    origin_repository_identity: &str,
    approval: &ToolApproval,
) -> Result<()> {
    validated_approval(approval)?;
    ToolApproval::validate_lookup(origin_repository_identity, approval.configuration_digest())?;
    let (run_id, repository_identity) = approval_keys(approval);
    diesel::delete(
        mcp_tool_approvals::table
            .filter(mcp_tool_approvals::scope.eq(scope_name(approval.scope())))
            .filter(mcp_tool_approvals::run_id.eq(run_id))
            .filter(mcp_tool_approvals::repository_identity.eq(repository_identity))
            .filter(mcp_tool_approvals::origin_repository_identity.eq(origin_repository_identity))
            .filter(mcp_tool_approvals::configuration_digest.eq(approval.configuration_digest()))
            .filter(mcp_tool_approvals::tool.eq(tool_name(approval.tool()))),
    )
    .execute(connection)
    .map_err(|error| {
        map_backend_error(APPROVAL_REVOKE_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
    })?;
    Ok(())
}

fn matching_approvals(
    connection: &mut SqliteConnection,
    run_id: AgentRunId,
    repository_identity: &str,
    configuration_digest: &str,
) -> Result<Vec<GitVaneTool>> {
    ToolApproval::validate_lookup(repository_identity, configuration_digest)?;
    if read_active_digest(connection, repository_identity)?.as_deref() != Some(configuration_digest)
    {
        return Ok(Vec::new());
    }
    let scope = read_approval_scope(connection)?;
    let boundary = read_approval_boundary(connection, repository_identity)?;
    let (run_key, repository_key) = match scope {
        ToolApprovalScope::Global => (EMPTY_SCOPE_KEY.to_owned(), EMPTY_SCOPE_KEY),
        ToolApprovalScope::PerRepository => (EMPTY_SCOPE_KEY.to_owned(), repository_identity),
        ToolApprovalScope::PerRun => (run_id.to_hex(), repository_identity),
    };
    let names: Vec<String> = mcp_tool_approvals::table
        .filter(mcp_tool_approvals::scope.eq(scope_name(scope)))
        .filter(mcp_tool_approvals::run_id.eq(&run_key))
        .filter(mcp_tool_approvals::repository_identity.eq(repository_key))
        .filter(mcp_tool_approvals::configuration_digest.eq(configuration_digest))
        .filter(mcp_tool_approvals::id.gt(boundary))
        .select(mcp_tool_approvals::tool)
        .distinct()
        .order(mcp_tool_approvals::tool.asc())
        .limit(MAX_MATCHING_APPROVAL_ROWS)
        .load(connection)
        .map_err(|error| {
            map_backend_error(APPROVAL_MATCH_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
        })?;
    if names.len() > MAX_ROLE_TOOLS {
        return Err(list_limit_exceeded(
            APPROVAL_MATCH_OPERATION,
            MCP_TOOL_APPROVALS_TABLE,
            MAX_ROLE_TOOLS as i64,
        ));
    }
    names.iter().map(|name| parse_tool(name)).collect()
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
    write_transaction(
        connection,
        ACTIVATION_OPERATION,
        MCP_SERVER_ACTIVATIONS_TABLE,
        |connection| {
            let prior_digest: Option<String> = mcp_server_activations::table
                .find((&row.repository_identity, &row.server_id))
                .select(mcp_server_activations::definition_digest)
                .first(connection)
                .optional()
                .map_err(|error| {
                    map_backend_error(ACTIVATION_OPERATION, MCP_SERVER_ACTIVATIONS_TABLE, error)
                })?;
            let prior_approval = mcp_tool_approvals::table
                .filter(mcp_tool_approvals::origin_repository_identity.eq(&row.repository_identity))
                .select(mcp_tool_approvals::id)
                .first::<i64>(connection)
                .optional()
                .map_err(|error| {
                    map_backend_error(ACTIVATION_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
                })?;
            let changed_definition = match prior_digest.as_deref() {
                Some(digest) => digest != row.definition_digest.as_str(),
                None => {
                    read_active_digest(connection, &row.repository_identity)?.is_some()
                        || prior_approval.is_some()
                }
            };
            if changed_definition {
                invalidate_global_approvals(
                    connection,
                    &row.repository_identity,
                    ACTIVATION_OPERATION,
                )?;
                diesel::delete(mcp_tool_approvals::table.filter(
                    mcp_tool_approvals::origin_repository_identity.eq(&row.repository_identity),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(ACTIVATION_OPERATION, MCP_TOOL_APPROVALS_TABLE, error)
                })?;
                diesel::delete(mcp_approval_policy_digests::table.find(&row.repository_identity))
                    .execute(connection)
                    .map_err(|error| {
                        map_backend_error(
                            ACTIVATION_OPERATION,
                            MCP_APPROVAL_POLICY_DIGESTS_TABLE,
                            error,
                        )
                    })?;
            }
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
        },
    )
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

pub async fn list_server_activations(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Vec<McpServerActivation>> {
    let repository_identity = repository_identity.to_owned();
    store
        .call(move |connection| {
            let rows: Vec<(String, String, String, bool, i64)> = mcp_server_activations::table
                .filter(mcp_server_activations::repository_identity.eq(&repository_identity))
                .select((
                    mcp_server_activations::repository_identity,
                    mcp_server_activations::server_id,
                    mcp_server_activations::definition_digest,
                    mcp_server_activations::active,
                    mcp_server_activations::updated_at_ms,
                ))
                .limit(MAX_MCP_SERVERS as i64 + LIST_OVERFLOW_PROBE_ROWS)
                .load(connection)
                .map_err(|error| {
                    map_backend_error(ACTIVATION_OPERATION, MCP_SERVER_ACTIVATIONS_TABLE, error)
                })?;
            if rows.len() > MAX_MCP_SERVERS {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded });
            }
            rows.into_iter()
                .map(
                    |(repository_identity, server_id, definition_digest, active, updated_at_ms)| {
                        serde_json::from_value(serde_json::json!({
                            "repositoryIdentity": repository_identity,
                            "serverId": server_id,
                            "definitionDigest": definition_digest,
                            "active": active,
                            "updatedAtMs": updated_at_ms,
                        }))
                        .map_err(|_| corrupt(MCP_SERVER_ACTIVATIONS_TABLE))
                    },
                )
                .collect()
        })
        .await
}

pub async fn set_server_activation(
    store: &SqlStore,
    activation: &McpServerActivation,
) -> Result<()> {
    let activation = activation.clone();
    store.call(move |connection| set_activation(connection, &activation)).await
}

pub async fn get_tool_approval_scope(store: &SqlStore) -> Result<ToolApprovalScope> {
    store.call(read_approval_scope).await
}

pub async fn set_tool_approval_scope(store: &SqlStore, scope: ToolApprovalScope) -> Result<()> {
    store.call(move |connection| set_approval_scope(connection, scope)).await
}

pub async fn set_tool_approval_policy_digest(
    store: &SqlStore,
    repository_identity: &str,
    digest: &str,
) -> Result<()> {
    let repository_identity = repository_identity.to_owned();
    let digest = digest.to_owned();
    store
        .call(move |connection| {
            set_approval_policy_digest(connection, &repository_identity, &digest)
        })
        .await
}

pub async fn put_tool_approval(
    store: &SqlStore,
    repository_identity: &str,
    approval: &ToolApproval,
) -> Result<()> {
    let repository_identity = repository_identity.to_owned();
    let approval = approval.clone();
    store.call(move |connection| put_approval(connection, &repository_identity, &approval)).await
}

pub async fn revoke_tool_approval(
    store: &SqlStore,
    origin_repository_identity: &str,
    approval: &ToolApproval,
) -> Result<()> {
    let origin_repository_identity = origin_repository_identity.to_owned();
    let approval = approval.clone();
    store
        .call(move |connection| revoke_approval(connection, &origin_repository_identity, &approval))
        .await
}

pub async fn matching_tool_approvals(
    store: &SqlStore,
    run_id: AgentRunId,
    repository_identity: &str,
    configuration_digest: &str,
) -> Result<Vec<GitVaneTool>> {
    let repository_identity = repository_identity.to_owned();
    let configuration_digest = configuration_digest.to_owned();
    store
        .call(move |connection| {
            matching_approvals(connection, run_id, &repository_identity, &configuration_digest)
        })
        .await
}
