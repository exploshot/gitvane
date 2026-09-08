use redb::Database;
use shared_types::{AppSettings, SurfaceDensity, WorkspaceSession, WorkspaceTab};
use store::{
    get_app_settings, get_workspace_session, open_or_create, put_app_settings,
    put_workspace_session, store_identity, APP_SETTINGS_CURRENT_KEY, APP_SETTINGS_TABLE,
    COMMIT_GRAPH_CACHE_TABLE, META_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY,
    WORKSPACE_SESSION_CURRENT_SLOT, WORKSPACE_SESSION_TABLE,
};

const V1_CACHE_KEY: &[u8] = b"legacy-cache-key";
const V1_CACHE_VALUE: &[u8] = b"legacy-cache-value";
const RETAINED_META_KEY: &str = "migration-test-marker";
const RETAINED_META_VALUE: u32 = 73;

fn seed_store_at_version_one(path: &std::path::Path) {
    let database = Database::create(path).expect("create legacy store");
    let write_txn = database.begin_write().expect("begin legacy write");
    {
        let mut meta = write_txn.open_table(META_TABLE).expect("open meta");
        meta.insert(SCHEMA_VERSION_KEY, 1u32).expect("seed version");
        meta.insert(RETAINED_META_KEY, RETAINED_META_VALUE).expect("seed retained metadata");
        let mut cache = write_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).expect("open legacy cache");
        cache.insert(V1_CACHE_KEY, V1_CACHE_VALUE).expect("seed cache row");
    }
    write_txn.commit().expect("commit legacy store");
    drop(database);
}

fn sample_session() -> WorkspaceSession {
    WorkspaceSession {
        tabs: vec![
            WorkspaceTab {
                id: "tab-1".to_string(),
                title: "gitvane".to_string(),
                repository_path: "/does/not/exist/anymore".to_string(),
                surface: "history".to_string(),
            },
            WorkspaceTab {
                id: "tab-2".to_string(),
                title: "second".to_string(),
                repository_path: "/tmp".to_string(),
                surface: "changes".to_string(),
            },
        ],
        active_tab_id: Some("tab-2".to_string()),
    }
}

#[test]
fn a_version_one_store_migrates_stepwise_to_the_current_schema() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("state.redb");
    seed_store_at_version_one(&path);

    let database = open_or_create(&path).expect("open a v1 store after the version advanced");
    let identity = store_identity(&database).expect("read store identity");
    assert_eq!(identity.schema_version, SCHEMA_VERSION);
    assert!(identity.schema_version >= 4);

    let read_txn = database.begin_read().expect("begin read");
    let cache = read_txn.open_table(COMMIT_GRAPH_CACHE_TABLE).expect("open migrated cache");
    assert!(cache.get(V1_CACHE_KEY).expect("read old cache key").is_none());
    let meta = read_txn.open_table(META_TABLE).expect("open migrated metadata");
    assert_eq!(
        meta.get(RETAINED_META_KEY)
            .expect("read retained metadata")
            .expect("retained metadata")
            .value(),
        RETAINED_META_VALUE
    );
    let table_count = read_txn.list_tables().expect("list tables").count();
    assert!(table_count >= 4, "expected the migrated keyspace, found {table_count} tables");
}

#[test]
fn settings_and_session_round_trip_through_a_reopened_store() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("state.redb");

    let settings = AppSettings {
        general: shared_types::GeneralSettings { restore_session_on_launch: true },
        appearance: shared_types::AppearanceSettings { density: SurfaceDensity::Compact },
    };
    let session = sample_session();
    assert!(!session.tabs.is_empty(), "the fixture must carry tabs for the assertion to bind");

    {
        let database = open_or_create(&path).expect("create store");
        assert!(get_app_settings(&database).expect("read absent settings").is_none());
        assert!(get_workspace_session(&database).expect("read absent session").is_none());
        put_app_settings(&database, &settings).expect("write settings");
        put_workspace_session(&database, &session).expect("write session");
    }

    let database = open_or_create(&path).expect("reopen store");
    let restored_settings = get_app_settings(&database).expect("read settings").expect("present");
    assert_eq!(restored_settings, settings);

    let restored = get_workspace_session(&database).expect("read session").expect("present");
    assert_eq!(restored.tabs.len(), session.tabs.len());
    assert_eq!(restored, session);
    assert_eq!(restored.tabs[0].repository_path, "/does/not/exist/anymore");
}

#[test]
fn an_unknown_payload_encoding_byte_is_a_typed_error_and_keeps_the_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("state.redb");

    {
        let database = open_or_create(&path).expect("create store");
        put_app_settings(&database, &AppSettings::default()).expect("write settings");
        put_workspace_session(&database, &sample_session()).expect("write session");

        let write_txn = database.begin_write().expect("begin write");
        {
            let mut settings =
                write_txn.open_table(APP_SETTINGS_TABLE).expect("open settings table");
            settings.insert(APP_SETTINGS_CURRENT_KEY, [255u8, 1, 2].as_slice()).expect("corrupt");
            let mut sessions =
                write_txn.open_table(WORKSPACE_SESSION_TABLE).expect("open session table");
            sessions
                .insert(WORKSPACE_SESSION_CURRENT_SLOT, [255u8, 1, 2].as_slice())
                .expect("corrupt");
        }
        write_txn.commit().expect("commit corruption");
    }

    let database = open_or_create(&path).expect("reopen store");
    let settings_error = get_app_settings(&database).expect_err("unknown encoding must fail");
    assert!(matches!(settings_error, shared_errors::Error::Store { .. }));
    let session_error = get_workspace_session(&database).expect_err("unknown encoding must fail");
    assert!(matches!(session_error, shared_errors::Error::Store { .. }));

    let identity = store_identity(&database).expect("identity still readable");
    assert_eq!(identity.app_settings_rows, 1, "a failed read must not delete the record");
    assert_eq!(identity.workspace_session_rows, 1, "a failed read must not delete the record");
}
