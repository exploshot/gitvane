use std::path::PathBuf;

use diesel::migration::MigrationSource;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{MIGRATIONS, SQL_TABLE_NAMES, open_migrated, sql_database_path};

use crate::sql_support::{
    EMBEDDED_MIGRATION_COUNT, LATEST_MIGRATION_VERSION, RESERVED_MIGRATION_VERSIONS,
    applied_migration_versions, catalog, migration_number, open_in, scratch, user_table_names,
};

const MIGRATIONS_DIRECTORY: &str = "migrations";
const UP_FILE: &str = "up.sql";
const DOWN_FILE: &str = "down.sql";
const VERSION_SEPARATOR: char = '_';
const MINIMUM_MIGRATIONS: usize = 1;
const FUTURE_MIGRATION_VERSION: &str = "99999999999999";
const CONFLICT_AGENT_DRAFT_MIGRATION_VERSION: &str = "00000000000086";
const INDEX_OBJECT_TYPE: &str = "index";
const REVIEW_ANALYSIS_ORDINAL_INDEX: &str = "review_analysis_file_index_ordinal";
const SAVED_VIEW_FILTER_INDEXES: [&str; 3] =
    ["pull_request_author", "saved_pr_view_provider_account_id", "saved_pr_view_unscoped_name"];

fn directory_version(path: &std::path::Path) -> String {
    let name = path.file_name().expect("directory name").to_string_lossy().to_string();
    match name.split_once(VERSION_SEPARATOR) {
        Some((version, _)) => version.to_string(),
        None => name,
    }
}

fn migration_directories() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(MIGRATIONS_DIRECTORY);
    let mut directories: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("migrations directory")
        .map(|entry| entry.expect("migrations entry").path())
        .filter(|path| path.is_dir())
        .collect();
    directories.sort();
    directories
}

#[test]
fn every_migration_directory_carries_an_up_and_a_down() {
    let directories = migration_directories();
    assert!(directories.len() >= MINIMUM_MIGRATIONS);

    let missing: Vec<PathBuf> = directories
        .iter()
        .filter(|path| !path.join(UP_FILE).is_file() || !path.join(DOWN_FILE).is_file())
        .cloned()
        .collect();
    assert!(missing.is_empty(), "migrations without both scripts: {missing:?}");
}

#[test]
fn migration_versions_are_unique() {
    let directories = migration_directories();
    assert!(directories.len() >= MINIMUM_MIGRATIONS);

    let mut versions: Vec<String> =
        directories.iter().map(|path| directory_version(path)).collect();
    let observed = versions.len();
    versions.sort();
    versions.dedup();
    assert_eq!(versions.len(), observed);
}

#[test]
fn migration_inventory_has_only_the_reserved_version_90_and_127_gaps() {
    let directories = migration_directories();
    assert_eq!(directories.len(), EMBEDDED_MIGRATION_COUNT);
    let versions: Vec<usize> =
        directories.iter().map(|path| migration_number(&directory_version(path))).collect();
    assert!(!versions.is_empty());
    assert_eq!(versions.iter().copied().max(), Some(LATEST_MIGRATION_VERSION));
    let missing: Vec<usize> =
        (1..=LATEST_MIGRATION_VERSION).filter(|version| !versions.contains(version)).collect();
    assert_eq!(missing, RESERVED_MIGRATION_VERSIONS);
}

#[test]
fn conflict_agent_drafts_use_migration_86() {
    let directories = migration_directories();
    assert!(!directories.is_empty());
    let versions: Vec<String> = directories.iter().map(|path| directory_version(path)).collect();
    assert!(versions.iter().any(|version| version == CONFLICT_AGENT_DRAFT_MIGRATION_VERSION));
}

#[test]
fn the_embedded_source_matches_the_directories_on_disk() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    let directories = migration_directories();
    assert!(directories.len() >= MINIMUM_MIGRATIONS);
    assert_eq!(embedded.len(), directories.len());

    let scratch_directory = scratch();
    let mut connection = open_in(scratch_directory.path());
    let mut applied = applied_migration_versions(&mut connection);
    applied.sort();
    let mut directory_versions: Vec<String> =
        directories.iter().map(|path| directory_version(path)).collect();
    directory_versions.sort();
    assert_eq!(applied, directory_versions);
}

#[test]
fn applying_the_migrations_creates_every_target_table() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let applied = connection.applied_migrations().expect("applied migrations");
    assert!(!applied.is_empty());

    let catalogued = user_table_names(&mut connection);
    assert!(!catalogued.is_empty());
    assert!(!SQL_TABLE_NAMES.is_empty(), "target table coverage is empty");
    let absent: Vec<&str> = SQL_TABLE_NAMES
        .iter()
        .filter(|name| !catalogued.iter().any(|found| found == *name))
        .copied()
        .collect();
    assert!(absent.is_empty(), "tables missing after migration: {absent:?}");
}

#[test]
fn opening_a_migrated_database_twice_changes_nothing() {
    let directory = scratch();
    let path = sql_database_path(directory.path());

    let mut first = open_migrated(&path).expect("first open");
    let first_applied = first.applied_migrations().expect("first applied");
    let mut first_tables = user_table_names(&mut first);
    first_tables.sort();
    drop(first);

    let mut second = open_migrated(&path).expect("second open");
    let second_applied = second.applied_migrations().expect("second applied");
    let mut second_tables = user_table_names(&mut second);
    second_tables.sort();

    assert!(!first_applied.is_empty());
    assert_eq!(first_applied.len(), second_applied.len());
    assert!(!first_tables.is_empty());
    assert_eq!(first_tables, second_tables);
}

#[test]
fn the_saved_view_filter_indexes_exist() {
    use diesel::prelude::*;

    let directory = scratch();
    let mut connection = open_in(directory.path());

    let catalogued: Vec<String> = catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(INDEX_OBJECT_TYPE))
        .select(catalog::sqlite_master::name)
        .load(&mut connection)
        .expect("index listing");

    let absent: Vec<&str> = SAVED_VIEW_FILTER_INDEXES
        .iter()
        .filter(|name| !catalogued.iter().any(|found| found == *name))
        .copied()
        .collect();
    assert!(absent.is_empty(), "indexes missing after migration: {absent:?}");
    assert!(
        catalogued.iter().any(|found| found.as_str() == REVIEW_ANALYSIS_ORDINAL_INDEX),
        "review analysis ordinal index missing after migration"
    );
}

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    recorded_migrations (version) {
        version -> Text,
    }
}

#[test]
fn a_database_written_by_a_future_build_is_refused() {
    use diesel::prelude::*;

    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");

    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert!(!embedded.is_empty());

    diesel::insert_into(recorded_migrations::table)
        .values(recorded_migrations::version.eq(FUTURE_MIGRATION_VERSION))
        .execute(&mut connection)
        .expect("future migration version recorded");

    let applied = connection.applied_migrations().expect("applied migrations");
    assert!(
        applied.len() > embedded.len(),
        "the future migration version was not recorded on disk"
    );
    drop(connection);

    match open_migrated(&path) {
        Ok(_) => panic!("a future schema version was adopted instead of refused"),
        Err(Error::Migration { version_found, version_expected }) => {
            assert!(version_found > version_expected);
        }
        Err(other) => panic!("a future schema version produced the wrong variant: {other:?}"),
    }
}
