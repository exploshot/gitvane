use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{AgentRunId, validate_repository_id};
use shared_types::repository_insights::AgentRunUsage;

use crate::sql::error::{sql_err, sql_failure, write_transaction};
use crate::sql::tables::AGENT_RUN_USAGE_TABLE;
use crate::sql::worker::SqlStore;

const RECORD: &str = "record_agent_run_usage";
const LIST: &str = "list_agent_run_usage";
const INVALID: &str = "agent run usage is invalid";
const SELECT_RUN: &str = "SELECT run_id, input_tokens, output_tokens, cached_input_tokens, cache_creation_input_tokens, cost_micros_usd FROM agent_run_usage WHERE run_id = ?";
const SELECT_REPOSITORY: &str = "SELECT u.run_id, u.input_tokens, u.output_tokens, u.cached_input_tokens, u.cache_creation_input_tokens, u.cost_micros_usd FROM agent_run_usage u JOIN agent_runs r ON r.run_id = u.run_id WHERE r.repository_id = ?";
const UPSERT: &str = "INSERT INTO agent_run_usage (run_id, input_tokens, output_tokens, cached_input_tokens, cache_creation_input_tokens, cost_micros_usd) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(run_id) DO UPDATE SET input_tokens = excluded.input_tokens, output_tokens = excluded.output_tokens, cached_input_tokens = excluded.cached_input_tokens, cache_creation_input_tokens = excluded.cache_creation_input_tokens, cost_micros_usd = excluded.cost_micros_usd";

#[derive(QueryableByName)]
struct UsageRow {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    input_tokens: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    output_tokens: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    cached_input_tokens: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    cache_creation_input_tokens: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    cost_micros_usd: Option<i64>,
}

fn invalid(operation: &'static str) -> Error {
    sql_failure(operation, AGENT_RUN_USAGE_TABLE, INVALID.to_owned())
}

fn from_row(row: UsageRow, operation: &'static str) -> Result<(AgentRunId, AgentRunUsage)> {
    let run_id = AgentRunId::try_from(row.run_id).map_err(|_| invalid(operation))?;
    let usage = AgentRunUsage {
        input_tokens: row
            .input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        output_tokens: row
            .output_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cached_input_tokens: row
            .cached_input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cache_creation_input_tokens: row
            .cache_creation_input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cost_micros_usd: row
            .cost_micros_usd
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
    };
    if !usage.valid() {
        return Err(invalid(operation));
    }
    Ok((run_id, usage))
}

fn add_tokens(left: Option<u64>, right: Option<u64>) -> Result<Option<u64>> {
    match (left, right) {
        (Some(left), Some(right)) => {
            Ok(Some(left.checked_add(right).ok_or_else(|| invalid(RECORD))?))
        }
        (Some(tokens), None) | (None, Some(tokens)) => Ok(Some(tokens)),
        (None, None) => Ok(None),
    }
}

fn add(left: AgentRunUsage, right: AgentRunUsage) -> Result<AgentRunUsage> {
    let usage = AgentRunUsage {
        input_tokens: add_tokens(left.input_tokens, right.input_tokens)?,
        output_tokens: add_tokens(left.output_tokens, right.output_tokens)?,
        cached_input_tokens: add_tokens(left.cached_input_tokens, right.cached_input_tokens)?,
        cache_creation_input_tokens: add_tokens(
            left.cache_creation_input_tokens,
            right.cache_creation_input_tokens,
        )?,
        cost_micros_usd: match (left.cost_micros_usd, right.cost_micros_usd) {
            (Some(left), Some(right)) => {
                Some(left.checked_add(right).ok_or_else(|| invalid(RECORD))?)
            }
            (Some(cost), None) | (None, Some(cost)) => Some(cost),
            (None, None) => None,
        },
    };
    if !usage.valid() {
        return Err(invalid(RECORD));
    }
    Ok(usage)
}

impl SqlStore {
    pub async fn record_agent_run_usage(
        &self,
        run_id: AgentRunId,
        usage: AgentRunUsage,
    ) -> Result<()> {
        if !usage.valid() {
            return Err(invalid(RECORD));
        }
        self.call(move |connection| {
            write_transaction(connection, RECORD, AGENT_RUN_USAGE_TABLE, |connection| {
                let key = run_id.to_hex();
                let previous: Option<UsageRow> = diesel::sql_query(SELECT_RUN)
                    .bind::<Text, _>(&key)
                    .get_result(connection)
                    .optional()
                    .map_err(sql_err(RECORD, AGENT_RUN_USAGE_TABLE))?;
                let combined = match previous {
                    Some(row) => add(from_row(row, RECORD)?.1, usage)?,
                    None => usage,
                };
                diesel::sql_query(UPSERT)
                    .bind::<Text, _>(key)
                    .bind::<Nullable<BigInt>, _>(
                        combined
                            .input_tokens
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|_| invalid(RECORD))?,
                    )
                    .bind::<Nullable<BigInt>, _>(
                        combined
                            .output_tokens
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|_| invalid(RECORD))?,
                    )
                    .bind::<Nullable<BigInt>, _>(
                        combined
                            .cached_input_tokens
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|_| invalid(RECORD))?,
                    )
                    .bind::<Nullable<BigInt>, _>(
                        combined
                            .cache_creation_input_tokens
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|_| invalid(RECORD))?,
                    )
                    .bind::<Nullable<BigInt>, _>(
                        combined
                            .cost_micros_usd
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|_| invalid(RECORD))?,
                    )
                    .execute(connection)
                    .map_err(sql_err(RECORD, AGENT_RUN_USAGE_TABLE))?;
                Ok(())
            })
        })
        .await
    }

    pub async fn list_agent_run_usage(
        &self,
        repository_id: String,
    ) -> Result<Vec<(AgentRunId, AgentRunUsage)>> {
        validate_repository_id(&repository_id)?;
        self.call(move |connection| {
            let rows: Vec<UsageRow> = diesel::sql_query(SELECT_REPOSITORY)
                .bind::<Text, _>(repository_id)
                .load(connection)
                .map_err(sql_err(LIST, AGENT_RUN_USAGE_TABLE))?;
            rows.into_iter().map(|row| from_row(row, LIST)).collect()
        })
        .await
    }
}
