use shared_types::{
    AppSettings, ReviewOrderRules, SurfaceDensity, WorkspaceReview, WorkspaceSession, WorkspaceTab,
};
use store::engine::{APP_SETTINGS, RecordKey, WORKSPACE_SESSION};
use store::{
    APP_SETTINGS_CURRENT_KEY, DURABLE_RECORD_ENCODING_VERSION, SqlStore,
    WORKSPACE_SESSION_CURRENT_SLOT, get_app_settings, get_raw_durable_blob_for_test,
    get_workspace_session, open_app_sql_store, put_app_settings, put_raw_durable_blob_for_test,
    put_workspace_session,
};

const WORKSPACE_SESSION_SUBJECT: &str = "durable.workspace_session";

fn set_settings_payload(store: &SqlStore, bytes: &[u8]) {
    put_raw_durable_blob_for_test(
        store,
        &APP_SETTINGS,
        &RecordKey::new().text(APP_SETTINGS_CURRENT_KEY),
        APP_SETTINGS_CURRENT_KEY,
        bytes,
    )
    .unwrap();
}

fn set_session_payload(store: &SqlStore, bytes: &[u8]) {
    put_raw_durable_blob_for_test(
        store,
        &WORKSPACE_SESSION,
        &RecordKey::new().text(WORKSPACE_SESSION_CURRENT_SLOT),
        WORKSPACE_SESSION_CURRENT_SLOT,
        bytes,
    )
    .unwrap();
}

fn session_payload(store: &SqlStore) -> Vec<u8> {
    get_raw_durable_blob_for_test(
        store,
        &WORKSPACE_SESSION,
        &RecordKey::new().text(WORKSPACE_SESSION_CURRENT_SLOT),
    )
    .unwrap()
    .unwrap()
    .payload
}

fn session() -> WorkspaceSession {
    WorkspaceSession {
        tabs: vec![WorkspaceTab {
            id: "repo".into(),
            title: "repository".into(),
            repository_path: Some("/original/repo".into()),
            review: None,
            surface: "history".into(),
        }],
        active_tab_id: Some("repo".into()),
    }
}

fn payload<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = vec![DURABLE_RECORD_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(value).unwrap());
    bytes
}

fn close_owner(store: &SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");
}

#[test]
fn old_app_settings_document_decodes_with_new_defaults() {
    let mut document = serde_json::to_value(AppSettings::default()).unwrap();
    let object = document.as_object_mut().unwrap();
    object.remove("performance");
    object.remove("keyboard");
    let decoded: AppSettings = serde_json::from_value(document).unwrap();
    assert_eq!(decoded.performance, shared_types::PerformanceSettings::default());
    assert_eq!(decoded.keyboard, shared_types::KeyboardSettings::default());
}

#[test]
fn settings_and_mixed_workspace_session_survive_sql_reopen() {
    let root = tempfile::tempdir().unwrap();
    let settings = AppSettings {
        general: shared_types::GeneralSettings { restore_session_on_launch: true },
        appearance: shared_types::AppearanceSettings {
            density: SurfaceDensity::Compact,
            theme: shared_types::AppearanceTheme::System,
            accent: shared_types::AppearanceAccent::Teal,
            font_size_px: 18,
            scale_percent: shared_types::durable::DEFAULT_INTERFACE_SCALE_PERCENT,
            content_width: shared_types::ContentWidth::Readable,
            graph_hover_lineage: shared_types::GraphHoverLineage::Both,
            ..shared_types::AppearanceSettings::default()
        },
        review_order: shared_types::ReviewOrderRules::default(),
        dependency_insights: shared_types::DependencyInsightSettings::default(),
        branch_integration: shared_types::BranchIntegrationSettings::default(),
        ..AppSettings::default()
    };
    let mut saved = session();
    saved.tabs.push(WorkspaceTab {
        id: "review".into(),
        title: "#13".into(),
        repository_path: None,
        surface: "review".into(),
        review: Some(WorkspaceReview {
            connection_id: "account".into(),
            remote_id: "42".into(),
            full_path: "owner/repo".into(),
            number: 13,
        }),
    });
    saved.active_tab_id = Some("review".into());
    let owner = open_app_sql_store(root.path()).unwrap();
    assert!(get_app_settings(&owner).unwrap().is_none());
    put_app_settings(&owner, &settings).unwrap();
    put_workspace_session(&owner, &saved).unwrap();
    close_owner(&owner);
    let store = open_app_sql_store(root.path()).unwrap();
    assert_eq!(get_app_settings(&store).unwrap(), Some(settings));
    assert_eq!(get_workspace_session(&store).unwrap(), Some(saved));
}

#[test]
fn unreadable_records_are_typed_errors_and_never_rewritten_or_deleted() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    put_workspace_session(&store, &session()).unwrap();
    set_session_payload(&store, &[255u8, 1, 2]);
    assert!(
        matches!(get_workspace_session(&store), Err(shared_errors::Error::Store { operation: "durable_unknown_encoding", table, .. }) if table == WORKSPACE_SESSION_SUBJECT)
    );
    assert_eq!(session_payload(&store), vec![255, 1, 2]);
}

#[test]
fn corrupt_legacy_app_settings_record_opens_the_store_and_reports_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    set_settings_payload(&store, &[255u8, 1, 2]);
    close_owner(&store);
    let reopened = open_app_sql_store(root.path()).expect("open survives a corrupt record");
    assert_eq!(reopened.settings_migration_report().failures.len(), 1);
    assert!(!reopened.settings_migration_report().app_settings_migrated);
    assert!(matches!(get_app_settings(&reopened), Err(shared_errors::Error::SettingsFile { .. })));
    let payload = get_raw_durable_blob_for_test(
        &reopened,
        &APP_SETTINGS,
        &RecordKey::new().text(APP_SETTINGS_CURRENT_KEY),
    )
    .unwrap()
    .unwrap()
    .payload;
    assert_eq!(payload, vec![255, 1, 2]);
}

#[test]
fn legacy_repository_only_json_reads_without_rewrite_and_mixed_contexts_reopen() {
    let root = tempfile::tempdir().unwrap();
    let original = [vec![DURABLE_RECORD_ENCODING_VERSION], br#"{"tabs":[{"id":"old","title":"repo","repositoryPath":"/original/repo","surface":"history"}],"activeTabId":"old"}"#.to_vec()].concat();
    let store = open_app_sql_store(root.path()).unwrap();
    put_workspace_session(&store, &session()).unwrap();
    set_session_payload(&store, &original);
    let mut restored = get_workspace_session(&store).unwrap().unwrap();
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.tabs[0].repository_path.as_deref(), Some("/original/repo"));
    assert!(restored.tabs[0].review.is_none());
    assert_eq!(session_payload(&store), original);
    restored.tabs.push(WorkspaceTab {
        id: "review".into(),
        title: "#13".into(),
        repository_path: None,
        surface: "review".into(),
        review: Some(WorkspaceReview {
            connection_id: "account".into(),
            remote_id: "42".into(),
            full_path: "owner/repo".into(),
            number: 13,
        }),
    });
    restored.active_tab_id = Some("review".into());
    put_workspace_session(&store, &restored).unwrap();
    close_owner(&store);
    assert_eq!(
        get_workspace_session(&open_app_sql_store(root.path()).unwrap()).unwrap(),
        Some(restored)
    );
}
