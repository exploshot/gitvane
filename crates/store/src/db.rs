use std::fs::File;
use std::path::Path;

use redb::{Database, ReadableTable, TableHandle, WriteTransaction};
use shared_errors::Error;

use crate::error::store_err;
use crate::schema::{
    ACCOUNT_REGISTRY_TABLE, AGENT_RUN_STATS_CACHE_TABLE, APP_SETTINGS_TABLE,
    AUTHORIZED_REPOSITORY_TABLE, BRANCH_HEALTH_CACHE_TABLE, CACHE_IDENTITY_TABLE,
    CI_INSIGHTS_CACHE_TABLE, COMMIT_GRAPH_CACHE_TABLE, COMMIT_NODE_CACHE_TABLE,
    COUPLING_CACHE_TABLE, GRAPH_DATE_CACHE_TABLE, GRAPH_HEAT_CACHE_TABLE, HISTORY_SIZE_CACHE_TABLE,
    META_TABLE, OWNERSHIP_GAPS_CACHE_TABLE, PREVIOUS_COMMIT_INDEX_BYTES,
    PREVIOUS_COMMIT_INDEX_LAYOUT, PREVIOUS_COMMIT_INDEX_META, PREVIOUS_COMMIT_INDEX_PIN_COVERAGE,
    PREVIOUS_COMMIT_INDEX_PIN_LAYOUT, PREVIOUS_COMMIT_INDEX_POSITIONS, PREVIOUS_COMMIT_INDEX_ROWS,
    PROVIDER_PROFILES_TABLE, REMOTE_DEPLOYMENT_CONSENT_TABLE, REPOSITORY_ACTIVITY_COMMITS,
    REPOSITORY_ACTIVITY_DAYS, REPOSITORY_ACTIVITY_LINE_META, REPOSITORY_ACTIVITY_LINE_STATS,
    REPOSITORY_ACTIVITY_META, REPOSITORY_ACTIVITY_RANK, REPOSITORY_CONFIGURATION_TABLE,
    SCHEMA_VERSION, SCHEMA_VERSION_KEY, TRACKER_BINDINGS_TABLE, TRACKER_CONNECTIONS_TABLE,
    WORKSPACE_SESSION_TABLE, WORKTREE_VIEW_STATE_TABLE,
};

pub type StoreHandle = Database;

pub(crate) enum CacheFileStatus {
    Open(StoreHandle),
    Active,
    Invalid,
}

const SCHEMA_VERSION_INITIAL: u32 = 1;
const SCHEMA_VERSION_CACHE_KEY_REBUILD: u32 = 2;
const SCHEMA_VERSION_WORKTREE_VIEW_STATE: u32 = 3;
const SCHEMA_VERSION_DURABLE_WORKSPACE: u32 = 4;
const SCHEMA_VERSION_IMMUTABLE_NODES: u32 = 5;
const SCHEMA_VERSION_PROVIDER_PROFILES: u32 = 6;
const SCHEMA_VERSION_AUTHORIZED_REPOSITORIES: u32 = 7;
const SCHEMA_VERSION_REMOTE_DEPLOYMENT_CONSENT: u32 = 8;
const SCHEMA_VERSION_REPOSITORY_CONFIGURATION: u32 = 9;
const SCHEMA_VERSION_ACCOUNT_REGISTRY: u32 = 10;
const SCHEMA_VERSION_ISSUE_TRACKERS: u32 = 11;
const SCHEMA_VERSION_CACHE_ONLY: u32 = 12;
const SCHEMA_VERSION_COMMIT_INDEX_V2: u32 = 13;
const SCHEMA_VERSION_COMMIT_INDEX_LAYOUT: u32 = 14;
const SCHEMA_VERSION_BRANCH_HEALTH: u32 = 15;
const SCHEMA_VERSION_COUPLING: u32 = 16;
const SCHEMA_VERSION_OWNERSHIP_GAPS: u32 = 17;
const SCHEMA_VERSION_HISTORY_SIZE_CACHE: u32 = 18;
const SCHEMA_VERSION_AGENT_RUN_STATS_CACHE: u32 = 19;
const SCHEMA_VERSION_ACTIVITY_LINE_META: u32 = 20;
const SCHEMA_VERSION_PREVIOUS_COMMIT_INDEX: u32 = 21;
const SCHEMA_VERSION_CONTENT_ADDRESSED_INDEX: u32 = 22;
const SCHEMA_VERSION_LINE_STATISTICS: u32 = 23;
const SCHEMA_VERSION_ROW_ORIGIN: u32 = 24;
const LIST_TABLES_OPERATION: &str = "list_tables";
const MISSING_SCHEMA_OPERATION: &str = "missing_schema_version";
const MISSING_SCHEMA_DETAIL: &str =
    "nonempty store has no schema version; recovery requires review";
const LEGACY_DURABLE_MIGRATION_OPERATION: &str = "legacy_durable_migration";
const LEGACY_DURABLE_MIGRATION_DETAIL: &str =
    "legacy durable state must be imported into SQLite before cache schema upgrade";

pub fn open_in_memory() -> Result<StoreHandle, Error> {
    let database = Database::builder()
        .create_with_backend(redb::backends::InMemoryBackend::new())
        .map_err(store_err("create_in_memory", META_TABLE.name()))?;
    ensure_schema_version(&database)?;
    Ok(database)
}

pub fn open_or_create(path: &Path) -> Result<StoreHandle, Error> {
    let database = Database::create(path).map_err(store_err("create", META_TABLE.name()))?;
    ensure_schema_version(&database)?;
    Ok(database)
}

pub(crate) fn open_file(file: File) -> Result<StoreHandle, Error> {
    Database::builder().create_file(file).map_err(store_err("open", META_TABLE.name()))
}

pub(crate) fn try_open_file(file: File) -> Result<CacheFileStatus, Error> {
    match Database::builder().create_file(file) {
        Ok(database) => Ok(CacheFileStatus::Open(database)),
        Err(redb::DatabaseError::DatabaseAlreadyOpen) => Ok(CacheFileStatus::Active),
        Err(redb::DatabaseError::Storage(redb::StorageError::Corrupted(_))) => {
            Ok(CacheFileStatus::Invalid)
        }
        Err(redb::DatabaseError::UpgradeRequired(_)) => Ok(CacheFileStatus::Invalid),
        Err(redb::DatabaseError::Storage(redb::StorageError::Io(error)))
            if is_foreign_content(&error) =>
        {
            Ok(CacheFileStatus::Invalid)
        }
        Err(error) => Err(store_err("open", META_TABLE.name())(error)),
    }
}

fn is_foreign_content(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof)
}

pub(crate) fn open_cache_file(file: File) -> Result<StoreHandle, Error> {
    let database = open_file(file)?;
    ensure_schema_version(&database)?;
    Ok(database)
}

pub(crate) fn ensure_cache_schema(database: &Database) -> Result<(), Error> {
    ensure_schema_version(database)
}

pub fn open_for_durable_migration(path: &Path) -> Result<StoreHandle, Error> {
    Database::create(path).map_err(store_err("create", META_TABLE.name()))
}

fn ensure_schema_version(database: &Database) -> Result<(), Error> {
    let write_txn = database.begin_write().map_err(store_err("begin_write", META_TABLE.name()))?;

    let existing_tables = write_txn
        .list_tables()
        .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
        .count()
        + write_txn
            .list_multimap_tables()
            .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
            .count();

    let version_found = {
        let table =
            write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
        table
            .get(SCHEMA_VERSION_KEY)
            .map_err(store_err("get", META_TABLE.name()))?
            .map(|guard| guard.value())
    };

    match version_found {
        None if existing_tables == 0 => set_schema_version(&write_txn, SCHEMA_VERSION)?,
        None => {
            return Err(Error::Store {
                operation: MISSING_SCHEMA_OPERATION,
                table: META_TABLE.name().to_string(),
                detail: MISSING_SCHEMA_DETAIL.to_string(),
            });
        }
        Some(found) if found == SCHEMA_VERSION => {}
        Some(found) if found <= SCHEMA_VERSION_ISSUE_TRACKERS => {
            return Err(Error::Store {
                operation: LEGACY_DURABLE_MIGRATION_OPERATION,
                table: META_TABLE.name().to_string(),
                detail: LEGACY_DURABLE_MIGRATION_DETAIL.to_string(),
            });
        }
        Some(found) => migrate(&write_txn, found, SCHEMA_VERSION)?,
    }

    write_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    write_txn
        .open_table(COMMIT_NODE_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(CI_INSIGHTS_CACHE_TABLE)
        .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(BRANCH_HEALTH_CACHE_TABLE)
        .map_err(store_err("open_table", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    write_txn
        .open_table(OWNERSHIP_GAPS_CACHE_TABLE)
        .map_err(store_err("open_table", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(COUPLING_CACHE_TABLE)
        .map_err(store_err("open_table", COUPLING_CACHE_TABLE.name()))?;
    write_txn
        .open_table(GRAPH_DATE_CACHE_TABLE)
        .map_err(store_err("open_table", GRAPH_DATE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(GRAPH_HEAT_CACHE_TABLE)
        .map_err(store_err("open_table", GRAPH_HEAT_CACHE_TABLE.name()))?;
    write_txn
        .open_table(HISTORY_SIZE_CACHE_TABLE)
        .map_err(store_err("open_table", HISTORY_SIZE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(CACHE_IDENTITY_TABLE)
        .map_err(store_err("open_table", CACHE_IDENTITY_TABLE.name()))?;
    write_txn
        .open_table(AGENT_RUN_STATS_CACHE_TABLE)
        .map_err(store_err("open_table", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_META)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_STATS)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_STATS.name()))?;
    write_txn
        .open_table(crate::schema::REPOSITORY_ACTIVITY_RANK)
        .map_err(store_err("open_table", crate::schema::REPOSITORY_ACTIVITY_RANK.name()))?;
    write_txn
        .open_table(crate::schema::COMMIT_INDEX_ROW_ORDER)
        .map_err(store_err("open_table", crate::schema::COMMIT_INDEX_ROW_ORDER.name()))?;
    crate::cache_retention::initialize(&write_txn)?;
    write_txn.commit().map_err(store_err("commit", META_TABLE.name()))?;
    Ok(())
}

fn migrate(write_txn: &WriteTransaction, from: u32, to: u32) -> Result<(), Error> {
    let mut reached = from;
    while reached < to {
        reached = match reached {
            SCHEMA_VERSION_INITIAL => migrate_to_cache_key_rebuild(write_txn)?,
            SCHEMA_VERSION_CACHE_KEY_REBUILD => migrate_to_worktree_view_state(write_txn)?,
            SCHEMA_VERSION_WORKTREE_VIEW_STATE => migrate_to_durable_workspace(write_txn)?,
            SCHEMA_VERSION_DURABLE_WORKSPACE => migrate_to_immutable_nodes(write_txn)?,
            SCHEMA_VERSION_IMMUTABLE_NODES => migrate_to_provider_profiles(write_txn)?,
            SCHEMA_VERSION_PROVIDER_PROFILES => migrate_to_authorized_repositories(write_txn)?,
            SCHEMA_VERSION_AUTHORIZED_REPOSITORIES => {
                migrate_to_remote_deployment_consent(write_txn)?
            }
            SCHEMA_VERSION_REMOTE_DEPLOYMENT_CONSENT => {
                migrate_to_repository_configuration(write_txn)?
            }
            SCHEMA_VERSION_REPOSITORY_CONFIGURATION => migrate_to_account_registry(write_txn)?,
            SCHEMA_VERSION_ACCOUNT_REGISTRY => {
                create_tracker_tables(write_txn)?;
                SCHEMA_VERSION_ISSUE_TRACKERS
            }
            SCHEMA_VERSION_ISSUE_TRACKERS => SCHEMA_VERSION_CACHE_ONLY,
            SCHEMA_VERSION_CACHE_ONLY => {
                write_txn
                    .open_table(CACHE_IDENTITY_TABLE)
                    .map_err(store_err("open_table", CACHE_IDENTITY_TABLE.name()))?;
                SCHEMA_VERSION_COMMIT_INDEX_V2
            }
            SCHEMA_VERSION_COMMIT_INDEX_V2 => {
                drop_previous_commit_index(write_txn)?;
                SCHEMA_VERSION_COMMIT_INDEX_LAYOUT
            }
            SCHEMA_VERSION_COMMIT_INDEX_LAYOUT => {
                write_txn
                    .open_table(BRANCH_HEALTH_CACHE_TABLE)
                    .map_err(store_err("open_table", BRANCH_HEALTH_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_BRANCH_HEALTH
            }
            SCHEMA_VERSION_BRANCH_HEALTH => {
                write_txn
                    .open_table(COUPLING_CACHE_TABLE)
                    .map_err(store_err("open_table", COUPLING_CACHE_TABLE.name()))?;
                write_txn
                    .open_table(GRAPH_DATE_CACHE_TABLE)
                    .map_err(store_err("open_table", GRAPH_DATE_CACHE_TABLE.name()))?;
                write_txn
                    .open_table(GRAPH_HEAT_CACHE_TABLE)
                    .map_err(store_err("open_table", GRAPH_HEAT_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_COUPLING
            }
            SCHEMA_VERSION_COUPLING => {
                write_txn
                    .open_table(OWNERSHIP_GAPS_CACHE_TABLE)
                    .map_err(store_err("open_table", OWNERSHIP_GAPS_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_OWNERSHIP_GAPS
            }
            SCHEMA_VERSION_OWNERSHIP_GAPS => {
                let ownership_table_exists = write_txn
                    .list_tables()
                    .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
                    .any(|table| table.name() == OWNERSHIP_GAPS_CACHE_TABLE.name());
                let legacy_kind_two_table = if ownership_table_exists {
                    OWNERSHIP_GAPS_CACHE_TABLE
                } else {
                    CI_INSIGHTS_CACHE_TABLE
                };
                crate::cache_retention::clear_kind_in_table(
                    write_txn,
                    crate::cache_retention::OWNERSHIP_GAPS_CACHE_KIND,
                    legacy_kind_two_table,
                )?;
                crate::cache_retention::clear_kind(
                    write_txn,
                    crate::cache_retention::CI_INSIGHTS_CACHE_KIND,
                )?;
                write_txn
                    .open_table(CI_INSIGHTS_CACHE_TABLE)
                    .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_HISTORY_SIZE_CACHE
            }
            SCHEMA_VERSION_HISTORY_SIZE_CACHE => {
                write_txn
                    .open_table(HISTORY_SIZE_CACHE_TABLE)
                    .map_err(store_err("open_table", HISTORY_SIZE_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_AGENT_RUN_STATS_CACHE
            }
            SCHEMA_VERSION_AGENT_RUN_STATS_CACHE => {
                write_txn
                    .open_table(AGENT_RUN_STATS_CACHE_TABLE)
                    .map_err(store_err("open_table", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
                SCHEMA_VERSION_ACTIVITY_LINE_META
            }
            SCHEMA_VERSION_ACTIVITY_LINE_META => {
                write_txn
                    .open_table(REPOSITORY_ACTIVITY_LINE_META)
                    .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
                SCHEMA_VERSION_PREVIOUS_COMMIT_INDEX
            }
            SCHEMA_VERSION_PREVIOUS_COMMIT_INDEX => {
                drop_previous_commit_index(write_txn)?;
                SCHEMA_VERSION_CONTENT_ADDRESSED_INDEX
            }
            SCHEMA_VERSION_CONTENT_ADDRESSED_INDEX => {
                write_txn
                    .delete_table(REPOSITORY_ACTIVITY_LINE_META)
                    .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
                write_txn
                    .open_table(REPOSITORY_ACTIVITY_LINE_META)
                    .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
                write_txn
                    .open_table(REPOSITORY_ACTIVITY_LINE_STATS)
                    .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_STATS.name()))?;
                SCHEMA_VERSION_LINE_STATISTICS
            }
            SCHEMA_VERSION_LINE_STATISTICS => {
                write_txn.open_table(crate::schema::COMMIT_INDEX_ROW_ORIGIN).map_err(store_err(
                    "open_table",
                    crate::schema::COMMIT_INDEX_ROW_ORIGIN.name(),
                ))?;
                SCHEMA_VERSION_ROW_ORIGIN
            }
            SCHEMA_VERSION_ROW_ORIGIN => {
                rebuild_repository_activity(write_txn)?;
                crate::commit_index::migrate_commit_index_row_order(write_txn)?;
                SCHEMA_VERSION
            }
            _ => {
                return Err(Error::Migration { version_found: from, version_expected: to });
            }
        };
    }
    if reached != to {
        return Err(Error::Migration { version_found: from, version_expected: to });
    }
    set_schema_version(write_txn, to)
}

fn rebuild_repository_activity(write_txn: &WriteTransaction) -> Result<(), Error> {
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_COMMITS)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_COMMITS.name()))?;
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_DAYS)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_DAYS.name()))?;
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_RANK)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_RANK.name()))?;
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_META)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_META.name()))?;
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_LINE_META)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
    write_txn
        .delete_table(REPOSITORY_ACTIVITY_LINE_STATS)
        .map_err(store_err("delete_table", REPOSITORY_ACTIVITY_LINE_STATS.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_COMMITS)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_COMMITS.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_DAYS)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_DAYS.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_RANK)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_RANK.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_META)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_META.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_META)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_META.name()))?;
    write_txn
        .open_table(REPOSITORY_ACTIVITY_LINE_STATS)
        .map_err(store_err("open_table", REPOSITORY_ACTIVITY_LINE_STATS.name()))?;
    Ok(())
}

fn drop_previous_commit_index(write_txn: &WriteTransaction) -> Result<(), Error> {
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_ROWS)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_ROWS.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_META)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_META.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_BYTES)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_BYTES.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_POSITIONS)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_POSITIONS.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_LAYOUT)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_LAYOUT.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_PIN_LAYOUT)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_PIN_LAYOUT.name()))?;
    write_txn
        .delete_table(PREVIOUS_COMMIT_INDEX_PIN_COVERAGE)
        .map_err(store_err("delete_table", PREVIOUS_COMMIT_INDEX_PIN_COVERAGE.name()))?;
    Ok(())
}

pub(crate) fn prepare_legacy_durable_schema(
    write_txn: &WriteTransaction,
    from: u32,
) -> Result<(), Error> {
    if from > SCHEMA_VERSION_ISSUE_TRACKERS {
        return Err(Error::Migration { version_found: from, version_expected: SCHEMA_VERSION });
    }
    if from < SCHEMA_VERSION_ISSUE_TRACKERS {
        migrate(write_txn, from, SCHEMA_VERSION_ISSUE_TRACKERS)?;
    }
    write_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    write_txn
        .open_table(COMMIT_NODE_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_NODE_CACHE_TABLE.name()))?;
    write_txn
        .open_table(CI_INSIGHTS_CACHE_TABLE)
        .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
    crate::cache_retention::initialize(write_txn)?;
    Ok(())
}

fn migrate_to_cache_key_rebuild(write_txn: &WriteTransaction) -> Result<u32, Error> {
    let removed = write_txn
        .delete_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("delete_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    if !removed {
        return Err(Error::Store {
            operation: "delete_table",
            table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
            detail: "commit graph cache table is missing for schema migration".to_string(),
        });
    }
    write_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    Ok(SCHEMA_VERSION_CACHE_KEY_REBUILD)
}

fn migrate_to_worktree_view_state(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(WORKTREE_VIEW_STATE_TABLE)
        .map_err(store_err("open_table", WORKTREE_VIEW_STATE_TABLE.name()))?;
    Ok(SCHEMA_VERSION_WORKTREE_VIEW_STATE)
}

fn migrate_to_durable_workspace(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(APP_SETTINGS_TABLE)
        .map_err(store_err("open_table", APP_SETTINGS_TABLE.name()))?;
    write_txn
        .open_table(WORKSPACE_SESSION_TABLE)
        .map_err(store_err("open_table", WORKSPACE_SESSION_TABLE.name()))?;
    Ok(SCHEMA_VERSION_DURABLE_WORKSPACE)
}

fn migrate_to_immutable_nodes(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .delete_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("delete_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
    Ok(SCHEMA_VERSION_IMMUTABLE_NODES)
}

fn migrate_to_provider_profiles(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(PROVIDER_PROFILES_TABLE)
        .map_err(store_err("open_table", PROVIDER_PROFILES_TABLE.name()))?;
    Ok(SCHEMA_VERSION_PROVIDER_PROFILES)
}

fn migrate_to_authorized_repositories(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(AUTHORIZED_REPOSITORY_TABLE)
        .map_err(store_err("open_table", AUTHORIZED_REPOSITORY_TABLE.name()))?;
    Ok(SCHEMA_VERSION_AUTHORIZED_REPOSITORIES)
}

fn migrate_to_remote_deployment_consent(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(REMOTE_DEPLOYMENT_CONSENT_TABLE)
        .map_err(store_err("open_table", REMOTE_DEPLOYMENT_CONSENT_TABLE.name()))?;
    Ok(SCHEMA_VERSION_REMOTE_DEPLOYMENT_CONSENT)
}

fn migrate_to_repository_configuration(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(REPOSITORY_CONFIGURATION_TABLE)
        .map_err(store_err("open_table", REPOSITORY_CONFIGURATION_TABLE.name()))?;
    Ok(SCHEMA_VERSION_REPOSITORY_CONFIGURATION)
}

fn migrate_to_account_registry(write_txn: &WriteTransaction) -> Result<u32, Error> {
    write_txn
        .open_table(ACCOUNT_REGISTRY_TABLE)
        .map_err(store_err("open_table", ACCOUNT_REGISTRY_TABLE.name()))?;
    Ok(SCHEMA_VERSION_ACCOUNT_REGISTRY)
}

fn set_schema_version(write_txn: &WriteTransaction, version: u32) -> Result<(), Error> {
    let mut table =
        write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    table.insert(SCHEMA_VERSION_KEY, version).map_err(store_err("insert", META_TABLE.name()))?;
    Ok(())
}

fn create_tracker_tables(write_txn: &WriteTransaction) -> Result<(), Error> {
    write_txn
        .open_table(TRACKER_CONNECTIONS_TABLE)
        .map_err(store_err("open_table", TRACKER_CONNECTIONS_TABLE.name()))?;
    write_txn
        .open_table(TRACKER_BINDINGS_TABLE)
        .map_err(store_err("open_table", TRACKER_BINDINGS_TABLE.name()))?;
    Ok(())
}
