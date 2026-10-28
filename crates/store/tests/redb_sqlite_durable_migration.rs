use redb::{ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, McpDecision, McpPolicy, McpPolicyEntry,
    RepositoryConfiguration, SkillReference,
};
use shared_types::{
    AccountRegistry, AppSettings, RepositoryIdentity, RepositoryPaneLayout, RepositorySurfaceTab,
    RepositoryTrackerBinding, SurfaceDensity, TrackerConnection, WorkspaceSession, WorkspaceTab,
    WorktreeInspectionComparison, WorktreeViewState,
};
use std::path::{Path, PathBuf};

const GUI_GRANTEE: &str = "gui";
const CLI_GRANTEE: &str = "cli";
const AUTHORIZED_IDENTITY: &str = "directory:1:2";
const LEGACY_SCHEMA_VERSION: u32 = 11;
const LEGACY_CONFIGURATION_SCHEMA_VERSION: u16 = 1;
const CURRENT_CONFIGURATION_ENCODING_VERSION: u8 = 2;
const TABLES: [&str; store::LEGACY_DURABLE_TABLE_COUNT] = [
    "durable_app_settings",
    "durable_workspace_session",
    "durable_worktree_view_state",
    "durable_provider_profiles",
    "durable_authorized_repositories",
    "durable_remote_deployment_consent",
    "durable_repository_configuration",
    "durable_account_registry",
    "durable_tracker_connections",
    "durable_tracker_bindings",
];
type LegacyTable = (TableDefinition<'static, &'static str, &'static [u8]>, &'static str, bool);
type ImportedTableRows = (&'static str, bool, Vec<(String, Vec<u8>)>);

const LEGACY_TABLES: [LegacyTable; store::LEGACY_DURABLE_TABLE_COUNT] = [
    (store::APP_SETTINGS_TABLE, "durable_app_settings", false),
    (store::WORKSPACE_SESSION_TABLE, "durable_workspace_session", false),
    (store::WORKTREE_VIEW_STATE_TABLE, "durable_worktree_view_state", false),
    (store::PROVIDER_PROFILES_TABLE, "durable_provider_profiles", false),
    (store::AUTHORIZED_REPOSITORY_TABLE, "durable_authorized_repositories", true),
    (store::REMOTE_DEPLOYMENT_CONSENT_TABLE, "durable_remote_deployment_consent", true),
    (store::REPOSITORY_CONFIGURATION_TABLE, "durable_repository_configuration", false),
    (store::ACCOUNT_REGISTRY_TABLE, "durable_account_registry", false),
    (store::TRACKER_CONNECTIONS_TABLE, "durable_tracker_connections", false),
    (store::TRACKER_BINDINGS_TABLE, "durable_tracker_bindings", false),
];

fn prefixed<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend(serde_json::to_vec(value).unwrap());
    bytes
}

fn write_row(
    transaction: &redb::WriteTransaction,
    table: redb::TableDefinition<'static, &'static str, &'static [u8]>,
    key: &str,
    value: &[u8],
) {
    transaction.open_table(table).unwrap().insert(key, value).unwrap();
}

fn legacy_rows(
    database: &redb::Database,
    table: TableDefinition<&str, &[u8]>,
) -> Vec<(String, Vec<u8>)> {
    let read = database.begin_read().unwrap();
    let table = read.open_table(table).unwrap();
    table
        .iter()
        .unwrap()
        .map(|row| {
            let (key, value) = row.unwrap();
            (key.value().to_owned(), value.value().to_vec())
        })
        .collect()
}

fn expected_legacy_rows(
    database: &redb::Database,
    table: TableDefinition<&str, &[u8]>,
    destination: &str,
) -> Vec<(String, Vec<u8>)> {
    let rows = legacy_rows(database, table);
    if destination != "durable_repository_configuration" {
        return rows;
    }
    rows.into_iter()
        .map(|(key, value)| {
            let configuration: RepositoryConfiguration =
                serde_json::from_slice(&value[1..]).expect("configuration fixture");
            let mut upgraded = vec![CURRENT_CONFIGURATION_ENCODING_VERSION];
            upgraded.extend(serde_json::to_vec(&configuration).expect("upgraded fixture"));
            (key, upgraded)
        })
        .collect()
}

fn sqlite_rows(
    connection: &rusqlite::Connection,
    table: &str,
    security: bool,
) -> Vec<(String, Vec<u8>)> {
    let statement = if security {
        format!("SELECT record_key, payload FROM {table} WHERE grantee = ?1 ORDER BY record_key")
    } else {
        format!("SELECT record_key, payload FROM {table} ORDER BY record_key")
    };
    let mut statement = connection.prepare(&statement).unwrap();
    let mut rows = if security {
        statement.query([GUI_GRANTEE]).unwrap()
    } else {
        statement.query([]).unwrap()
    };
    let mut values = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        values.push((row.get(0).unwrap(), row.get(1).unwrap()));
    }
    values
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: "github|https://api.github.com:443|1".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com:443".into(),
            web_origin: "https://github.com:443".into(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn configuration() -> RepositoryConfiguration {
    RepositoryConfiguration::new(
        ConfigurationScope::Repository,
        vec![ConfigurationRule { id: "rule".to_owned(), enabled: true, value: "value".to_owned() }],
        vec![SkillReference { id: "skill".to_owned(), enabled: true, revision: None }],
        McpPolicy {
            default_decision: McpDecision::Deny,
            entries: vec![McpPolicyEntry {
                server: "filesystem".to_owned(),
                tool: "read.file".to_owned(),
                decision: McpDecision::Allow,
            }],
        },
    )
    .unwrap()
}

fn session() -> WorkspaceSession {
    WorkspaceSession {
        tabs: vec![WorkspaceTab {
            id: "tab".to_owned(),
            title: "fixture".to_owned(),
            repository_path: Some("/tmp".to_owned()),
            review: None,
            surface: "history".to_owned(),
        }],
        active_tab_id: Some("tab".to_owned()),
    }
}

fn view_state(worktree: &Path) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        graph_scroll_anchor: None,
        diff_scroll_top: 0,
        diff_scroll_left: 0,
        worktree_path: worktree.to_str().unwrap().to_owned(),
        surface: RepositorySurfaceTab::Changes,
        search: String::new(),
        explorer_query: String::new(),
        graph_reveal: None,
        selected_sha: None,
        working_path: None,
        working_row_key: None,
        inspection: None,
        pinned_ref: None,
        explorer_sections: Default::default(),
        layout: RepositoryPaneLayout {
            explorer_width: 1,
            inspector_width: 1,
            diff_height: 1,
            explorer_collapsed: false,
            inspector_collapsed: false,
            diff_closed: false,
        },
    }
}

fn consent() -> RemoteDeploymentConsentGrant {
    let target = RemoteDeploymentTarget::new("fixture.example".to_owned(), None, 2222).unwrap();
    let request = RemoteDeploymentConsentRequest::new(
        target,
        vec![RemoteConsentArtifact {
            target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
            binary_version: "1.0.0".to_owned(),
            protocol_version: shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,
            sha256: "aa11bb22cc33dd44ee55ff6600778899aabbccddeeff00112233445566778899".to_owned(),
            byte_length: 1,
        }],
    )
    .unwrap();
    RemoteDeploymentConsentGrant::approve(&request, 1).unwrap()
}

fn legacy_database(root: &Path, malformed: bool) -> (redb::Database, PathBuf) {
    let path = root.join("state.redb");
    let database = store::open_or_create(&path).unwrap();
    let worktree = root.join("repository");
    std::fs::create_dir(&worktree).unwrap();
    let worktree_key = store::worktree_view_state_key(&worktree).unwrap();
    let mut view_bytes = vec![1];
    view_bytes.extend(1_u64.to_be_bytes());
    view_bytes.extend(serde_json::to_vec(&(worktree_key.clone(), view_state(&worktree))).unwrap());
    let profile = profile();
    let configuration = configuration();
    let mut legacy_configuration = serde_json::to_value(&configuration).unwrap();
    legacy_configuration["schemaVersion"] = serde_json::json!(LEGACY_CONFIGURATION_SCHEMA_VERSION);
    legacy_configuration.as_object_mut().unwrap().remove("mcpServers");
    let configuration_key = format!("directory:1:2\u{1f}{}", configuration.scope_key());
    let connection = TrackerConnection {
        connection_id: "tracker".to_owned(),
        base_url: "https://tracker.example/youtrack/".to_owned(),
        label: "Tracker".to_owned(),
        source: Default::default(),
    };
    let repository_identity = RepositoryIdentity::from_directory(&worktree).unwrap();
    let binding = RepositoryTrackerBinding {
        repository_path: worktree.to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let binding_key = format!("{}|{}", repository_identity.as_str(), connection.connection_id);
    let authorized = store::AuthorizedRepositoryGrant {
        identity: AUTHORIZED_IDENTITY.to_owned(),
        canonical_path: "/tmp".to_owned(),
        granted_at_unix_seconds: 1,
    };
    let consent = consent();
    let write = database.begin_write().unwrap();
    write
        .open_table(store::META_TABLE)
        .unwrap()
        .insert(store::SCHEMA_VERSION_KEY, LEGACY_SCHEMA_VERSION)
        .unwrap();
    write_row(
        &write,
        store::APP_SETTINGS_TABLE,
        store::APP_SETTINGS_CURRENT_KEY,
        &prefixed(&AppSettings {
            general: shared_types::GeneralSettings { restore_session_on_launch: true },
            appearance: shared_types::AppearanceSettings {
                density: SurfaceDensity::Compact,
                theme: shared_types::AppearanceTheme::System,
                ..shared_types::AppearanceSettings::default()
            },
            review_order: shared_types::ReviewOrderRules::default(),
            dependency_insights: shared_types::DependencyInsightSettings::default(),
            branch_integration: shared_types::BranchIntegrationSettings::default(),
            ..AppSettings::default()
        }),
    );
    write_row(
        &write,
        store::WORKSPACE_SESSION_TABLE,
        store::WORKSPACE_SESSION_CURRENT_SLOT,
        &prefixed(&session()),
    );
    write_row(&write, store::WORKTREE_VIEW_STATE_TABLE, &worktree_key, &view_bytes);
    write_row(
        &write,
        store::PROVIDER_PROFILES_TABLE,
        &profile.account.connection_id,
        &prefixed(&profile),
    );
    write_row(
        &write,
        store::AUTHORIZED_REPOSITORY_TABLE,
        AUTHORIZED_IDENTITY,
        &prefixed(&authorized),
    );
    let consent_value = if malformed { vec![1, b'{'] } else { prefixed(&consent) };
    write_row(
        &write,
        store::REMOTE_DEPLOYMENT_CONSENT_TABLE,
        &consent.consent_key(),
        &consent_value,
    );
    write_row(
        &write,
        store::REPOSITORY_CONFIGURATION_TABLE,
        &configuration_key,
        &prefixed(&legacy_configuration),
    );
    write_row(
        &write,
        store::ACCOUNT_REGISTRY_TABLE,
        "current",
        &prefixed(&AccountRegistry::default()),
    );
    write_row(
        &write,
        store::TRACKER_CONNECTIONS_TABLE,
        &connection.connection_id,
        &prefixed(&connection),
    );
    let binding_record = serde_json::json!({ "repositoryIdentity": repository_identity.as_str(), "binding": binding });
    write_row(&write, store::TRACKER_BINDINGS_TABLE, &binding_key, &prefixed(&binding_record));
    write.commit().unwrap();
    (database, path)
}

fn legacy_view_row(worktree: &Path, stamp: u64) -> (String, Vec<u8>) {
    let key = store::worktree_view_state_key(worktree).unwrap();
    let mut value = vec![1];
    value.extend(stamp.to_be_bytes());
    value.extend(serde_json::to_vec(&(key.clone(), view_state(worktree))).unwrap());
    (key, value)
}

fn add_legacy_view_state(
    database: &redb::Database,
    worktree: &Path,
    stamp: u64,
) -> (String, Vec<u8>) {
    let row = legacy_view_row(worktree, stamp);
    let write = database.begin_write().unwrap();
    write_row(&write, store::WORKTREE_VIEW_STATE_TABLE, &row.0, &row.1);
    write.commit().unwrap();
    row
}

fn durable_view_rows(root: &Path) -> Vec<(String, Vec<u8>)> {
    let connection = rusqlite::Connection::open(root.join("state.sqlite3")).unwrap();
    sqlite_rows(&connection, "durable_worktree_view_state", false)
}

fn assert_durable_table_population(connection: &rusqlite::Connection) {
    let mut query = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name GLOB 'durable_*' AND name != 'durable_import_completion'")
        .unwrap();
    let actual: std::collections::BTreeSet<String> =
        query.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(!actual.is_empty());
    let expected: std::collections::BTreeSet<String> =
        TABLES.into_iter().map(str::to_owned).collect();
    assert_eq!(actual, expected);
}

fn assert_no_imported_rows(connection: &rusqlite::Connection, existing_table: Option<&str>) {
    assert_durable_table_population(connection);
    for table in TABLES {
        if Some(table) == existing_table {
            continue;
        }
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table} must remain empty after migration failure");
    }
}

fn assert_unverifiable_worktree_recovery(load: &store::WorktreeViewStateLoad, path: &Path) {
    assert_eq!(load.recoveries.len(), 1);
    assert!(matches!(
        load.recoveries.as_slice(),
        [shared_errors::Error::ViewStateRecovery { worktree_path, detail }]
            if worktree_path == path
                && detail.starts_with(
                    "saved view retained because its worktree identity cannot be verified: "
                )
    ));
}

fn assert_replaced_worktree_recovery(load: &store::WorktreeViewStateLoad, path: &Path) {
    assert_eq!(load.recoveries.len(), 1);
    assert!(matches!(
        load.recoveries.as_slice(),
        [shared_errors::Error::ViewStateRecovery { worktree_path, detail }]
            if worktree_path == path && detail == "saved worktree identity is no longer present"
    ));
}

#[test]
fn malformed_legacy_rows_roll_back_all_imported_rows() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), true);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    assert_no_imported_rows(&connection, None);
    let marker: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(marker, 0);
}

#[test]
fn mid_table_conflict_rolls_back_all_imported_rows() {
    const ROWS_BEYOND_RENDEZVOUS: usize = 16;
    const CONFLICT_ROW_INDEX: usize = ROWS_BEYOND_RENDEZVOUS / 2;
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
        let payload = prefixed(&AccountRegistry::default());
        for index in 0..ROWS_BEYOND_RENDEZVOUS {
            table.insert(format!("registry-{index:02}").as_str(), payload.as_slice()).unwrap();
        }
        table.insert("zz-malformed", &[1_u8, b'{'][..]).unwrap();
        const EXISTING_AND_MALFORMED_ROWS: usize = 2;
        assert_eq!(
            table.len().unwrap() as usize,
            ROWS_BEYOND_RENDEZVOUS + EXISTING_AND_MALFORMED_ROWS
        );
    }
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO durable_account_registry (record_key, payload) VALUES (?1, ?2)",
            (format!("registry-{CONFLICT_ROW_INDEX:02}"), vec![255_u8]),
        )
        .unwrap();
    let error = store::migrate_legacy_durable_state(&database, &sql, &path).unwrap_err();
    assert!(matches!(
        error,
        shared_errors::Error::Store { operation: "durable_put_if_absent_or_same", .. }
    ));
    assert_no_imported_rows(&connection, Some("durable_account_registry"));
    let conflicting: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(conflicting, 1);
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, 0);
}

#[test]
fn populated_legacy_state_imports_once_and_never_replays_a_revoked_gui_grant() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    let expected_rows: Vec<ImportedTableRows> = LEGACY_TABLES
        .iter()
        .map(|(legacy_table, sqlite_table, security)| {
            (*sqlite_table, *security, expected_legacy_rows(&database, *legacy_table, sqlite_table))
        })
        .collect();
    let outcome = store::migrate_legacy_durable_state(&database, &sql, &path).unwrap();
    let store::LegacyDurableMigration::Migrated { counts } = outcome else {
        panic!("populated fixture must import");
    };
    assert_eq!(counts.len(), store::LEGACY_DURABLE_TABLE_COUNT);
    assert!(counts.values().all(|count| *count >= 1));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for table in TABLES {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert!(count >= 1, "populated legacy table {table} must import");
    }
    for (sqlite_table, security, rows) in expected_rows {
        assert_eq!(
            sqlite_rows(&connection, sqlite_table, security),
            rows,
            "{sqlite_table} must retain exact legacy key and payload bytes",
        );
    }
    let cli_grant: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_authorized_repositories \
             WHERE grantee = ?1 AND record_key = ?2",
            (CLI_GRANTEE, AUTHORIZED_IDENTITY),
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cli_grant, 0, "legacy GUI grants must not authorize the CLI");
    let cli_consent: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_remote_deployment_consent \
             WHERE grantee = ?1",
            [CLI_GRANTEE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cli_consent, 0, "legacy GUI consents must not authorize the CLI");
    let (marker_source, marker_version, marker_counts): (String, i64, String) = connection
        .query_row(
            "SELECT source_path, source_version, imported_counts \
             FROM durable_import_completion WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(marker_source, path.to_str().unwrap());
    assert_eq!(marker_version, 11);
    let marker_counts: std::collections::BTreeMap<String, u64> =
        serde_json::from_str(&marker_counts).unwrap();
    assert_eq!(marker_counts, counts);
    connection
        .execute(
            "DELETE FROM durable_authorized_repositories WHERE grantee = ?1 AND record_key = ?2",
            (GUI_GRANTEE, AUTHORIZED_IDENTITY),
        )
        .unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::AlreadyFinalized
    ));
    let revoked: i64 = connection.query_row(
        "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = ?1 AND record_key = ?2",
        (GUI_GRANTEE, AUTHORIZED_IDENTITY),
        |row| row.get(0),
    ).unwrap();
    assert_eq!(revoked, 0);
    assert!(store::migrate_legacy_durable_state(&database, &sql, root.path()).is_err());
}

#[test]
fn direct_open_preserves_schema_eleven_until_durable_import() {
    let root = tempfile::tempdir().unwrap();
    let (database, source) = legacy_database(root.path(), false);
    let expected_rows: Vec<ImportedTableRows> = LEGACY_TABLES
        .iter()
        .map(|(legacy_table, sqlite_table, security)| {
            (*sqlite_table, *security, expected_legacy_rows(&database, *legacy_table, sqlite_table))
        })
        .collect();
    assert_eq!(expected_rows.len(), store::LEGACY_DURABLE_TABLE_COUNT);
    assert!(expected_rows.iter().all(|(_, _, rows)| !rows.is_empty()));
    drop(database);

    assert!(matches!(
        store::open_or_create(&source),
        Err(shared_errors::Error::Store { operation: "legacy_durable_migration", .. })
    ));
    let legacy = store::open_for_durable_migration(&source).unwrap();
    let read = legacy.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(
        meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(),
        LEGACY_SCHEMA_VERSION
    );
    drop(meta);
    drop(read);
    drop(legacy);

    let sql = store::open_app_sql_store(root.path()).unwrap();
    let cache = store::open_gui_cache_store(root.path(), &sql).unwrap();
    let read = cache.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(
        meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(),
        store::SCHEMA_VERSION
    );
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for (table, security, rows) in expected_rows {
        assert_eq!(sqlite_rows(&connection, table, security), rows);
    }
}

#[test]
fn legacy_durable_state_adopts_to_gui_cache_and_reopens_without_replaying_sql_rows() {
    let root = tempfile::tempdir().unwrap();
    let (database, source) = legacy_database(root.path(), false);
    let expected_rows: Vec<ImportedTableRows> = LEGACY_TABLES
        .iter()
        .map(|(legacy_table, sqlite_table, security)| {
            (*sqlite_table, *security, expected_legacy_rows(&database, *legacy_table, sqlite_table))
        })
        .collect();
    drop(database);

    let sql = store::open_app_sql_store(root.path()).unwrap();
    let cache = store::open_gui_cache_store(root.path(), &sql).unwrap();
    assert!(!source.exists(), "adoption must remove only the completed legacy source path");
    let destination = root.path().join("cache-gui.redb");
    assert!(destination.is_file());
    assert_eq!(store::store_identity(&cache, &sql).unwrap().file_name, "cache-gui.redb");

    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for (sqlite_table, security, rows) in &expected_rows {
        assert_eq!(
            sqlite_rows(&connection, sqlite_table, *security),
            rows.clone(),
            "adoption must preserve {sqlite_table} rows in SQLite",
        );
    }
    drop(cache);

    let reopened = store::open_gui_cache_store(root.path(), &sql).unwrap();
    assert_eq!(store::store_identity(&reopened, &sql).unwrap().file_name, "cache-gui.redb");
    for (sqlite_table, security, rows) in &expected_rows {
        assert_eq!(
            sqlite_rows(&connection, sqlite_table, *security),
            rows.clone(),
            "reopen must not replay {sqlite_table} rows",
        );
    }
}

#[test]
fn legacy_adoption_retains_a_deleted_worktree_view_and_reopens_healthy_views() {
    let root = tempfile::tempdir().unwrap();
    let (database, source) = legacy_database(root.path(), false);
    let deleted = root.path().join("repository");
    let deleted_row = legacy_view_row(&deleted, 1);
    let healthy = root.path().join("healthy");
    std::fs::create_dir(&healthy).unwrap();
    let healthy_row = add_legacy_view_state(&database, &healthy, 2);
    let mut expected_rows = vec![deleted_row.clone(), healthy_row.clone()];
    expected_rows.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    std::fs::remove_dir(&deleted).unwrap();
    drop(database);

    let sql = store::open_app_sql_store(root.path()).unwrap();
    let cache = store::open_gui_cache_store(root.path(), &sql).unwrap();
    assert!(!source.exists());
    let loaded = store::load_worktree_view_states(&sql).unwrap();
    assert_eq!(loaded.states.len(), 1);
    assert_eq!(loaded.states[0].worktree_path, healthy.to_string_lossy());
    assert_unverifiable_worktree_recovery(&loaded, &deleted);
    assert_eq!(durable_view_rows(root.path()), expected_rows);

    drop(cache);
    let reopened = store::open_gui_cache_store(root.path(), &sql).unwrap();
    let reloaded = store::load_worktree_view_states(&sql).unwrap();
    assert_eq!(reloaded.states.len(), 1);
    assert_eq!(reloaded.states[0].worktree_path, healthy.to_string_lossy());
    assert_unverifiable_worktree_recovery(&reloaded, &deleted);
    assert_eq!(durable_view_rows(root.path()), expected_rows);
    drop(reopened);
}

#[test]
fn legacy_adoption_retains_a_replaced_worktree_view_and_reopens_healthy_views() {
    let root = tempfile::tempdir().unwrap();
    let (database, source) = legacy_database(root.path(), false);
    let replaced = root.path().join("repository");
    let replaced_row = legacy_view_row(&replaced, 1);
    let healthy = root.path().join("healthy");
    std::fs::create_dir(&healthy).unwrap();
    let healthy_row = add_legacy_view_state(&database, &healthy, 2);
    let mut expected_rows = vec![replaced_row.clone(), healthy_row.clone()];
    expected_rows.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let retained = root.path().join("retained-original");
    std::fs::rename(&replaced, &retained).unwrap();
    std::fs::create_dir(&replaced).unwrap();
    assert_ne!(
        store::worktree_view_state_key(&replaced).unwrap(),
        replaced_row.0,
        "the fixture must preserve the old inode while replacing the path"
    );
    drop(database);

    let sql = store::open_app_sql_store(root.path()).unwrap();
    let cache = store::open_gui_cache_store(root.path(), &sql).unwrap();
    assert!(!source.exists());
    let loaded = store::load_worktree_view_states(&sql).unwrap();
    assert_eq!(loaded.states.len(), 1);
    assert_eq!(loaded.states[0].worktree_path, healthy.to_string_lossy());
    assert_replaced_worktree_recovery(&loaded, &replaced);
    assert_eq!(durable_view_rows(root.path()), expected_rows);

    drop(cache);
    let reopened = store::open_gui_cache_store(root.path(), &sql).unwrap();
    let reloaded = store::load_worktree_view_states(&sql).unwrap();
    assert_eq!(reloaded.states.len(), 1);
    assert_eq!(reloaded.states[0].worktree_path, healthy.to_string_lossy());
    assert_replaced_worktree_recovery(&reloaded, &replaced);
    assert_eq!(durable_view_rows(root.path()), expected_rows);
    drop(reopened);
}

#[test]
fn committed_legacy_marker_finalizes_a_v11_restart_without_replaying_a_revoked_sql_grant() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    let mut legacy_grants = legacy_rows(&database, store::AUTHORIZED_REPOSITORY_TABLE);
    let legacy_grant = legacy_grants.pop().unwrap();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    connection.execute(
        "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES (?1, ?2, ?3)",
        (GUI_GRANTEE, legacy_grant.0.as_str(), legacy_grant.1),
    ).unwrap();
    let counts: std::collections::BTreeMap<String, u64> =
        TABLES.iter().map(|table| ((*table).to_owned(), 1)).collect();
    connection.execute(
        "INSERT INTO durable_import_completion (singleton, migration_id, source_path, source_version, imported_counts) VALUES (1, ?1, ?2, 11, ?3)",
        (store::LEGACY_DURABLE_MIGRATION_ID, path.to_str().unwrap(), serde_json::to_string(&counts).unwrap()),
    ).unwrap();
    connection
        .execute(
            "DELETE FROM durable_authorized_repositories WHERE grantee = ?1 AND record_key = ?2",
            (GUI_GRANTEE, AUTHORIZED_IDENTITY),
        )
        .unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::FinalizedRecovery
    ));
    let restored: i64 = connection.query_row(
        "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = ?1 AND record_key = ?2",
        (GUI_GRANTEE, AUTHORIZED_IDENTITY), |row| row.get(0),
    ).unwrap();
    assert_eq!(restored, 0);
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        12
    );
}

#[test]
fn corrupt_completion_markers_refuse_legacy_replay() {
    for (migration_id, source_version, counts, ignore_checks) in [
        (store::LEGACY_DURABLE_MIGRATION_ID, 11_i64, "not-json", false),
        (store::LEGACY_DURABLE_MIGRATION_ID, 11_i64, "{}", false),
        (store::LEGACY_DURABLE_MIGRATION_ID, 0_i64, "{}", false),
        (store::LEGACY_DURABLE_MIGRATION_ID, 12_i64, "{}", true),
        ("unexpected-migration", 11_i64, "{}", true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (database, path) = legacy_database(root.path(), false);
        let sql = store::open_app_sql_store(root.path()).unwrap();
        let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
        if ignore_checks {
            connection.execute("PRAGMA ignore_check_constraints = ON", []).unwrap();
        }
        connection
            .execute(
                "INSERT INTO durable_import_completion \
             (singleton, migration_id, source_path, source_version, imported_counts) \
             VALUES (1, ?1, ?2, ?3, ?4)",
                (migration_id, path.to_str().unwrap(), source_version, counts),
            )
            .unwrap();
        assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
        let imported: i64 = connection
            .query_row("SELECT COUNT(*) FROM durable_app_settings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(imported, 0, "corrupt marker must prevent legacy replay");
    }
}

#[test]
fn fresh_initialization_survives_reopen_with_a_zero_count_completion_marker() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state.redb");
    let sql = store::open_app_sql_store(root.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &path).unwrap();
    let database = store::open_or_create(&path).unwrap();
    drop(database);

    let database = store::open_for_durable_migration(&path).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::AlreadyFinalized
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let (migration_id, source_version, imported_counts): (String, i64, String) = connection
        .query_row(
            "SELECT migration_id, source_version, imported_counts \
             FROM durable_import_completion WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(migration_id, store::FRESH_DURABLE_MIGRATION_ID);
    assert_eq!(source_version, 0);
    let imported_counts: std::collections::BTreeMap<String, u64> =
        serde_json::from_str(&imported_counts).unwrap();
    assert_eq!(imported_counts.len(), store::LEGACY_DURABLE_TABLE_COUNT);
    assert!(imported_counts.values().all(|count| *count == 0));
}

#[test]
fn fresh_completion_marker_refuses_to_finalize_schema_eleven() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &path).unwrap();

    assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
    let read = database.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 11);
    drop(meta);
    assert_eq!(
        read.open_table(store::APP_SETTINGS_TABLE).unwrap().len().unwrap(),
        1,
        "a fresh marker must not delete legacy durable state",
    );
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_app_settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, 0, "a fresh marker must not import schema eleven rows");
}

#[test]
fn missing_legacy_table_refuses_without_creating_sql_rows_or_a_marker() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    assert!(write.delete_table(store::TRACKER_BINDINGS_TABLE).unwrap());
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for table in TABLES {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "missing legacy table must leave {table} empty");
    }
    let marker: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(marker, 0);
}

#[test]
fn validated_marker_with_schema_eleven_finalizes_without_reimporting() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    let counts: std::collections::BTreeMap<String, u64> =
        TABLES.iter().map(|table| ((*table).to_owned(), 1_u64)).collect();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO durable_import_completion \
         (singleton, migration_id, source_path, source_version, imported_counts) \
         VALUES (1, ?1, ?2, 11, ?3)",
            (
                store::LEGACY_DURABLE_MIGRATION_ID,
                path.to_str().unwrap(),
                serde_json::to_string(&counts).unwrap(),
            ),
        )
        .unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::FinalizedRecovery
    ));
    let read = database.begin_read().unwrap();
    let schema = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(schema.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 12);
    drop(schema);
    let tables: std::collections::BTreeSet<String> =
        read.list_tables().unwrap().map(|table| table.name().to_owned()).collect();
    for table in [
        store::APP_SETTINGS_TABLE.name(),
        store::WORKSPACE_SESSION_TABLE.name(),
        store::WORKTREE_VIEW_STATE_TABLE.name(),
        store::PROVIDER_PROFILES_TABLE.name(),
        store::AUTHORIZED_REPOSITORY_TABLE.name(),
        store::REMOTE_DEPLOYMENT_CONSENT_TABLE.name(),
        store::REPOSITORY_CONFIGURATION_TABLE.name(),
        store::ACCOUNT_REGISTRY_TABLE.name(),
        store::TRACKER_CONNECTIONS_TABLE.name(),
        store::TRACKER_BINDINGS_TABLE.name(),
    ] {
        assert!(!tables.contains(table), "finalization must remove {table}");
    }
}

#[test]
fn pre_eleven_legacy_store_prepares_and_finalizes_without_exposing_schema_eleven() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 1).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let read = database.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 12);
    drop(meta);
    drop(read);
    let cache_key = store::commit_graph_cache_key("repository", &[]);
    store::put_commit_graph(&database, &cache_key, &[]).unwrap();
    assert!(matches!(
        store::get_commit_graph(&database, &cache_key).unwrap(),
        Some(nodes) if nodes.is_empty()
    ));
}

#[test]
fn schema_eight_fixture_creates_missing_configuration_and_registry_before_coordinator_import() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    assert!(write.delete_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap());
    assert!(write.delete_table(store::ACCOUNT_REGISTRY_TABLE).unwrap());
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 8).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let sessions: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_workspace_session", [], |row| row.get(0))
        .unwrap();
    let configurations: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_repository_configuration", [], |row| row.get(0))
        .unwrap();
    let registries: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sessions, 1);
    assert_eq!(configurations, 0);
    assert_eq!(registries, 0);
}

#[test]
fn schema_nine_fixture_preserves_configuration_and_creates_missing_registry_before_coordinator_import()
 {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    assert!(write.delete_table(store::ACCOUNT_REGISTRY_TABLE).unwrap());
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 9).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let sessions: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_workspace_session", [], |row| row.get(0))
        .unwrap();
    let configurations: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_repository_configuration", [], |row| row.get(0))
        .unwrap();
    let registries: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sessions, 1);
    assert_eq!(configurations, 1);
    assert_eq!(registries, 0);
}

#[test]
fn schema_one_fixture_creates_later_durable_tables_before_coordinator_import() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let signature = shared_types::Signature {
        name: "Fixture".into(),
        email: "fixture@example.test".into(),
        timestamp: 1,
        offset_minutes: 0,
    };
    let node = shared_types::CommitNode {
        sha: "1".repeat(40),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "preserved".into(),
        body: None,
    };
    store::put_cached_commit_nodes(&database, "repository", std::slice::from_ref(&node)).unwrap();
    let write = database.begin_write().unwrap();
    for table in [
        store::WORKTREE_VIEW_STATE_TABLE,
        store::APP_SETTINGS_TABLE,
        store::WORKSPACE_SESSION_TABLE,
        store::PROVIDER_PROFILES_TABLE,
        store::AUTHORIZED_REPOSITORY_TABLE,
        store::REMOTE_DEPLOYMENT_CONSENT_TABLE,
        store::REPOSITORY_CONFIGURATION_TABLE,
        store::ACCOUNT_REGISTRY_TABLE,
        store::TRACKER_CONNECTIONS_TABLE,
        store::TRACKER_BINDINGS_TABLE,
    ] {
        assert!(write.delete_table(table).unwrap());
    }
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 1).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for table in TABLES {
        let rows: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0, "schema-one fixture must create empty SQL {table}");
    }
    let restored =
        store::get_cached_commit_nodes(&database, "repository", std::slice::from_ref(&node.sha))
            .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].summary, node.summary);
    let read = database.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 12);
}

#[test]
fn schema_six_fixture_preserves_provider_rows_and_creates_later_empty_sql_tables() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    for table in [
        store::AUTHORIZED_REPOSITORY_TABLE,
        store::REMOTE_DEPLOYMENT_CONSENT_TABLE,
        store::REPOSITORY_CONFIGURATION_TABLE,
        store::ACCOUNT_REGISTRY_TABLE,
        store::TRACKER_CONNECTIONS_TABLE,
        store::TRACKER_BINDINGS_TABLE,
    ] {
        assert!(write.delete_table(table).unwrap());
    }
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 6).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let providers: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_provider_profiles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(providers, 1);
    for table in [
        "durable_authorized_repositories",
        "durable_remote_deployment_consent",
        "durable_repository_configuration",
        "durable_account_registry",
        "durable_tracker_connections",
        "durable_tracker_bindings",
    ] {
        let rows: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        12
    );
}

#[test]
fn schema_seven_fixture_preserves_provider_rows_and_creates_later_empty_sql_tables() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let write = database.begin_write().unwrap();
    for table in [
        store::REMOTE_DEPLOYMENT_CONSENT_TABLE,
        store::REPOSITORY_CONFIGURATION_TABLE,
        store::ACCOUNT_REGISTRY_TABLE,
        store::TRACKER_CONNECTIONS_TABLE,
        store::TRACKER_BINDINGS_TABLE,
    ] {
        assert!(write.delete_table(table).unwrap());
    }
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 7).unwrap();
    write.commit().unwrap();
    let sql = store::open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let providers: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_provider_profiles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(providers, 1);
    for table in [
        "durable_remote_deployment_consent",
        "durable_repository_configuration",
        "durable_account_registry",
        "durable_tracker_connections",
        "durable_tracker_bindings",
    ] {
        let rows: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        12
    );
}

#[test]
fn schema_twelve_marker_with_a_legacy_table_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    store::migrate_legacy_durable_state(&database, &sql, &path).unwrap();
    let write = database.begin_write().unwrap();
    write.open_table(store::APP_SETTINGS_TABLE).unwrap();
    write.commit().unwrap();
    assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
}

#[test]
fn late_security_conflict_rolls_back_before_retry() {
    let root = tempfile::tempdir().unwrap();
    let (database, path) = legacy_database(root.path(), false);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) \
         VALUES (?1, ?2, ?3)",
            (GUI_GRANTEE, AUTHORIZED_IDENTITY, vec![255_u8]),
        )
        .unwrap();
    assert!(store::migrate_legacy_durable_state(&database, &sql, &path).is_err());
    assert_no_imported_rows(&connection, Some("durable_authorized_repositories"));
    let conflicting: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_authorized_repositories", [], |row| row.get(0))
        .unwrap();
    assert_eq!(conflicting, 1);
    let marker: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(marker, 0, "a conflict must not record migration completion");
    connection
        .execute(
            "DELETE FROM durable_authorized_repositories WHERE grantee = ?1 AND record_key = ?2",
            (GUI_GRANTEE, AUTHORIZED_IDENTITY),
        )
        .unwrap();
    assert!(matches!(
        store::migrate_legacy_durable_state(&database, &sql, &path).unwrap(),
        store::LegacyDurableMigration::Migrated { .. }
    ));
}
