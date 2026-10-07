use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable};
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::PoolHistoryRetentionSettings;

use crate::sql::error::write_transaction;
use crate::sql::model_account_pool::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_CAPACITY_SAMPLE_LIMIT,
};
use crate::sql::worker::SqlStore;

pub const DEFAULT_POOL_HISTORY_RETENTION: PoolHistoryRetentionSettings =
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: 30 * 24 * 60 * 60 * 1_000,
        max_terminal_runs: 1_000,
        binding_age_ms: None,
        max_bindings: None,
        capacity_sample_limit: DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT,
    };
pub const MAX_HISTORY_AGE_MS: i64 = 10 * 365 * 24 * 60 * 60 * 1_000;
pub const MAX_TERMINAL_RUNS: u32 = 100_000;
pub const MAX_POOL_BINDINGS: u32 = 1_000_000;
const RECORD_KEY: i32 = 1;
const MAX_SETTINGS_JSON_BYTES: usize = 512;
const OPERATION: &str = "pool_history_retention";
const TABLE: &str = "pool_history_retention_settings";

#[derive(QueryableByName)]
struct SettingsRow {
    #[diesel(sql_type = BigInt)]
    terminal_run_age_ms: i64,
    #[diesel(sql_type = BigInt)]
    max_terminal_runs: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    binding_age_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    max_bindings: Option<i64>,
    #[diesel(sql_type = BigInt)]
    capacity_sample_limit: i64,
}

fn invalid() -> Error {
    Error::AgentHistory { reason: AgentHistoryRejection::InvalidRetentionSettings }
}

fn unavailable() -> Error {
    Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable }
}

pub fn validate(settings: PoolHistoryRetentionSettings) -> Result<PoolHistoryRetentionSettings> {
    if settings.terminal_run_age_ms <= 0
        || settings.terminal_run_age_ms > MAX_HISTORY_AGE_MS
        || settings.max_terminal_runs == 0
        || settings.max_terminal_runs > MAX_TERMINAL_RUNS
        || settings.binding_age_ms.is_some_and(|age| age <= 0 || age > MAX_HISTORY_AGE_MS)
        || settings.max_bindings.is_some_and(|count| count == 0 || count > MAX_POOL_BINDINGS)
        || settings.capacity_sample_limit == 0
        || settings.capacity_sample_limit > MAX_POOL_CAPACITY_SAMPLE_LIMIT
    {
        return Err(invalid());
    }
    Ok(settings)
}

pub(crate) fn load_on_connection(
    connection: &mut diesel::SqliteConnection,
) -> Result<PoolHistoryRetentionSettings> {
    Ok(match load_optional_on_connection(connection)? {
        Some(settings) => settings,
        None => DEFAULT_POOL_HISTORY_RETENTION,
    })
}

pub(crate) fn load_optional_on_connection(
    connection: &mut diesel::SqliteConnection,
) -> Result<Option<PoolHistoryRetentionSettings>> {
    let rows: Vec<SettingsRow> = diesel::sql_query(
        "SELECT terminal_run_age_ms, max_terminal_runs, binding_age_ms, max_bindings, capacity_sample_limit FROM pool_history_retention_settings",
    )
    .load(connection)
    .map_err(|_| unavailable())?;
    if rows.len() > 1 {
        return Err(unavailable());
    }
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    let settings = PoolHistoryRetentionSettings {
        terminal_run_age_ms: row.terminal_run_age_ms,
        max_terminal_runs: u32::try_from(row.max_terminal_runs).map_err(|_| unavailable())?,
        binding_age_ms: row.binding_age_ms,
        max_bindings: row.max_bindings.map(u32::try_from).transpose().map_err(|_| unavailable())?,
        capacity_sample_limit: u32::try_from(row.capacity_sample_limit)
            .map_err(|_| unavailable())?,
    };
    validate(settings).map(Some).map_err(|_| unavailable())
}

impl SqlStore {
    pub fn load_pool_history_retention(&self) -> Result<PoolHistoryRetentionSettings> {
        self.call_blocking(load_on_connection)
    }

    pub fn set_pool_history_retention(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<PoolHistoryRetentionSettings> {
        let settings = validate(settings)?;
        self.call_blocking(move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                diesel::sql_query(
                    "INSERT INTO pool_history_retention_settings (singleton, terminal_run_age_ms, max_terminal_runs, binding_age_ms, max_bindings, capacity_sample_limit) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(singleton) DO UPDATE SET terminal_run_age_ms = excluded.terminal_run_age_ms, max_terminal_runs = excluded.max_terminal_runs, binding_age_ms = excluded.binding_age_ms, max_bindings = excluded.max_bindings, capacity_sample_limit = excluded.capacity_sample_limit",
                )
                .bind::<Integer, _>(RECORD_KEY)
                .bind::<BigInt, _>(settings.terminal_run_age_ms)
                .bind::<BigInt, _>(i64::from(settings.max_terminal_runs))
                .bind::<Nullable<BigInt>, _>(settings.binding_age_ms)
                .bind::<Nullable<BigInt>, _>(settings.max_bindings.map(i64::from))
                .bind::<BigInt, _>(i64::from(settings.capacity_sample_limit))
                .execute(connection)
                .map_err(|_| unavailable())?;
                Ok(settings)
            })
        })
    }

    pub fn set_pool_history_retention_json(
        &self,
        value: String,
    ) -> Result<PoolHistoryRetentionSettings> {
        if value.len() > MAX_SETTINGS_JSON_BYTES {
            return Err(invalid());
        }
        let settings = serde_json::from_str(&value).map_err(|_| invalid())?;
        self.set_pool_history_retention(settings)
    }
}
