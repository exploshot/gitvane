use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{AgentRunId, validate_repository_id};
use shared_types::repository_insights::AgentRunUsage;

use crate::sql::error::{sql_err, sql_failure, write_transaction};
use crate::sql::schema::{agent_run_usage, agent_runs};
use crate::sql::tables::AGENT_RUN_USAGE_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const RECORD: &str = "record_agent_run_usage";
const LIST: &str = "list_agent_run_usage";
const INVALID: &str = "agent run usage is invalid";
#[derive(Queryable, Selectable)]
#[diesel(table_name = agent_run_usage)]
struct UsageRow {
    run_id: String,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cached_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
    cost_micros_usd: Option<i64>,
}

#[derive(Insertable)]
#[diesel(table_name = agent_run_usage)]
#[diesel(treat_none_as_default_value = false)]
struct NewUsageRow {
    run_id: String,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cached_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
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
        self.write(payload_bytes_of(&(&run_id, &usage))?, move |connection| {
            write_transaction(connection, RECORD, AGENT_RUN_USAGE_TABLE, |connection| {
                let key = run_id.to_hex();
                let previous: Option<UsageRow> = agent_run_usage::table
                    .find(&key)
                    .select(UsageRow::as_select())
                    .first(connection)
                    .optional()
                    .map_err(sql_err(RECORD, AGENT_RUN_USAGE_TABLE))?;
                let combined = match previous {
                    Some(row) => add(from_row(row, RECORD)?.1, usage)?,
                    None => usage,
                };
                let row = NewUsageRow {
                    run_id: key,
                    input_tokens: combined
                        .input_tokens
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|_| invalid(RECORD))?,
                    output_tokens: combined
                        .output_tokens
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|_| invalid(RECORD))?,
                    cached_input_tokens: combined
                        .cached_input_tokens
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|_| invalid(RECORD))?,
                    cache_creation_input_tokens: combined
                        .cache_creation_input_tokens
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|_| invalid(RECORD))?,
                    cost_micros_usd: combined
                        .cost_micros_usd
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|_| invalid(RECORD))?,
                };
                diesel::insert_into(agent_run_usage::table)
                    .values(&row)
                    .on_conflict(agent_run_usage::run_id)
                    .do_update()
                    .set((
                        agent_run_usage::input_tokens.eq(row.input_tokens),
                        agent_run_usage::output_tokens.eq(row.output_tokens),
                        agent_run_usage::cached_input_tokens.eq(row.cached_input_tokens),
                        agent_run_usage::cache_creation_input_tokens
                            .eq(row.cache_creation_input_tokens),
                        agent_run_usage::cost_micros_usd.eq(row.cost_micros_usd),
                    ))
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
        self.read(move |connection| {
            let rows: Vec<UsageRow> = agent_run_usage::table
                .inner_join(agent_runs::table)
                .filter(agent_runs::repository_id.eq(repository_id))
                .select(UsageRow::as_select())
                .load(connection)
                .map_err(sql_err(LIST, AGENT_RUN_USAGE_TABLE))?;
            rows.into_iter().map(|row| from_row(row, LIST)).collect()
        })
        .await
    }
}
