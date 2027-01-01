use std::{
    fs::{self, File},
    io,
    path::{self, Path, PathBuf},
};

use redb::{ConcurrencyMode, Database, DatabaseError, ReadableDatabase};
use shared_errors::Error;

use super::{
    agent_records_migration::upgrade_agent_records,
    agent_run_choice_migration::introduce_agent_run_choices,
    automatic_fetch_choice_migration::introduce_automatic_fetch_choices,
    automatic_review_migration::introduce_automatic_reviews,
    bus_thread_index_migration::backfill_bus_thread_index,
    committer::begin_immediate,
    confirmed_lfs_addresses_migration::introduce_confirmed_lfs_addresses,
    confirmed_lore_hosts_migration::introduce_confirmed_lore_hosts,
    dependency_inventory_migration::clear_dependency_inventory,
    dependency_policy_migration::migrate_dependency_policies,
    flow_execution_runs_migration::record_flow_node_runs,
    issue_cache_migration::clear_retired_issue_caches,
    jira_progress_window_migration::append_default_jira_progress_window,
    keyspace::RecordKey,
    late_review_delivery_migration::introduce_late_review_deliveries,
    mcp_approval_time_migration::append_absent_mcp_approval_time,
    multiplan_goal_migration::append_absent_multiplan_goal,
    peer_metrics::PeerDirectory,
    preview_place_migration::introduce_preview_places,
    preview_setup_migration::introduce_preview_setups,
    pull_request_conflict_attempts_migration::append_zero_conflict_attempts,
    pull_request_refresh_facts_migration::backfill_pull_request_refresh_facts,
    pull_request_snapshot_body_bytes_migration::backfill_pull_request_snapshot_body_bytes,
    pull_request_snapshot_checks_migration::clear_pull_request_checks,
    pull_request_snapshot_manifest_migration::upgrade_pull_request_snapshot_manifests,
    registry::FORMAT_VERSION,
    repository_settings_migration::migrate_repository_settings,
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, EngineTable, typed_record, write_format_version},
    team_trusted_devices_migration::clear_team_trusted_devices,
    transfer,
};
use crate::{
    error::{store_err, store_failure},
    sql::{PullRequestFilterView, StoredPullRequest, network_mount::is_local_filesystem},
};

pub const ENGINE_FORMAT: u32 = 33;
pub(super) const MIN_ENGINE_FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFormat {
    pub number: u32,
    pub same_layout_through: u32,
}

impl FileFormat {
    pub const fn exact(number: u32) -> Self {
        Self { number, same_layout_through: number }
    }
}

const BACKUP_SUFFIX: &str = ".bak";
const BACKUP_STAGING_SUFFIX: &str = ".backup.partial";
const FORMAT_MARKER_SUFFIX: &str = ".format";
const HOLDERS_UNKNOWN: &str = "who holds the store could not be read";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationBackup {
    Retain,
    Skip,
}

pub type MigrationStep = fn(&mut EngineTable<'_>) -> Result<(), Error>;

pub(super) const MIGRATION_STEPS: &[MigrationStep] = &[
    migrate_repository_settings,
    clear_dependency_inventory,
    migrate_dependency_policies,
    clear_dependency_inventory,
    clear_dependency_inventory,
    clear_dependency_inventory,
    clear_dependency_inventory,
    clear_dependency_inventory,
    clear_dependency_inventory,
    clear_dependency_inventory,
    backfill_pull_request_refresh_facts::<PullRequestFilterView>,
    append_absent_multiplan_goal,
    record_flow_node_runs,
    backfill_bus_thread_index,
    append_zero_conflict_attempts,
    upgrade_pull_request_snapshot_manifests,
    backfill_pull_request_snapshot_body_bytes,
    clear_retired_issue_caches,
    append_default_jira_progress_window,
    clear_team_trusted_devices,
    upgrade_agent_records,
    backfill_pull_request_refresh_facts::<StoredPullRequest>,
    clear_pull_request_checks,
    introduce_agent_run_choices,
    append_absent_mcp_approval_time,
    introduce_late_review_deliveries,
    introduce_automatic_reviews,
    introduce_confirmed_lfs_addresses,
    introduce_preview_places,
    introduce_automatic_fetch_choices,
    introduce_preview_setups,
    introduce_confirmed_lore_hosts,
];

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(BACKUP_SUFFIX);
    PathBuf::from(name)
}

pub fn backup_staging_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(BACKUP_STAGING_SUFFIX);
    PathBuf::from(name)
}

pub(crate) fn format_marker_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(FORMAT_MARKER_SUFFIX);
    PathBuf::from(name)
}

pub(super) fn record_format_marker(path: &Path, format: u32) -> Result<(), Error> {
    fs::write(format_marker_path(path), format.to_string())
        .map_err(store_err("write", ENGINE_SUBJECT))
}

pub(super) fn open_database(path: &Path, mode: ConcurrencyMode) -> Result<Database, Error> {
    Database::builder().set_concurrency_mode(mode).create(path).map_err(open_error)
}

fn open_error(error: DatabaseError) -> Error {
    match error {
        DatabaseError::DatabaseAlreadyOpen => {
            Error::StoreBusy { operation: "open", table: ENGINE_SUBJECT.to_owned() }
        }
        other => store_failure("open", ENGINE_SUBJECT, &other.to_string()),
    }
}

pub(super) fn refuse_network_filesystem(path: &Path) -> Result<(), Error> {
    let location = resolved_location(path).map_err(store_err("resolve", ENGINE_SUBJECT))?;
    if is_local_filesystem(&location).map_err(store_err("statfs", ENGINE_SUBJECT))? {
        Ok(())
    } else {
        Err(Error::StoreNetworkFilesystem { path: location.display().to_string() })
    }
}

fn resolved_location(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => fs::canonicalize(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::canonicalize(containing_directory(path)?)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn containing_directory(path: &Path) -> io::Result<PathBuf> {
    path::absolute(path)?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

pub(super) fn refuse_newer_format(path: &Path, format: FileFormat) -> Result<(), Error> {
    match probe_engine_format(path)? {
        Some(found) if found > format.same_layout_through => {
            Err(Error::Migration { version_found: found, version_expected: format.number })
        }
        Some(_) | None => Ok(()),
    }
}

pub fn stored_engine_format(path: &Path) -> Result<Option<u32>, Error> {
    if !holds_records(path)? {
        return Ok(None);
    }
    match fs::read_to_string(format_marker_path(path)) {
        Ok(text) => text
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| store_failure("read", ENGINE_SUBJECT, "format marker invalid")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => probe_engine_format(path),
        Err(error) => Err(store_err("read", ENGINE_SUBJECT)(error)),
    }
}

fn probe_engine_format(path: &Path) -> Result<Option<u32>, Error> {
    if !holds_records(path)? {
        return Ok(None);
    }
    let probe = match Database::builder()
        .set_concurrency_mode(ConcurrencyMode::MultiWriter)
        .open_read_only(path)
    {
        Ok(probe) => probe,
        Err(DatabaseError::RepairAborted) => return Ok(None),
        Err(error) => return Err(open_error(error)),
    };
    stored_format(&probe)
}

fn holds_records(path: &Path) -> Result<bool, Error> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(store_err("open", ENGINE_SUBJECT)(error)),
    }
}

pub(super) fn stored_format(database: &impl ReadableDatabase) -> Result<Option<u32>, Error> {
    let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
    match transaction.open_table(ENGINE_RECORDS) {
        Ok(table) => {
            Ok(typed_record(&table, &FORMAT_VERSION, &RecordKey::new())?.map(|record| record.value))
        }
        Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
        Err(error) => Err(store_err("open_table", ENGINE_SUBJECT)(error)),
    }
}

pub(super) fn guard_format(database: &Database, target: u32) -> Result<(), Error> {
    match stored_format(database)? {
        Some(found) if found != target => {
            Err(Error::Migration { version_found: found, version_expected: target })
        }
        Some(_) | None => Ok(()),
    }
}

pub(super) fn relabel(database: &Database, format: FileFormat) -> Result<(), Error> {
    let transaction = begin_immediate(database)?;
    {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        write_format_version(&mut table, format.number)?;
    }
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))
}

pub(super) fn migrate(
    path: &Path,
    database: Database,
    target: u32,
    steps: &[MigrationStep],
    backup: MigrationBackup,
) -> Result<Database, Error> {
    database.close().map_err(store_err("close", ENGINE_SUBJECT))?;
    let exclusive = match open_database(path, ConcurrencyMode::ExclusiveWriter) {
        Err(busy @ Error::StoreBusy { .. }) => return Err(held_or_busy(path, target, busy)),
        opened => opened?,
    };
    if let Some(from) = stored_format(&exclusive)?.filter(|stored| *stored < target) {
        if backup == MigrationBackup::Retain {
            transfer::backup(&exclusive, &backup_staging_path(path), &backup_path(path))?;
        }
        let transaction = begin_immediate(&exclusive)?;
        {
            let mut table = transaction
                .open_table(ENGINE_RECORDS)
                .map_err(store_err("open_table", ENGINE_SUBJECT))?;
            for version in from..target {
                let index = version
                    .checked_sub(1)
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or(Error::Migration { version_found: version, version_expected: target })?;
                let step = steps.get(index).ok_or_else(|| {
                    store_failure("migrate", ENGINE_SUBJECT, "migration step missing")
                })?;
                step(&mut table)?;
            }
            write_format_version(&mut table, target)?;
        }
        transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    }
    exclusive.close().map_err(store_err("close", ENGINE_SUBJECT))?;
    open_database(path, ConcurrencyMode::MultiWriter)
}

fn held_or_busy(path: &Path, target: u32, busy: Error) -> Error {
    match older_holders(path, target) {
        Ok(Some(holders)) => Error::StoreHeldByOtherVersion { holders },
        Ok(None) => busy,
        Err(error) => {
            eprintln!("{HOLDERS_UNKNOWN}: {error}");
            busy
        }
    }
}

fn older_holders(path: &Path, target: u32) -> Result<Option<String>, Error> {
    let others = PeerDirectory::beside(path).other_programs()?;
    let outdated = probe_engine_format(path)?.is_some_and(|found| found < target);
    Ok((outdated && !others.is_empty()).then(|| others.join(", ")))
}

pub(super) fn sync_containing_directory(path: &Path, operation: &'static str) -> Result<(), Error> {
    containing_directory(path)
        .and_then(File::open)
        .and_then(|directory| directory.sync_all())
        .map_err(store_err(operation, ENGINE_SUBJECT))
}
