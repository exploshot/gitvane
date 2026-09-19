use rusqlite::params;
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, McpDecision, McpPolicy, McpPolicyEntry,
    RepositoryConfiguration, SkillReference,
};
use store::{
    get_repository_configuration, list_repository_configurations, open_app_sql_store,
    put_repository_configuration, repository_configuration_identity, sql_database_path,
    MAX_REPOSITORY_IDENTITY_BYTES, REPOSITORY_CONFIGURATION_ENCODING_VERSION,
    REPOSITORY_CONFIGURATION_LAYER_LIMIT, REPOSITORY_CONFIGURATION_TABLE_LIMIT,
};
const A: &str = "directory:1:1";
const B: &str = "directory:1:2";
fn branch(value: &str) -> ConfigurationScope {
    ConfigurationScope::BranchPattern { pattern: value.into() }
}
fn configuration(scope: ConfigurationScope, value: &str) -> RepositoryConfiguration {
    RepositoryConfiguration::new(
        scope,
        vec![ConfigurationRule { id: "format".into(), enabled: true, value: value.into() }],
        vec![SkillReference { id: "review".into(), enabled: true, revision: None }],
        McpPolicy {
            default_decision: McpDecision::Deny,
            entries: vec![McpPolicyEntry {
                server: "filesystem".into(),
                tool: "read.file".into(),
                decision: McpDecision::Allow,
            }],
        },
    )
    .unwrap()
}
fn insert(root: &std::path::Path, key: &str, payload: &[u8]) {
    let connection = rusqlite::Connection::open(sql_database_path(root)).unwrap();
    connection.execute("INSERT INTO durable_repository_configuration (record_key, payload) VALUES (?1, ?2) ON CONFLICT(record_key) DO UPDATE SET payload = excluded.payload", params![key, payload]).unwrap();
}
fn key(identity: &str, scope: &ConfigurationScope) -> String {
    format!("{identity}\x1f{}", scope.scope_key())
}

#[test]
fn full_configuration_fields_survive_reopen_and_same_scope_replaces() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let first = configuration(ConfigurationScope::Repository, "first");
    let replacement = configuration(ConfigurationScope::Repository, "second");
    put_repository_configuration(&store, A, &first).unwrap();
    put_repository_configuration(&store, A, &replacement).unwrap();
    drop(store);
    let store = open_app_sql_store(root.path()).unwrap();
    let loaded =
        get_repository_configuration(&store, A, &ConfigurationScope::Repository).unwrap().unwrap();
    assert_eq!(loaded, replacement);
    assert!(get_repository_configuration(&store, A, &branch("unwritten/*")).unwrap().is_none());
}
#[test]
fn list_is_repository_scoped_and_layer_capped() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let owned = vec![
        configuration(ConfigurationScope::Repository, "repository"),
        configuration(branch("release/*"), "release"),
        configuration(ConfigurationScope::Worktree { worktree_identity: B.into() }, "worktree"),
    ];
    assert_eq!(owned.len(), 3);
    for layer in &owned {
        put_repository_configuration(&store, A, layer).unwrap();
    }
    put_repository_configuration(
        &store,
        B,
        &configuration(ConfigurationScope::Repository, "other"),
    )
    .unwrap();
    let load = list_repository_configurations(&store, A).unwrap();
    assert_eq!(load.recoveries.len(), 0);
    assert_eq!(load.layers.len(), owned.len());
    let mut identities: Vec<_> = load
        .layers
        .iter()
        .map(|layer| (layer.scope().clone(), layer.rules()[0].value.clone()))
        .collect();
    identities.sort_by_key(|(_, value)| value.clone());
    assert_eq!(
        identities,
        vec![
            (branch("release/*"), "release".into()),
            (ConfigurationScope::Repository, "repository".into()),
            (ConfigurationScope::Worktree { worktree_identity: B.into() }, "worktree".into())
        ]
    );
    let neighbour = list_repository_configurations(&store, B).unwrap();
    assert!(neighbour.recoveries.is_empty());
    assert_eq!(neighbour.layers, vec![configuration(ConfigurationScope::Repository, "other")]);
    for index in owned.len()..REPOSITORY_CONFIGURATION_LAYER_LIMIT {
        put_repository_configuration(
            &store,
            A,
            &configuration(branch(&format!("r/{index}")), "layer"),
        )
        .unwrap();
    }
    assert!(put_repository_configuration(&store, A, &configuration(branch("overflow"), "layer"))
        .is_err());
}

#[test]
fn externally_inserted_over_cap_configuration_rows_are_refused() {
    let root = tempfile::tempdir().unwrap();
    drop(open_app_sql_store(root.path()).unwrap());
    let scope = ConfigurationScope::Repository;
    for index in 0..=REPOSITORY_CONFIGURATION_TABLE_LIMIT {
        insert(root.path(), &format!("external-{index}\x1f{}", scope.scope_key()), b"\x01{}");
    }
    let store = open_app_sql_store(root.path()).unwrap();
    assert!(list_repository_configurations(&store, A).is_err());
}

#[test]
fn externally_inserted_over_layer_limit_rows_are_refused_for_one_repository() {
    let root = tempfile::tempdir().unwrap();
    drop(open_app_sql_store(root.path()).unwrap());
    for index in 0..=REPOSITORY_CONFIGURATION_LAYER_LIMIT {
        insert(root.path(), &key(A, &branch(&format!("external/{index}"))), b"\x01{}");
    }
    assert!(list_repository_configurations(&open_app_sql_store(root.path()).unwrap(), A).is_err());
}
#[test]
fn corrupted_misfiled_and_invalid_identity_rows_are_not_accepted() {
    let root = tempfile::tempdir().unwrap();
    drop(open_app_sql_store(root.path()).unwrap());
    let repository = ConfigurationScope::Repository;
    insert(root.path(), &key(A, &repository), b"bad");
    let store = open_app_sql_store(root.path()).unwrap();
    assert!(get_repository_configuration(&store, A, &repository).is_err());
    let recovery = list_repository_configurations(&store, A).unwrap();
    assert_eq!(recovery.layers.len(), 0);
    assert!(!recovery.recoveries.is_empty());
    drop(store);
    let planted = configuration(ConfigurationScope::Repository, "planted");
    let mut payload = vec![REPOSITORY_CONFIGURATION_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&planted).unwrap());
    let foreign = branch("release/*");
    insert(root.path(), &key(A, &foreign), &payload);
    assert!(get_repository_configuration(&open_app_sql_store(root.path()).unwrap(), A, &foreign)
        .is_err());
    let rejected = [
        String::new(),
        "has space".into(),
        "has\x1fseparator".into(),
        "a".repeat(MAX_REPOSITORY_IDENTITY_BYTES + 1),
    ];
    assert_eq!(rejected.len(), 4);
    let store = open_app_sql_store(root.path()).unwrap();
    for identity in rejected {
        assert!(get_repository_configuration(&store, &identity, &repository).is_err());
        assert!(list_repository_configurations(&store, &identity).is_err());
        assert!(put_repository_configuration(
            &store,
            &identity,
            &configuration(ConfigurationScope::Repository, "x")
        )
        .is_err());
    }
}
#[test]
fn table_cap_updates_existing_key_and_refuses_new_key_and_directory_identity_is_stable() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    put_repository_configuration(
        &store,
        A,
        &configuration(ConfigurationScope::Repository, "first"),
    )
    .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    for index in 1..REPOSITORY_CONFIGURATION_TABLE_LIMIT {
        connection.execute("INSERT INTO durable_repository_configuration (record_key, payload) VALUES (?1, ?2)",params![format!("f-{index}\x1frepository"),b"x"]).unwrap();
    }
    drop(connection);
    let store = open_app_sql_store(root.path()).unwrap();
    put_repository_configuration(
        &store,
        A,
        &configuration(ConfigurationScope::Repository, "second"),
    )
    .unwrap();
    assert_eq!(
        get_repository_configuration(&store, A, &ConfigurationScope::Repository)
            .unwrap()
            .unwrap()
            .rules()[0]
            .value,
        "second"
    );
    assert!(put_repository_configuration(
        &store,
        B,
        &configuration(ConfigurationScope::Repository, "third")
    )
    .is_err());
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(
        repository_configuration_identity(directory.path()).unwrap(),
        repository_configuration_identity(directory.path()).unwrap()
    );
    let file = directory.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(repository_configuration_identity(&file).is_err());
}
