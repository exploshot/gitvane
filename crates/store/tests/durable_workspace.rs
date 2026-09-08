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
                repository_path: Some("/does/not/exist/anymore".to_string()),
                review: None,
                surface: "history".to_string(),
            },
            WorkspaceTab {
                id: "tab-2".to_string(),
                title: "second".to_string(),
                repository_path: Some("/tmp".to_string()),
                review: None,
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
    assert_eq!(restored.tabs[0].repository_path.as_deref(), Some("/does/not/exist/anymore"));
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

fn write_session_bytes(database: &Database, bytes: &[u8]) {
    let tx = database.begin_write().unwrap();
    {
        tx.open_table(WORKSPACE_SESSION_TABLE)
            .unwrap()
            .insert(WORKSPACE_SESSION_CURRENT_SLOT, bytes)
            .unwrap();
    }
    tx.commit().unwrap();
}

fn session_bytes(database: &Database) -> Vec<u8> {
    let tx = database.begin_read().unwrap();
    let table = tx.open_table(WORKSPACE_SESSION_TABLE).unwrap();
    table.get(WORKSPACE_SESSION_CURRENT_SLOT).unwrap().unwrap().value().to_vec()
}

#[test]
fn original_repository_payload_reads_without_rewriting_and_mixed_contexts_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mixed.redb");
    let database = open_or_create(&path).unwrap();
    let mut original = vec![1];
    original.extend_from_slice(br#"{"tabs":[{"id":"old","title":"repo","repositoryPath":"/original/repo","surface":"history"}],"activeTabId":"old"}"#);
    write_session_bytes(&database, &original);
    let mut session = get_workspace_session(&database).unwrap().unwrap();
    assert_eq!(session.tabs.len(), 1);
    assert_eq!(session.tabs[0].repository_path.as_deref(), Some("/original/repo"));
    assert!(session.tabs[0].review.is_none());
    assert_eq!(session_bytes(&database), original);
    session.tabs.push(WorkspaceTab {
        id: "review".to_owned(),
        title: "#13".to_owned(),
        repository_path: None,
        surface: "review".to_owned(),
        review: Some(shared_types::WorkspaceReview {
            connection_id: "github-account".to_owned(),
            remote_id: "42".to_owned(),
            full_path: "owner/repo".to_owned(),
            number: 13,
        }),
    });
    session.active_tab_id = Some("review".to_owned());
    put_workspace_session(&database, &session).unwrap();
    drop(database);
    let reopened = open_or_create(&path).unwrap();
    assert_eq!(get_workspace_session(&reopened).unwrap().unwrap(), session);
}

#[test]
fn invalid_both_or_neither_context_never_replaces_saved_tabs_or_rewrites_unreadable_rows() {
    let dir = tempfile::tempdir().unwrap();
    let database = open_or_create(&dir.path().join("invalid.redb")).unwrap();
    let valid = sample_session();
    put_workspace_session(&database, &valid).unwrap();
    let original = session_bytes(&database);
    for both in [false, true] {
        let mut invalid = valid.clone();
        if both {
            invalid.tabs[0].review = Some(shared_types::WorkspaceReview {
                connection_id: "account".to_owned(),
                remote_id: "repo".to_owned(),
                full_path: "owner/repo".to_owned(),
                number: 1,
            });
        } else {
            invalid.tabs[0].repository_path = None;
        }
        assert!(put_workspace_session(&database, &invalid).is_err());
        assert_eq!(session_bytes(&database), original);
        let mut corrupt = vec![1];
        corrupt.extend_from_slice(&serde_json::to_vec(&invalid).unwrap());
        write_session_bytes(&database, &corrupt);
        assert!(get_workspace_session(&database).is_err());
        assert_eq!(session_bytes(&database), corrupt);
        write_session_bytes(&database, &original);
    }
}
