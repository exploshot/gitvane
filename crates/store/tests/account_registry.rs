use rusqlite::params;
use shared_errors::AccountRegistryRejection;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountSelection,
    AccountToolKind, RemoteRepositoryKey, RepositoryAccountOverride, ToolAccountSelection,
    MAX_ACCOUNTS, MAX_FALLBACKS, MAX_KEYCHAIN_HANDLE_BYTES, MAX_LABEL_BYTES,
    MAX_REPOSITORY_OVERRIDES,
};
use store::{
    clear_account_registry, get_account_registry, open_app_sql_store, put_account_registry,
    sql_database_path, ACCOUNT_REGISTRY_CURRENT_KEY, ACCOUNT_REGISTRY_ENCODING_VERSION,
    ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES, ACCOUNT_REGISTRY_TABLE_LIMIT,
};

const A: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const B: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const PREFIX: &str = "keychain:";
const REMOTE_SSH: &str = "git@github.com:org/project.git";
const REMOTE_HTTPS: &str = "https://github.com/org/project.git";

fn id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).unwrap()
}
fn profile(value: &str, tool: AccountToolKind) -> AccountProfile {
    AccountProfile {
        id: id(value),
        tool,
        label: format!("account {value}"),
        credential: AccountCredentialReference::ApiKey { handle: "keychain:fixture".into() },
        enabled: true,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 2,
    }
}
fn registry() -> AccountRegistry {
    AccountRegistry::new(
        vec![profile(A, AccountToolKind::Codex), profile(B, AccountToolKind::Codex)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: AccountSelection { default_account: id(A), fallbacks: vec![id(B)] },
        }],
        vec![RepositoryAccountOverride {
            repository: RemoteRepositoryKey::parse("git@github.com:org/project.git").unwrap(),
            tool: AccountToolKind::Codex,
            selection: AccountSelection { default_account: id(B), fallbacks: vec![] },
        }],
    )
    .unwrap()
}
fn insert(root: &std::path::Path, key: &str, payload: &[u8]) {
    let connection = rusqlite::Connection::open(sql_database_path(root)).unwrap();
    connection.execute("INSERT INTO durable_account_registry (record_key, payload) VALUES (?1, ?2) ON CONFLICT(record_key) DO UPDATE SET payload = excluded.payload", params![key, payload]).unwrap();
}

#[test]
fn registry_round_trips_replaces_clears_and_uses_one_sql_slot() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let expected = registry();
    put_account_registry(&store, &expected).unwrap();
    let replacement =
        AccountRegistry::new(vec![profile(A, AccountToolKind::ClaudeCode)], vec![], vec![])
            .unwrap();
    put_account_registry(&store, &replacement).unwrap();
    assert_eq!(get_account_registry(&store).unwrap(), Some(replacement));
    clear_account_registry(&store).unwrap();
    assert!(get_account_registry(&store).unwrap().is_none());
    put_account_registry(&store, &expected).unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let population: u64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    let payload: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_account_registry WHERE record_key = ?1",
            [ACCOUNT_REGISTRY_CURRENT_KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(population, ACCOUNT_REGISTRY_TABLE_LIMIT);
    assert_eq!(payload.first(), Some(&ACCOUNT_REGISTRY_ENCODING_VERSION));
    let restored =
        get_account_registry(&open_app_sql_store(root.path()).unwrap()).unwrap().unwrap();
    assert_eq!(restored, expected);
    let https = RemoteRepositoryKey::parse(REMOTE_HTTPS).unwrap();
    assert_eq!(restored.resolve(AccountToolKind::Codex, Some(&https)).unwrap()[0].id, id(B));
    assert_eq!(RemoteRepositoryKey::parse(REMOTE_SSH).unwrap(), https);
}

#[test]
fn corrupt_or_foreign_sql_payloads_are_refused() {
    let cases: [&[u8]; 4] = [
        b"",
        b"\x01not json",
        b"\x02{}",
        br#"{"schemaVersion":1,"accounts":[],"globalSelections":[],"repositoryOverrides":[]}"#,
    ];
    assert_eq!(cases.len(), 4);
    for payload in cases {
        let root = tempfile::tempdir().unwrap();
        drop(open_app_sql_store(root.path()).unwrap());
        insert(root.path(), ACCOUNT_REGISTRY_CURRENT_KEY, payload);
        assert!(get_account_registry(&open_app_sql_store(root.path()).unwrap()).is_err());
    }
}

#[test]
fn field_maximums_exceed_the_encoded_budget_while_a_fitting_registry_stays_bounded() {
    let accounts: Vec<_> = (1..=MAX_ACCOUNTS)
        .map(|index| {
            let mut account = profile(
                &format!("{index:08x}-3b4e-4f5a-8b9c-0d1e2f3a4b5c"),
                AccountToolKind::Codex,
            );
            account.label = "l".repeat(MAX_LABEL_BYTES);
            account.credential = AccountCredentialReference::ApiKey {
                handle: format!("{PREFIX}{}", "h".repeat(MAX_KEYCHAIN_HANDLE_BYTES - PREFIX.len())),
            };
            account
        })
        .collect();
    assert_eq!(accounts.len(), MAX_ACCOUNTS);
    let fallback: Vec<_> =
        accounts.iter().skip(1).take(MAX_FALLBACKS).map(|account| account.id.clone()).collect();
    assert_eq!(fallback.len(), MAX_FALLBACKS);
    let default = accounts[0].id.clone();
    let values: Vec<_> = (0..MAX_REPOSITORY_OVERRIDES)
        .map(|index| RepositoryAccountOverride {
            repository: RemoteRepositoryKey::parse(&format!("https://github.com/org/p-{index:04}"))
                .unwrap(),
            tool: AccountToolKind::Codex,
            selection: AccountSelection {
                default_account: default.clone(),
                fallbacks: fallback.clone(),
            },
        })
        .collect();
    assert_eq!(values.len(), MAX_REPOSITORY_OVERRIDES);
    assert!(matches!(
        AccountRegistry::new(accounts.clone(), vec![], values.clone()),
        Err(AccountRegistryRejection::EncodedTooLarge { .. })
    ));
    let mut fitting = Vec::new();
    for value in values {
        let mut candidate = fitting.clone();
        candidate.push(value);
        match AccountRegistry::new(accounts.clone(), vec![], candidate.clone()) {
            Ok(_) => fitting = candidate,
            Err(AccountRegistryRejection::EncodedTooLarge { .. }) => break,
            Err(other) => panic!("unexpected refusal while growing overrides: {other}"),
        }
    }
    assert!(!fitting.is_empty());
    assert!(fitting.len() < MAX_REPOSITORY_OVERRIDES);
    let value = AccountRegistry::new(accounts, vec![], fitting).unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    put_account_registry(&store, &value).unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let bytes: usize = connection
        .query_row("SELECT length(payload) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert!(bytes < ACCOUNT_REGISTRY_RECORD_BUDGET_BYTES);
}

#[test]
fn externally_inserted_over_cap_account_rows_are_refused() {
    let root = tempfile::tempdir().unwrap();
    drop(open_app_sql_store(root.path()).unwrap());
    insert(root.path(), ACCOUNT_REGISTRY_CURRENT_KEY, b"\x01{}");
    insert(root.path(), "foreign", b"\x01{}");
    assert!(get_account_registry(&open_app_sql_store(root.path()).unwrap()).is_err());
}
