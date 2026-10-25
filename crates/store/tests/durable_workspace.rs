use rusqlite::params;
use shared_types::{
    AppSettings, ReviewOrderRuleOverride, ReviewOrderRuleTable, ReviewOrderRules, SurfaceDensity,
    WorkspaceReview, WorkspaceSession, WorkspaceTab,
};
use store::{
    APP_SETTINGS_CURRENT_KEY, DURABLE_RECORD_ENCODING_VERSION, SqlStore,
    WORKSPACE_SESSION_CURRENT_SLOT, get_app_settings, get_workspace_session, open_app_sql_store,
    put_app_settings, put_workspace_session, sql_database_path,
};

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
fn legacy_app_settings_without_agent_sections_decode_with_defaults() {
    let root = tempfile::tempdir().expect("temporary root");
    let owner = open_app_sql_store(root.path()).expect("store");
    put_app_settings(&owner, &AppSettings::default()).expect("settings row");
    close_owner(&owner);
    let mut document = serde_json::to_value(AppSettings::default()).unwrap();
    let fields = document.as_object_mut().expect("settings object");
    assert!(fields.remove("agents").is_some());
    assert!(fields.remove("sandboxing").is_some());
    let encoded = payload(&document);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).expect("database");
    connection
        .execute(
            "UPDATE durable_app_settings SET payload = ?1 WHERE record_key = ?2",
            params![encoded, APP_SETTINGS_CURRENT_KEY],
        )
        .expect("legacy document");
    drop(connection);
    let store = open_app_sql_store(root.path()).expect("reopened store");
    let decoded = get_app_settings(&store).expect("legacy settings decode").expect("settings row");
    assert_eq!(decoded.agents, shared_types::AgentsSettings::default());
    assert_eq!(decoded.sandboxing, shared_types::SandboxingSettings::default());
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

fn populated_review_order_rules() -> ReviewOrderRules {
    let global = ReviewOrderRuleTable {
        maximum_symbol_fanout: ReviewOrderRuleTable::default().maximum_symbol_fanout + 1,
        ..ReviewOrderRuleTable::default()
    };
    let override_table = ReviewOrderRuleTable {
        minimum_stack_files: ReviewOrderRuleTable::default().minimum_stack_files + 1,
        ..ReviewOrderRuleTable::default()
    };
    ReviewOrderRules {
        global,
        overrides: vec![ReviewOrderRuleOverride {
            repository_remote_id: "owner/repo".to_string(),
            table: override_table,
        }],
        ..ReviewOrderRules::default()
    }
}

#[test]
fn app_settings_round_trips_populated_review_order_rules_and_overrides() {
    let root = tempfile::tempdir().unwrap();
    let settings = AppSettings {
        general: shared_types::GeneralSettings { restore_session_on_launch: false },
        appearance: shared_types::AppearanceSettings {
            density: SurfaceDensity::Comfortable,
            theme: shared_types::AppearanceTheme::System,
            ..shared_types::AppearanceSettings::default()
        },
        review_order: populated_review_order_rules(),
        dependency_insights: shared_types::DependencyInsightSettings::default(),
        branch_integration: shared_types::BranchIntegrationSettings::default(),
        ..AppSettings::default()
    };
    let owner = open_app_sql_store(root.path()).unwrap();
    assert!(get_app_settings(&owner).unwrap().is_none());
    put_app_settings(&owner, &settings).unwrap();
    close_owner(&owner);
    let store = open_app_sql_store(root.path()).unwrap();
    let loaded = get_app_settings(&store).unwrap().unwrap();
    assert_eq!(loaded, settings);
    assert_eq!(loaded.review_order.overrides.len(), 1);
    assert_eq!(loaded.review_order.overrides[0].repository_remote_id, "owner/repo".to_string());
    assert_ne!(
        loaded.review_order.global.digest(),
        ReviewOrderRuleTable::default().digest(),
        "the fixture must actually differ from the default global table"
    );
}

#[test]
fn unreadable_records_are_typed_errors_and_never_rewritten_or_deleted() {
    let root = tempfile::tempdir().unwrap();
    let owner = open_app_sql_store(root.path()).unwrap();
    put_app_settings(&owner, &AppSettings::default()).unwrap();
    put_workspace_session(&owner, &session()).unwrap();
    close_owner(&owner);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    connection
        .execute(
            "UPDATE durable_app_settings SET payload = ?1 WHERE record_key = ?2",
            params![[255u8, 1, 2], APP_SETTINGS_CURRENT_KEY],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE durable_workspace_session SET payload = ?1 WHERE record_key = ?2",
            params![[255u8, 1, 2], WORKSPACE_SESSION_CURRENT_SLOT],
        )
        .unwrap();
    drop(connection);
    let store = open_app_sql_store(root.path()).unwrap();
    assert!(
        matches!(get_app_settings(&store), Err(shared_errors::Error::Store { operation: "durable_unknown_encoding", table, .. }) if table == "durable_app_settings")
    );
    assert!(
        matches!(get_workspace_session(&store), Err(shared_errors::Error::Store { operation: "durable_unknown_encoding", table, .. }) if table == "durable_workspace_session")
    );
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let settings: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_app_settings WHERE record_key = ?1",
            [APP_SETTINGS_CURRENT_KEY],
            |row| row.get(0),
        )
        .unwrap();
    let workspace: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_workspace_session WHERE record_key = ?1",
            [WORKSPACE_SESSION_CURRENT_SLOT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(settings, vec![255, 1, 2]);
    assert_eq!(workspace, vec![255, 1, 2]);
}

#[test]
fn legacy_repository_only_json_reads_without_rewrite_and_mixed_contexts_reopen() {
    let root = tempfile::tempdir().unwrap();
    let original = [vec![DURABLE_RECORD_ENCODING_VERSION], br#"{"tabs":[{"id":"old","title":"repo","repositoryPath":"/original/repo","surface":"history"}],"activeTabId":"old"}"#.to_vec()].concat();
    let initial_owner = open_app_sql_store(root.path()).unwrap();
    put_workspace_session(&initial_owner, &session()).unwrap();
    close_owner(&initial_owner);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    connection
        .execute(
            "UPDATE durable_workspace_session SET payload = ?1 WHERE record_key = ?2",
            params![&original, WORKSPACE_SESSION_CURRENT_SLOT],
        )
        .unwrap();
    drop(connection);
    let store = open_app_sql_store(root.path()).unwrap();
    let mut restored = get_workspace_session(&store).unwrap().unwrap();
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.tabs[0].repository_path.as_deref(), Some("/original/repo"));
    assert!(restored.tabs[0].review.is_none());
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let unchanged: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_workspace_session WHERE record_key = ?1",
            [WORKSPACE_SESSION_CURRENT_SLOT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unchanged, original);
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

#[test]
fn persisted_both_or_neither_contexts_are_typed_errors_and_are_not_rewritten() {
    let root = tempfile::tempdir().unwrap();
    let valid = session();
    let initial_owner = open_app_sql_store(root.path()).unwrap();
    put_workspace_session(&initial_owner, &valid).unwrap();
    close_owner(&initial_owner);
    for both in [false, true] {
        let mut invalid = valid.clone();
        if both {
            invalid.tabs[0].review = Some(WorkspaceReview {
                connection_id: "account".into(),
                remote_id: "42".into(),
                full_path: "owner/repo".into(),
                number: 13,
            });
        } else {
            invalid.tabs[0].repository_path = None;
        }
        let bytes = payload(&invalid);
        let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
        connection
            .execute(
                "UPDATE durable_workspace_session SET payload = ?1 WHERE record_key = ?2",
                params![&bytes, WORKSPACE_SESSION_CURRENT_SLOT],
            )
            .unwrap();
        drop(connection);
        let store = open_app_sql_store(root.path()).unwrap();
        assert!(
            matches!(get_workspace_session(&store), Err(shared_errors::Error::Store { operation: "workspace_session_validate", table, .. }) if table == "durable_workspace_session")
        );
        close_owner(&store);
        let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
        let stored: Vec<u8> = connection
            .query_row(
                "SELECT payload FROM durable_workspace_session WHERE record_key = ?1",
                [WORKSPACE_SESSION_CURRENT_SLOT],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, bytes);
        connection
            .execute(
                "UPDATE durable_workspace_session SET payload = ?1 WHERE record_key = ?2",
                params![payload(&valid), WORKSPACE_SESSION_CURRENT_SLOT],
            )
            .unwrap();
    }
}

#[test]
fn invalid_context_cannot_replace_a_saved_session() {
    let root = tempfile::tempdir().unwrap();
    let valid = session();
    let store = open_app_sql_store(root.path()).unwrap();
    put_workspace_session(&store, &valid).unwrap();
    let mut invalid = valid.clone();
    invalid.tabs[0].repository_path = None;
    assert!(put_workspace_session(&store, &invalid).is_err());
    assert_eq!(get_workspace_session(&store).unwrap(), Some(valid.clone()));
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let stored: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_workspace_session WHERE record_key = ?1",
            [WORKSPACE_SESSION_CURRENT_SLOT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, payload(&valid));
}

#[test]
fn legacy_settings_document_without_worktrees_decodes_with_defaults() {
    let mut document = serde_json::to_value(AppSettings::default()).expect("settings document");
    let fields = document.as_object_mut().expect("settings object");
    assert!(fields.remove("worktrees").is_some());
    let decoded: AppSettings = serde_json::from_value(document).expect("legacy settings");
    assert_eq!(decoded.worktrees, shared_types::WorktreeSettings::default());
}
