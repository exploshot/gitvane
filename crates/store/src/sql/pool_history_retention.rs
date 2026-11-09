use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_history::{
    PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus,
};

use crate::agent_records::StoredPoolHistoryRetention;
use crate::engine::{POOL_HISTORY_RETENTION, Record, RecordKey, Snapshot, WriteSet};
use crate::sql::model_account_pool::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, MAX_POOL_CAPACITY_SAMPLE_LIMIT,
};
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
const PENDING: &str = "pending";
const COMPLETED: &str = "completed";
const FAILED: &str = "failed";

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

fn record_key() -> RecordKey {
    RecordKey::new()
}

pub(crate) fn load_optional(snapshot: &Snapshot) -> Result<Option<PoolHistoryRetentionSettings>> {
    load_record(snapshot)?.map(|record| settings_from_row(&record.value)).transpose()
}

pub(crate) fn load_settings(snapshot: &Snapshot) -> Result<PoolHistoryRetentionSettings> {
    Ok(match load_optional(snapshot)? {
        Some(settings) => settings,
        None => DEFAULT_POOL_HISTORY_RETENTION,
    })
}

pub(crate) fn load_record(
    snapshot: &Snapshot,
) -> Result<Option<Record<StoredPoolHistoryRetention>>> {
    snapshot.get(&POOL_HISTORY_RETENTION, &record_key())
}

fn settings_from_row(row: &StoredPoolHistoryRetention) -> Result<PoolHistoryRetentionSettings> {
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

fn sweep_from_row(row: &StoredPoolHistoryRetention) -> Result<PoolHistoryRetentionSweepStatus> {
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

fn with_settings(
    settings: PoolHistoryRetentionSettings,
    previous: Option<&StoredPoolHistoryRetention>,
) -> StoredPoolHistoryRetention {
    StoredPoolHistoryRetention {
        terminal_run_age_ms: settings.terminal_run_age_ms,
        max_terminal_runs: i64::from(settings.max_terminal_runs),
        binding_age_ms: settings.binding_age_ms,
        max_bindings: settings.max_bindings.map(i64::from),
        capacity_sample_limit: i64::from(settings.capacity_sample_limit),
        sweep_generation: previous.map_or(0, |row| row.sweep_generation),
        sweep_status: previous.map_or_else(|| COMPLETED.to_owned(), |row| row.sweep_status.clone()),
        sweep_failure_reason: previous.and_then(|row| row.sweep_failure_reason.clone()),
    }
}

fn put_row(snapshot: &Snapshot, row: &StoredPoolHistoryRetention) -> Result<WriteSet> {
    let version = snapshot.version(&POOL_HISTORY_RETENTION, &record_key())?;
    let mut writes = WriteSet::new();
    writes.put_if(&POOL_HISTORY_RETENTION, &record_key(), version, row)?;
    Ok(writes)
}

fn finish_sweep(
    snapshot: &Snapshot,
    generation: i64,
    status: &str,
    reason: &Option<String>,
    only_pending: bool,
) -> Result<WriteSet> {
    let Some(record) = load_record(snapshot)? else {
        return if only_pending { Ok(WriteSet::new()) } else { Err(unavailable()) };
    };
    let matches = record.value.sweep_generation == generation
        && (!only_pending || record.value.sweep_status == PENDING);
    if !matches {
        return if only_pending { Ok(WriteSet::new()) } else { Err(unavailable()) };
    }
    let mut row = record.value;
    row.sweep_status = status.to_owned();
    row.sweep_failure_reason.clone_from(reason);
    put_row(snapshot, &row)
}

impl SqlStore {
    pub fn load_pool_history_retention_outcome(&self) -> Result<PoolHistoryRetentionOutcome> {
        let durable = self.durable_handle();
        self.read_blocking(move |_| {
            let Some(record) = load_record(&durable.snapshot()?)? else {
                return Ok(PoolHistoryRetentionOutcome {
                    settings: DEFAULT_POOL_HISTORY_RETENTION,
                    sweep: PoolHistoryRetentionSweepStatus::Completed,
                });
            };
            let sweep = sweep_from_row(&record.value)?;
            Ok(PoolHistoryRetentionOutcome { settings: settings_from_row(&record.value)?, sweep })
        })
    }

    pub fn pending_pool_history_retention_generation(&self) -> Result<Option<u64>> {
        let durable = self.durable_handle();
        self.read_blocking(move |_| {
            let Some(record) = load_record(&durable.snapshot()?)? else {
                return Ok(None);
            };
            if sweep_from_row(&record.value)? != PoolHistoryRetentionSweepStatus::Pending {
                return Ok(None);
            }
            Ok(Some(u64::try_from(record.value.sweep_generation).map_err(|_| unavailable())?))
        })
    }

    pub fn begin_pool_history_retention_sweep(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<(PoolHistoryRetentionSettings, u64)> {
        let settings = validate(settings)?;
        let durable = self.durable_handle();
        self.maintenance_blocking(payload_bytes_of(&settings)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let previous = load_record(snapshot)?;
                let mut row =
                    with_settings(settings, previous.as_ref().map(|record| &record.value));
                if row.sweep_generation == i64::MAX {
                    return Err(unavailable());
                }
                row.sweep_generation += 1;
                row.sweep_status = PENDING.to_owned();
                row.sweep_failure_reason = None;
                let generation = u64::try_from(row.sweep_generation).map_err(|_| unavailable())?;
                Ok((put_row(snapshot, &row)?, (settings, generation)))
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
        let durable = self.durable_handle();
        self.maintenance_blocking(payload_bytes_of(&(&generation, &reason, &status))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                Ok((finish_sweep(snapshot, generation, status, &reason, false)?, ()))
            })
        })
    }

    pub fn finish_pending_pool_history_retention_sweep(
        &self,
        generation: u64,
        status: PoolHistoryRetentionSweepStatus,
    ) -> Result<()> {
        let generation = i64::try_from(generation).map_err(|_| unavailable())?;
        let (status, reason) = sweep_status_fields(status);
        let durable = self.durable_handle();
        self.maintenance_blocking(payload_bytes_of(&(&generation, &reason, &status))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                Ok((finish_sweep(snapshot, generation, status, &reason, true)?, ()))
            })
        })
    }

    pub fn load_pool_history_retention(&self) -> Result<PoolHistoryRetentionSettings> {
        let durable = self.durable_handle();
        self.read_blocking(move |_| load_settings(&durable.snapshot()?))
    }

    pub fn set_pool_history_retention(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<PoolHistoryRetentionSettings> {
        let settings = validate(settings)?;
        let durable = self.durable_handle();
        self.write_blocking(payload_bytes_of(&settings)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let previous = load_record(snapshot)?;
                let row = with_settings(settings, previous.as_ref().map(|record| &record.value));
                Ok((put_row(snapshot, &row)?, settings))
            })
        })
    }
}
