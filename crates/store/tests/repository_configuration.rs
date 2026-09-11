use redb::{ReadableTableMetadata, TableHandle};
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, McpDecision, McpPolicy, McpPolicyEntry,
    RepositoryConfiguration, SkillReference, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::path::PathBuf;

const SCHEMA_BEFORE_CONFIGURATION: u32 = 8;
const SCHEMA_WITH_CONFIGURATION: u32 = 9;
const CONFIGURATION_TABLE_NAME: &str = "repository_configuration_v1";
const IDENTITY_A: &str = "directory:16777232:1111111";
const IDENTITY_B: &str = "directory:16777232:2222222";
const SERVER: &str = "filesystem";
const TOOL: &str = "read.file";
const PRESERVED_ROW_FLOOR: u64 = 1;

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-repo-config-{name}-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn branch(pattern: &str) -> ConfigurationScope {
    ConfigurationScope::BranchPattern { pattern: pattern.to_owned() }
}

fn configuration(scope: ConfigurationScope, rule_value: &str) -> RepositoryConfiguration {
    RepositoryConfiguration::new(
        scope,
        vec![ConfigurationRule {
            id: "format".to_owned(),
            enabled: true,
            value: rule_value.to_owned(),
        }],
        vec![SkillReference { id: "review".to_owned(), enabled: true, revision: None }],
        McpPolicy {
            default_decision: McpDecision::Deny,
            entries: vec![McpPolicyEntry {
                server: SERVER.to_owned(),
                tool: TOOL.to_owned(),
                decision: McpDecision::Allow,
            }],
        },
    )
    .unwrap_or_else(|error| panic!("configuration rejected: {error}"))
}

#[test]
fn a_stored_layer_survives_a_store_reopen_and_round_trips_every_field() {
    let path = scratch_path("round-trip");
    let database = store::open_or_create(&path).unwrap();
    let written = configuration(ConfigurationScope::Repository, "rustfmt");
    store::put_repository_configuration(&database, IDENTITY_A, &written)
        .unwrap_or_else(|error| panic!("writing configuration failed: {error}"));
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    {
        let read = database.begin_read().unwrap();
        let table = read.open_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap();
        let population = table.len().unwrap();
        assert!(
            population >= PRESERVED_ROW_FLOOR,
            "reopened store must retain the configuration row, held {population}"
        );
    }

    let loaded =
        store::get_repository_configuration(&database, IDENTITY_A, &ConfigurationScope::Repository)
            .unwrap_or_else(|error| panic!("reading configuration failed: {error}"))
            .unwrap_or_else(|| panic!("the repository layer was absent after reopen"));
    assert_eq!(loaded, written);
    assert_eq!(loaded.schema_version(), REPOSITORY_CONFIGURATION_SCHEMA_VERSION);
    assert_eq!(loaded.rules().len(), 1);
    assert_eq!(loaded.rules()[0].value, "rustfmt");
    assert_eq!(loaded.skills().len(), 1);
    assert_eq!(loaded.mcp_policy().default_decision, McpDecision::Deny);
    assert!(loaded.mcp_policy().permits(SERVER, TOOL));

    let _ = std::fs::remove_file(&path);
}

#[test]
fn writing_the_same_scope_twice_replaces_the_layer_rather_than_adding_one() {
    let path = scratch_path("replace");
    let database = store::open_or_create(&path).unwrap();
    store::put_repository_configuration(
        &database,
        IDENTITY_A,
        &configuration(ConfigurationScope::Repository, "first"),
    )
    .unwrap_or_else(|error| panic!("writing configuration failed: {error}"));
    store::put_repository_configuration(
        &database,
        IDENTITY_A,
        &configuration(ConfigurationScope::Repository, "second"),
    )
    .unwrap_or_else(|error| panic!("rewriting configuration failed: {error}"));

    let load = store::list_repository_configurations(&database, IDENTITY_A)
        .unwrap_or_else(|error| panic!("listing configuration failed: {error}"));
    assert_eq!(load.recoveries.len(), 0);
    assert_eq!(load.layers.len(), 1);
    assert_eq!(load.layers[0].rules()[0].value, "second");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn updating_an_existing_key_at_the_table_cap_succeeds_but_a_new_key_is_refused() {
    let path = scratch_path("table-cap");
    let database = store::open_or_create(&path).unwrap();
    store::put_repository_configuration(
        &database,
        IDENTITY_A,
        &configuration(ConfigurationScope::Repository, "first"),
    )
    .unwrap_or_else(|error| panic!("seeding the existing row failed: {error}"));

    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap();
        for filler in 1..store::REPOSITORY_CONFIGURATION_TABLE_LIMIT {
            let key = format!("filler-{filler}\u{1f}repository");
            table.insert(key.as_str(), b"".as_slice()).unwrap();
        }
    }
    write.commit().unwrap();

    let read = database.begin_read().unwrap();
    let population = read.open_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap().len().unwrap();
    assert_eq!(population, store::REPOSITORY_CONFIGURATION_TABLE_LIMIT);
    drop(read);

    store::put_repository_configuration(
        &database,
        IDENTITY_A,
        &configuration(ConfigurationScope::Repository, "second"),
    )
    .unwrap_or_else(|error| panic!("updating the existing row at the cap failed: {error}"));
    let loaded =
        store::get_repository_configuration(&database, IDENTITY_A, &ConfigurationScope::Repository)
            .unwrap_or_else(|error| panic!("reading configuration failed: {error}"))
            .unwrap_or_else(|| panic!("the updated row was absent"));
    assert_eq!(loaded.rules()[0].value, "second");

    let refused = store::put_repository_configuration(
        &database,
        IDENTITY_B,
        &configuration(ConfigurationScope::Repository, "third"),
    );
    match refused {
        Err(shared_errors::Error::Store { operation, detail, .. }) => {
            assert_eq!(operation, "repository_configuration_validation");
            assert!(detail.contains("row limit"), "unexpected refusal detail: {detail}");
        }
        other => panic!("inserting a new key at the table cap must be refused, got {other:?}"),
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn listing_returns_every_scope_of_one_repository_and_nothing_of_another() {
    let path = scratch_path("list-by-scope");
    let database = store::open_or_create(&path).unwrap();
    let owned = vec![
        configuration(ConfigurationScope::Repository, "repository"),
        configuration(branch("release/*"), "release"),
        configuration(
            ConfigurationScope::Worktree { worktree_identity: IDENTITY_B.to_owned() },
            "worktree",
        ),
    ];
    assert_eq!(owned.len(), 3);
    for layer in &owned {
        store::put_repository_configuration(&database, IDENTITY_A, layer)
            .unwrap_or_else(|error| panic!("writing configuration failed: {error}"));
    }
    store::put_repository_configuration(
        &database,
        IDENTITY_B,
        &configuration(ConfigurationScope::Repository, "other-repository"),
    )
    .unwrap_or_else(|error| panic!("writing the neighbour configuration failed: {error}"));

    let load = store::list_repository_configurations(&database, IDENTITY_A)
        .unwrap_or_else(|error| panic!("listing configuration failed: {error}"));
    assert_eq!(load.recoveries.len(), 0);
    assert_eq!(load.layers.len(), owned.len());
    let mut values: Vec<String> =
        load.layers.iter().map(|layer| layer.rules()[0].value.clone()).collect();
    values.sort();
    assert_eq!(values, vec!["release", "repository", "worktree"]);

    let neighbour = store::list_repository_configurations(&database, IDENTITY_B)
        .unwrap_or_else(|error| panic!("listing the neighbour configuration failed: {error}"));
    assert_eq!(neighbour.layers.len(), 1);
    assert_eq!(neighbour.layers[0].rules()[0].value, "other-repository");

    let absent = store::get_repository_configuration(&database, IDENTITY_B, &branch("release/*"))
        .unwrap_or_else(|error| panic!("reading configuration failed: {error}"));
    let absent_scope = absent.as_ref().map(|layer| layer.scope().clone());
    assert!(absent.is_none(), "a scope never written must be absent, found {absent_scope:?}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn migration_from_schema_eight_preserves_rows_and_adds_an_empty_configuration_table() {
    let path = scratch_path("migrate-v8");
    let database = store::open_or_create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, SCHEMA_BEFORE_CONFIGURATION)
            .unwrap();
        write
            .open_table(store::WORKSPACE_SESSION_TABLE)
            .unwrap()
            .insert("preserved", b"durable".as_slice())
            .unwrap();
        write
            .open_table(store::AUTHORIZED_REPOSITORY_TABLE)
            .unwrap()
            .insert("directory:1:2", b"grant".as_slice())
            .unwrap();
        write
            .open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE)
            .unwrap()
            .insert("preserved", b"consent".as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    let read = database.begin_read().unwrap();

    let sessions = read.open_table(store::WORKSPACE_SESSION_TABLE).unwrap();
    let sessions_population = sessions.len().unwrap();
    assert!(
        sessions_population >= PRESERVED_ROW_FLOOR,
        "schema 8 fixture must retain its workspace session row, held {sessions_population}"
    );
    assert_eq!(sessions.get("preserved").unwrap().unwrap().value(), b"durable");

    let repositories = read.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
    let repositories_population = repositories.len().unwrap();
    assert!(
        repositories_population >= PRESERVED_ROW_FLOOR,
        "schema 8 fixture must retain its repository grant row, held {repositories_population}"
    );
    assert_eq!(repositories.get("directory:1:2").unwrap().unwrap().value(), b"grant");

    let consent = read.open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE).unwrap();
    let consent_population = consent.len().unwrap();
    assert!(
        consent_population >= PRESERVED_ROW_FLOOR,
        "schema 8 fixture must retain its consent row, held {consent_population}"
    );
    assert_eq!(consent.get("preserved").unwrap().unwrap().value(), b"consent");

    let configurations = read.open_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap();
    assert_eq!(configurations.len().unwrap(), 0);

    let migrated_schema_version = read
        .open_table(store::META_TABLE)
        .unwrap()
        .get(store::SCHEMA_VERSION_KEY)
        .unwrap()
        .unwrap()
        .value();
    assert_eq!(migrated_schema_version, store::SCHEMA_VERSION);
    assert!(
        migrated_schema_version >= SCHEMA_WITH_CONFIGURATION,
        "migrated store must reach at least schema {SCHEMA_WITH_CONFIGURATION}, reached {migrated_schema_version}"
    );
    assert_eq!(store::REPOSITORY_CONFIGURATION_TABLE.name(), CONFIGURATION_TABLE_NAME);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_layer_written_before_the_migration_is_readable_after_it() {
    let path = scratch_path("migrate-then-read");
    let database = store::open_or_create(&path).unwrap();
    let written = configuration(branch("release/*"), "survives");
    store::put_repository_configuration(&database, IDENTITY_A, &written)
        .unwrap_or_else(|error| panic!("writing configuration failed: {error}"));
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, SCHEMA_BEFORE_CONFIGURATION)
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    let load = store::list_repository_configurations(&database, IDENTITY_A)
        .unwrap_or_else(|error| panic!("listing configuration failed: {error}"));
    assert_eq!(load.recoveries.len(), 0);
    assert_eq!(load.layers.len(), 1);
    assert_eq!(load.layers[0], written);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_corrupt_configuration_row_is_refused_rather_than_read_as_policy() {
    let path = scratch_path("corrupt");
    let database = store::open_or_create(&path).unwrap();
    let separator = shared_types::repository_configuration::SCOPE_KEY_SEPARATOR;
    let scope = ConfigurationScope::Repository;
    let key = format!("{IDENTITY_A}{separator}{}", scope.scope_key());
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::REPOSITORY_CONFIGURATION_TABLE)
            .unwrap()
            .insert(key.as_str(), b"not a configuration record".as_slice())
            .unwrap();
    }
    write.commit().unwrap();

    match store::get_repository_configuration(&database, IDENTITY_A, &scope) {
        Err(shared_errors::Error::Store { operation, table, detail }) => {
            assert_eq!(table, CONFIGURATION_TABLE_NAME);
            assert_eq!(operation, "repository_configuration_validation");
            assert!(detail.contains("unsupported encoding"), "unexpected refusal detail: {detail}");
        }
        other => panic!("a corrupt configuration row must be refused, got {other:?}"),
    }

    let load = store::list_repository_configurations(&database, IDENTITY_A)
        .unwrap_or_else(|error| panic!("listing configuration failed: {error}"));
    assert_eq!(load.layers.len(), 0);
    let recoveries = load.recoveries.len();
    assert!(recoveries >= 1, "the corrupt row must surface as a recovery, saw {recoveries}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_record_filed_under_a_key_that_is_not_its_scope_is_refused() {
    let path = scratch_path("key-mismatch");
    let database = store::open_or_create(&path).unwrap();
    let separator = shared_types::repository_configuration::SCOPE_KEY_SEPARATOR;
    let planted = configuration(ConfigurationScope::Repository, "planted");
    let mut value = vec![store::REPOSITORY_CONFIGURATION_ENCODING_VERSION];
    value.extend(serde_json::to_vec(&planted).unwrap());
    let foreign = branch("release/*");
    let key = format!("{IDENTITY_A}{separator}{}", foreign.scope_key());
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::REPOSITORY_CONFIGURATION_TABLE)
            .unwrap()
            .insert(key.as_str(), value.as_slice())
            .unwrap();
    }
    write.commit().unwrap();

    match store::get_repository_configuration(&database, IDENTITY_A, &foreign) {
        Err(shared_errors::Error::Store { operation, detail, .. }) => {
            assert_eq!(operation, "repository_configuration_validation");
            assert!(
                detail.contains("does not match its scope"),
                "unexpected refusal detail: {detail}"
            );
        }
        other => panic!("a mislabelled configuration row must be refused, got {other:?}"),
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_repository_may_not_exceed_the_layer_limit() {
    let path = scratch_path("layer-limit");
    let database = store::open_or_create(&path).unwrap();
    let limit = store::REPOSITORY_CONFIGURATION_LAYER_LIMIT;
    assert!(limit >= 2, "the layer limit must be a real bound, saw {limit}");
    for index in 0..limit {
        store::put_repository_configuration(
            &database,
            IDENTITY_A,
            &configuration(branch(&format!("release/{index}")), "layer"),
        )
        .unwrap_or_else(|error| panic!("writing layer {index} failed: {error}"));
    }

    let load = store::list_repository_configurations(&database, IDENTITY_A)
        .unwrap_or_else(|error| panic!("listing configuration failed: {error}"));
    assert_eq!(load.layers.len(), limit);
    assert_eq!(load.recoveries.len(), 0);

    match store::put_repository_configuration(
        &database,
        IDENTITY_A,
        &configuration(branch("release/overflow"), "layer"),
    ) {
        Err(shared_errors::Error::Store { operation, detail, .. }) => {
            assert_eq!(operation, "repository_configuration_validation");
            assert!(detail.contains("layer limit"), "unexpected refusal detail: {detail}");
        }
        other => panic!("exceeding the layer limit must be refused, got {other:?}"),
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_identity_that_is_not_a_store_key_is_refused_by_every_entry_point() {
    let path = scratch_path("identity");
    let database = store::open_or_create(&path).unwrap();
    let rejected = vec![
        String::new(),
        "has space".to_owned(),
        "has\u{1f}separator".to_owned(),
        "a".repeat(store::MAX_REPOSITORY_IDENTITY_BYTES + 1),
    ];
    assert!(rejected.len() >= 4, "{} identity cases; the floor is 4", rejected.len());

    let mut refused = 0usize;
    for identity in &rejected {
        let read = store::get_repository_configuration(
            &database,
            identity,
            &ConfigurationScope::Repository,
        );
        let listed = store::list_repository_configurations(&database, identity);
        let written = store::put_repository_configuration(
            &database,
            identity,
            &configuration(ConfigurationScope::Repository, "rejected"),
        );
        assert!(read.is_err(), "identity {identity:?} was accepted by get");
        assert!(listed.is_err(), "identity {identity:?} was accepted by list");
        assert!(written.is_err(), "identity {identity:?} was accepted by put");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());

    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_repository_identity_of_a_directory_is_stable_and_directory_scoped() {
    let directory = tempfile::tempdir().unwrap();
    let first = store::repository_configuration_identity(directory.path())
        .unwrap_or_else(|error| panic!("identity failed: {error}"));
    let second = store::repository_configuration_identity(directory.path())
        .unwrap_or_else(|error| panic!("identity failed: {error}"));
    assert_eq!(first, second);
    assert!(first.starts_with("directory:"), "unexpected identity shape: {first}");

    let file = directory.path().join("not-a-directory");
    std::fs::write(&file, b"x").unwrap();
    match store::repository_configuration_identity(&file) {
        Err(shared_errors::Error::Validation { .. }) => {}
        other => panic!("a file must not yield a repository identity, got {other:?}"),
    }
}
