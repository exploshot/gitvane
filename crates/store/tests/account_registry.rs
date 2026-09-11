use redb::{ReadableTableMetadata, TableHandle};
use shared_errors::AccountRegistryRejection as Rejection;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountSelection,
    AccountToolKind, RemoteRepositoryKey, RepositoryAccountOverride, ToolAccountSelection,
    MAX_ACCOUNTS, MAX_FALLBACKS, MAX_KEYCHAIN_HANDLE_BYTES, MAX_LABEL_BYTES,
    MAX_REPOSITORY_OVERRIDES,
};
use std::path::PathBuf;

const SCHEMA_BEFORE_REGISTRY: u32 = 9;
const SCHEMA_WITH_REGISTRY: u32 = 10;
const REGISTRY_TABLE_NAME: &str = "account_registry_v1";
const PRESERVED_ROW_FLOOR: u64 = 1;
const DURABLE_TABLE_FLOOR: usize = 13;
const ID_A: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const ID_B: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const CREATED_AT: i64 = 1_757_000_000;
const UPDATED_AT: i64 = 1_757_000_100;
const HANDLE_SCHEME: &str = "keychain:";
const HANDLE: &str = "keychain:gitvane/account/codex-work";
const REMOTE_SSH: &str = "git@github.com:org/project.git";
const REMOTE_HTTPS: &str = "https://github.com/org/project.git";

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-account-registry-{name}-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn account_id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).unwrap()
}

fn profile(id: &str, tool: AccountToolKind) -> AccountProfile {
    AccountProfile {
        id: account_id(id),
        tool,
        label: format!("account {id}"),
        credential: AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
        enabled: true,
        created_at_unix_seconds: CREATED_AT,
        updated_at_unix_seconds: UPDATED_AT,
    }
}

fn selection(default_account: &str) -> AccountSelection {
    AccountSelection { default_account: account_id(default_account), fallbacks: Vec::new() }
}

fn max_length_accounts() -> Vec<AccountProfile> {
    let mut accounts = Vec::new();
    let mut index = 0u32;
    while accounts.len() < MAX_ACCOUNTS {
        index += 1;
        let generated = format!("{index:08x}-3b4e-4f5a-8b9c-0d1e2f3a4b5c");
        let mut account = profile(&generated, AccountToolKind::Codex);
        account.label = "l".repeat(MAX_LABEL_BYTES);
        let handle_body = "h".repeat(MAX_KEYCHAIN_HANDLE_BYTES - HANDLE_SCHEME.len());
        account.credential =
            AccountCredentialReference::ApiKey { handle: format!("{HANDLE_SCHEME}{handle_body}") };
        accounts.push(account);
    }
    accounts
}

fn max_fallback_override(
    index: usize,
    default_account: &AccountId,
    fallback_pool: &[AccountId],
) -> RepositoryAccountOverride {
    let remote = format!("https://github.com/org/project-{index:04}");
    RepositoryAccountOverride {
        repository: RemoteRepositoryKey::parse(&remote).unwrap(),
        tool: AccountToolKind::Codex,
        selection: AccountSelection {
            default_account: default_account.clone(),
            fallbacks: fallback_pool.to_vec(),
        },
    }
}

fn registry() -> AccountRegistry {
    AccountRegistry::new(
        vec![profile(ID_A, AccountToolKind::Codex), profile(ID_B, AccountToolKind::Codex)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: AccountSelection {
                default_account: account_id(ID_A),
                fallbacks: vec![account_id(ID_B)],
            },
        }],
        vec![RepositoryAccountOverride {
            repository: RemoteRepositoryKey::parse(REMOTE_SSH).unwrap(),
            tool: AccountToolKind::Codex,
            selection: selection(ID_B),
        }],
    )
    .unwrap()
}

#[test]
fn a_registry_round_trips_through_the_versioned_table() {
    let path = scratch_path("roundtrip");
    let database = store::open_or_create(&path).unwrap();
    assert!(store::get_account_registry(&database).unwrap().is_none());

    let stored = registry();
    store::put_account_registry(&database, &stored).unwrap();
    let loaded = store::get_account_registry(&database).unwrap().unwrap();
    assert_eq!(loaded, stored);
    assert_eq!(loaded.accounts().len(), 2);
    assert_eq!(loaded.repository_overrides().len(), 1);

    let by_https = RemoteRepositoryKey::parse(REMOTE_HTTPS).unwrap();
    let resolved = loaded.resolve(AccountToolKind::Codex, Some(&by_https)).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].id.as_str(), ID_B);

    let (population, encoded) = {
        let read = database.begin_read().unwrap();
        let table = read.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
        let population = table.len().unwrap();
        let raw = table.get(store::ACCOUNT_REGISTRY_CURRENT_KEY).unwrap().unwrap();
        (population, raw.value().to_vec())
    };
    assert_eq!(population, 1, "the singleton slot must hold one row, held {population}");
    assert_eq!(encoded.first(), Some(&store::ACCOUNT_REGISTRY_ENCODING_VERSION));
    let body = String::from_utf8(encoded[1..].to_vec()).unwrap();
    assert!(body.contains("keychain:"), "body {body}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn writing_the_registry_twice_replaces_the_single_slot() {
    let path = scratch_path("replace");
    let database = store::open_or_create(&path).unwrap();
    store::put_account_registry(&database, &registry()).unwrap();
    let replacement =
        AccountRegistry::new(vec![profile(ID_A, AccountToolKind::ClaudeCode)], vec![], vec![])
            .unwrap();
    store::put_account_registry(&database, &replacement).unwrap();

    let population = {
        let read = database.begin_read().unwrap();
        let table = read.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
        table.len().unwrap()
    };
    assert_eq!(population, store::ACCOUNT_REGISTRY_TABLE_LIMIT, "held {population}");

    let loaded = store::get_account_registry(&database).unwrap().unwrap();
    assert_eq!(loaded, replacement);
    assert_eq!(loaded.accounts().len(), 1);

    store::clear_account_registry(&database).unwrap();
    assert!(store::get_account_registry(&database).unwrap().is_none());

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_corrupt_or_foreign_record_is_refused_rather_than_defaulted() {
    let path = scratch_path("corrupt");
    let database = store::open_or_create(&path).unwrap();
    let cases: [&[u8]; 4] = [
        b"",
        b"\x01not json",
        b"\x02{}",
        br#"{"schemaVersion":1,"accounts":[],"globalSelections":[],"repositoryOverrides":[]}"#,
    ];
    assert!(cases.len() >= 4);
    for (index, body) in cases.into_iter().enumerate() {
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
            table.insert(store::ACCOUNT_REGISTRY_CURRENT_KEY, body).unwrap();
        }
        write.commit().unwrap();
        let outcome = store::get_account_registry(&database);
        assert!(outcome.is_err(), "case {index} must be refused");
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_largest_valid_registry_stays_inside_the_record_budget() {
    let path = scratch_path("oversized");
    let database = store::open_or_create(&path).unwrap();
    let accounts = max_length_accounts();
    assert_eq!(accounts.len(), MAX_ACCOUNTS);
    let default_account = accounts[0].id.clone();
    let fallback_pool: Vec<AccountId> =
        accounts.iter().skip(1).take(MAX_FALLBACKS).map(|account| account.id.clone()).collect();
    assert_eq!(fallback_pool.len(), MAX_FALLBACKS);

    let mut overrides: Vec<RepositoryAccountOverride> = Vec::new();
    while overrides.len() < MAX_REPOSITORY_OVERRIDES {
        let mut probe = overrides.clone();
        probe.push(max_fallback_override(probe.len(), &default_account, &fallback_pool));
        match AccountRegistry::new(accounts.clone(), vec![], probe.clone()) {
            Ok(_) => overrides = probe,
            Err(Rejection::EncodedTooLarge { .. }) => break,
            Err(other) => panic!("unexpected refusal while growing overrides: {other}"),
        }
    }
    assert!(!overrides.is_empty(), "at least one override must fit inside the encoded budget");
    assert!(
        overrides.len() < MAX_REPOSITORY_OVERRIDES,
        "the largest valid registry must be bounded by the encoded budget, not the field cap"
    );

    let large = AccountRegistry::new(accounts, vec![], overrides).unwrap();
    store::put_account_registry(&database, &large).unwrap();

    let byte_length = {
        let read = database.begin_read().unwrap();
        let table = read.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
        let stored = table.get(store::ACCOUNT_REGISTRY_CURRENT_KEY).unwrap().unwrap();
        stored.value().len()
    };
    assert!(
        byte_length < store::ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES,
        "the largest valid registry must stay inside the record budget, used {byte_length}"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_documented_maximum_field_counts_exceed_the_encoded_budget() {
    let accounts = max_length_accounts();
    let default_account = accounts[0].id.clone();
    let fallback_pool: Vec<AccountId> =
        accounts.iter().skip(1).take(MAX_FALLBACKS).map(|account| account.id.clone()).collect();
    assert_eq!(fallback_pool.len(), MAX_FALLBACKS);
    let overrides: Vec<RepositoryAccountOverride> = (0..MAX_REPOSITORY_OVERRIDES)
        .map(|index| max_fallback_override(index, &default_account, &fallback_pool))
        .collect();
    assert_eq!(overrides.len(), MAX_REPOSITORY_OVERRIDES);

    let outcome = AccountRegistry::new(accounts, vec![], overrides);
    let description = format!("{outcome:?}");
    assert!(
        matches!(outcome, Err(Rejection::EncodedTooLarge { .. })),
        "documented per-field maximums must now be refused by the encoded budget, got {description}"
    );
}

#[test]
fn migration_from_schema_nine_preserves_rows_and_adds_an_empty_registry_table() {
    let path = scratch_path("migrate-v9");
    let database = store::open_or_create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, SCHEMA_BEFORE_REGISTRY)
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
            .open_table(store::REPOSITORY_CONFIGURATION_TABLE)
            .unwrap()
            .insert("identity\u{1f}repository", b"layer".as_slice())
            .unwrap();
        write.delete_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    let read = database.begin_read().unwrap();
    let sessions = read.open_table(store::WORKSPACE_SESSION_TABLE).unwrap();
    let sessions_population = sessions.len().unwrap();
    assert!(
        sessions_population >= PRESERVED_ROW_FLOOR,
        "schema 9 fixture must retain its workspace session row, held {sessions_population}"
    );
    assert_eq!(sessions.get("preserved").unwrap().unwrap().value(), b"durable");

    let repositories = read.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
    let repositories_population = repositories.len().unwrap();
    assert!(
        repositories_population >= PRESERVED_ROW_FLOOR,
        "schema 9 fixture must retain its repository grant row, held {repositories_population}"
    );

    let configurations = read.open_table(store::REPOSITORY_CONFIGURATION_TABLE).unwrap();
    let configurations_population = configurations.len().unwrap();
    assert!(
        configurations_population >= PRESERVED_ROW_FLOOR,
        "schema 9 fixture must retain its configuration row, held {configurations_population}"
    );

    let accounts = read.open_table(store::ACCOUNT_REGISTRY_TABLE).unwrap();
    assert_eq!(accounts.len().unwrap(), 0);

    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        store::SCHEMA_VERSION
    );
    const { assert!(store::SCHEMA_VERSION >= SCHEMA_WITH_REGISTRY) };
    assert_eq!(store::ACCOUNT_REGISTRY_TABLE.name(), REGISTRY_TABLE_NAME);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_durable_table_registry_names_the_account_registry_table() {
    let tables = store::durable_table_registry();
    assert!(tables.len() >= DURABLE_TABLE_FLOOR, "registry holds {} tables", tables.len());
    assert!(tables.contains(&REGISTRY_TABLE_NAME));

    let path = scratch_path("guard-count");
    let database = store::open_or_create(&path).unwrap();
    let opened = {
        let read = database.begin_read().unwrap();
        read.list_tables().unwrap().count()
    };
    assert_eq!(opened, tables.len(), "opened {opened} tables, registry names {}", tables.len());

    let _ = std::fs::remove_file(&path);
}
