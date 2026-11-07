use diesel::prelude::*;
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus,
};

use crate::sql::error::{map_backend_error, write_transaction};
use crate::sql::model_account_pool::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_CAPACITY_SAMPLE_LIMIT,
};
use crate::sql::schema::pool_history_retention_settings;
use crate::sql::worker::{SqlStore, payload_bytes_of};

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
const OPERATION: &str = "pool_history_retention";
const TABLE: &str = "pool_history_retention_settings";
const PENDING: &str = "pending";
const COMPLETED: &str = "completed";
const FAILED: &str = "failed";
const EXPECTED_SWEEP_ROWS: usize = 1;

#[derive(Queryable, Selectable)]
#[diesel(table_name = pool_history_retention_settings)]
struct SettingsRow {
    #[diesel(column_name = singleton)]
    _singleton: i32,
    terminal_run_age_ms: i64,
    max_terminal_runs: i64,
    binding_age_ms: Option<i64>,
    max_bindings: Option<i64>,
    capacity_sample_limit: i64,
    sweep_generation: i64,
    sweep_status: String,
    sweep_failure_reason: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = pool_history_retention_settings)]
#[diesel(treat_none_as_default_value = false)]
struct NewSettingsRow {
    singleton: i32,
    terminal_run_age_ms: i64,
    max_terminal_runs: i64,
    binding_age_ms: Option<i64>,
    max_bindings: Option<i64>,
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
    load_optional_row(connection)?.map(settings_from_row).transpose()
}

fn load_optional_row(connection: &mut diesel::SqliteConnection) -> Result<Option<SettingsRow>> {
    let rows: Vec<SettingsRow> = pool_history_retention_settings::table
        .select(SettingsRow::as_select())
        .load(connection)
        .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
    if rows.len() > 1 {
        return Err(unavailable());
    }
    Ok(rows.into_iter().next())
}

fn settings_from_row(row: SettingsRow) -> Result<PoolHistoryRetentionSettings> {
    let settings = PoolHistoryRetentionSettings {
        terminal_run_age_ms: row.terminal_run_age_ms,
        max_terminal_runs: u32::try_from(row.max_terminal_runs).map_err(|_| unavailable())?,
        binding_age_ms: row.binding_age_ms,
        max_bindings: row.max_bindings.map(u32::try_from).transpose().map_err(|_| unavailable())?,
        capacity_sample_limit: u32::try_from(row.capacity_sample_limit)
            .map_err(|_| unavailable())?,
    };
    validate(settings).map_err(|_| unavailable())
}

fn sweep_from_row(row: &SettingsRow) -> Result<PoolHistoryRetentionSweepStatus> {
    match (row.sweep_status.as_str(), row.sweep_failure_reason.as_ref()) {
        (PENDING, None) => Ok(PoolHistoryRetentionSweepStatus::Pending),
        (COMPLETED, None) => Ok(PoolHistoryRetentionSweepStatus::Completed),
        (FAILED, Some(reason)) => {
            Ok(PoolHistoryRetentionSweepStatus::Failed { reason: reason.clone() })
        }
        _ => Err(unavailable()),
    }
}

fn sweep_status_fields(status: PoolHistoryRetentionSweepStatus) -> (&'static str, Option<String>) {
    match status {
        PoolHistoryRetentionSweepStatus::Pending => (PENDING, None),
        PoolHistoryRetentionSweepStatus::Completed => (COMPLETED, None),
        PoolHistoryRetentionSweepStatus::Failed { reason } => (FAILED, Some(reason)),
    }
}

fn write_settings_on_connection(
    connection: &mut diesel::SqliteConnection,
    settings: PoolHistoryRetentionSettings,
) -> Result<()> {
    let row = NewSettingsRow {
        singleton: RECORD_KEY,
        terminal_run_age_ms: settings.terminal_run_age_ms,
        max_terminal_runs: i64::from(settings.max_terminal_runs),
        binding_age_ms: settings.binding_age_ms,
        max_bindings: settings.max_bindings.map(i64::from),
        capacity_sample_limit: i64::from(settings.capacity_sample_limit),
    };
    diesel::insert_into(pool_history_retention_settings::table)
        .values(&row)
        .on_conflict(pool_history_retention_settings::singleton)
        .do_update()
        .set((
            pool_history_retention_settings::terminal_run_age_ms.eq(row.terminal_run_age_ms),
            pool_history_retention_settings::max_terminal_runs.eq(row.max_terminal_runs),
            pool_history_retention_settings::binding_age_ms.eq(row.binding_age_ms),
            pool_history_retention_settings::max_bindings.eq(row.max_bindings),
            pool_history_retention_settings::capacity_sample_limit.eq(row.capacity_sample_limit),
        ))
        .execute(connection)
        .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
    Ok(())
}

impl SqlStore {
    pub fn load_pool_history_retention_outcome(&self) -> Result<PoolHistoryRetentionOutcome> {
        self.read_blocking(|connection| {
            let Some(row) = load_optional_row(connection)? else {
                return Ok(PoolHistoryRetentionOutcome {
                    settings: DEFAULT_POOL_HISTORY_RETENTION,
                    sweep: PoolHistoryRetentionSweepStatus::Completed,
                });
            };
            let sweep = sweep_from_row(&row)?;
            Ok(PoolHistoryRetentionOutcome { settings: settings_from_row(row)?, sweep })
        })
    }

    pub fn pending_pool_history_retention_generation(&self) -> Result<Option<u64>> {
        self.read_blocking(|connection| {
            let Some(row) = load_optional_row(connection)? else {
                return Ok(None);
            };
            if sweep_from_row(&row)? != PoolHistoryRetentionSweepStatus::Pending {
                return Ok(None);
            }
            Ok(Some(u64::try_from(row.sweep_generation).map_err(|_| unavailable())?))
        })
    }

    pub fn begin_pool_history_retention_sweep(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<(PoolHistoryRetentionSettings, u64)> {
        let settings = validate(settings)?;
        self.maintenance_blocking(payload_bytes_of(&settings)?, move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                write_settings_on_connection(connection, settings)?;
                let changed = diesel::update(
                    pool_history_retention_settings::table
                        .find(RECORD_KEY)
                        .filter(pool_history_retention_settings::sweep_generation.lt(i64::MAX)),
                )
                .set((
                    pool_history_retention_settings::sweep_generation
                        .eq(pool_history_retention_settings::sweep_generation + 1),
                    pool_history_retention_settings::sweep_status.eq(PENDING),
                    pool_history_retention_settings::sweep_failure_reason.eq(None::<String>),
                ))
                .execute(connection)
                .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
                if changed != EXPECTED_SWEEP_ROWS {
                    return Err(unavailable());
                }
                let row = load_optional_row(connection)?.ok_or_else(unavailable)?;
                let generation = u64::try_from(row.sweep_generation).map_err(|_| unavailable())?;
                Ok((settings, generation))
            })
        })
    }

    pub fn finish_pool_history_retention_sweep(
        &self,
        generation: u64,
        status: PoolHistoryRetentionSweepStatus,
    ) -> Result<()> {
        let generation = i64::try_from(generation).map_err(|_| unavailable())?;
        let (status, reason) = sweep_status_fields(status);
        self.maintenance_blocking(
            payload_bytes_of(&(&generation, &reason, &status))?,
            move |connection| {
                let changed = diesel::update(
                    pool_history_retention_settings::table
                        .find(RECORD_KEY)
                        .filter(pool_history_retention_settings::sweep_generation.eq(generation)),
                )
                .set((
                    pool_history_retention_settings::sweep_status.eq(status),
                    pool_history_retention_settings::sweep_failure_reason.eq(reason),
                ))
                .execute(connection)
                .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
                if changed != EXPECTED_SWEEP_ROWS {
                    return Err(unavailable());
                }
                Ok(())
            },
        )
    }

    pub fn finish_pending_pool_history_retention_sweep(
        &self,
        generation: u64,
        status: PoolHistoryRetentionSweepStatus,
    ) -> Result<()> {
        let generation = i64::try_from(generation).map_err(|_| unavailable())?;
        let (status, reason) = sweep_status_fields(status);
        self.maintenance_blocking(
            payload_bytes_of(&(&generation, &reason, &status))?,
            move |connection| {
                diesel::update(
                    pool_history_retention_settings::table
                        .find(RECORD_KEY)
                        .filter(pool_history_retention_settings::sweep_generation.eq(generation))
                        .filter(pool_history_retention_settings::sweep_status.eq(PENDING)),
                )
                .set((
                    pool_history_retention_settings::sweep_status.eq(status),
                    pool_history_retention_settings::sweep_failure_reason.eq(reason),
                ))
                .execute(connection)
                .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
                Ok(())
            },
        )
    }

    pub fn load_pool_history_retention(&self) -> Result<PoolHistoryRetentionSettings> {
        self.read_blocking(load_on_connection)
    }

    pub fn set_pool_history_retention(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<PoolHistoryRetentionSettings> {
        let settings = validate(settings)?;
        self.write_blocking(payload_bytes_of(&settings)?, move |connection| {
            write_transaction(connection, OPERATION, TABLE, |connection| {
                write_settings_on_connection(connection, settings)?;
                Ok(settings)
            })
        })
    }
}
