use redb::{Database, TableDefinition};
use shared_errors::Error;
use shared_types::RepositorySettings;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, EXPORT_FORMAT, EXPORT_MAGIC, Engine, MigrationBackup,
    REPOSITORY_SETTINGS, RecordKey,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const LEGACY_ENGINE_FORMAT: u32 = 1;
const LEGACY_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 7;
const REPOSITORY_ONE: &str = "/repo/one/.git";
const REPOSITORY_TWO: &str = "/repo/two/.git";
const MALFORMED_PAYLOAD: [u8; 1] = [0x01];

fn engine_file(directory: &tempfile::TempDir) -> std::path::PathBuf {
    directory.path().join("engine.redb")
}

fn create_legacy_file(path: &std::path::Path) {
    Engine::open_at(
        path,
        DEFAULT_COMMIT_LIMITS,
        LEGACY_ENGINE_FORMAT,
        &[],
        MigrationBackup::Retain,
    )
    .expect("create legacy engine")
    .close()
    .expect("close");
}

fn insert_legacy_record(path: &std::path::Path, repository: &str, payload: &[u8]) {
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        let key =
            [REPOSITORY_SETTINGS.prefix().bytes, RecordKey::new().text(repository).as_bytes()]
                .concat();
        let stored =
            [RECORD_VERSION.to_be_bytes().as_slice(), &[LEGACY_VALUE_FORMAT], payload].concat();
        table.insert(key.as_slice(), stored.as_slice()).expect("raw insert");
    }
    transaction.commit().expect("raw commit");
}

#[test]
fn legacy_repository_settings_payloads_are_rewritten_to_the_optional_layout() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    create_legacy_file(&path);
    insert_legacy_record(&path, REPOSITORY_ONE, &[0x01, 0x00]);
    insert_legacy_record(&path, REPOSITORY_TWO, &[0x00, 0x01]);

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let snapshot = engine.snapshot().expect("snapshot");
    let first = snapshot
        .get(&REPOSITORY_SETTINGS, &RecordKey::new().text(REPOSITORY_ONE))
        .expect("read first")
        .expect("first record kept");
    let second = snapshot
        .get(&REPOSITORY_SETTINGS, &RecordKey::new().text(REPOSITORY_TWO))
        .expect("read second")
        .expect("second record kept");

    assert_eq!(first.version.get(), RECORD_VERSION);
    assert_eq!(
        first.value,
        RepositorySettings {
            structural_merge_enabled: Some(true),
            os_sandbox_agents_enabled: Some(false),
            ..RepositorySettings::default()
        }
    );
    assert_eq!(
        second.value,
        RepositorySettings {
            structural_merge_enabled: Some(false),
            os_sandbox_agents_enabled: Some(true),
            ..RepositorySettings::default()
        }
    );
}

#[test]
fn a_legacy_record_that_fails_to_decode_aborts_the_migration() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    create_legacy_file(&path);
    insert_legacy_record(&path, REPOSITORY_ONE, &MALFORMED_PAYLOAD);

    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);

    assert!(matches!(refused, Err(Error::Store { .. })), "{:?}", refused.err());
}

#[test]
fn a_format_one_export_imports_through_the_format_migration() {
    let directory = tempfile::tempdir().expect("tempdir");
    let source = engine_file(&directory);
    create_legacy_file(&source);
    insert_legacy_record(&source, REPOSITORY_ONE, &[0x01, 0x00]);
    let legacy = Engine::open_at(
        &source,
        DEFAULT_COMMIT_LIMITS,
        LEGACY_ENGINE_FORMAT,
        &[],
        MigrationBackup::Retain,
    )
    .expect("open legacy");
    let dump = directory.path().join("legacy.export");
    legacy.export(&dump).expect("export");
    legacy.close().expect("close");
    let imported_path = directory.path().join("imported.redb");

    Engine::import(&dump, &imported_path).expect("import");
    let imported = Engine::open(&imported_path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let record = imported
        .snapshot()
        .expect("snapshot")
        .get(&REPOSITORY_SETTINGS, &RecordKey::new().text(REPOSITORY_ONE))
        .expect("read")
        .expect("record kept");

    assert_eq!(
        record.value,
        RepositorySettings {
            structural_merge_enabled: Some(true),
            os_sandbox_agents_enabled: Some(false),
            ..RepositorySettings::default()
        }
    );
}

#[test]
fn an_export_from_a_future_engine_format_is_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let dump = directory.path().join("future.export");
    let future_format = ENGINE_FORMAT + 1;
    let header = [
        EXPORT_MAGIC.as_slice(),
        &EXPORT_FORMAT.to_be_bytes(),
        &future_format.to_be_bytes(),
        &0_u64.to_be_bytes(),
    ]
    .concat();
    std::fs::write(&dump, header).expect("write");
    let destination = directory.path().join("never.redb");

    let refused = Engine::import(&dump, &destination);

    assert!(
        matches!(refused, Err(Error::Migration { version_found, .. }) if version_found == future_format),
        "{:?}",
        refused.err()
    );
    assert!(!destination.exists());
}
