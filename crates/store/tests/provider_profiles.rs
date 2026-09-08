use redb::{ReadableTableMetadata, TableHandle};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

fn profile(id: u64) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{id}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: id.to_string(),
            login: format!("account-{id}"),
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

#[test]
fn provider_profile_roundtrip_survives_reopen_without_secret_fields() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("store.redb");
    let database = store::open_or_create(&path).unwrap();
    let expected = profile(1);
    store::put_provider_profile(&database, &expected).unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let loaded = store::list_provider_profiles(&database).unwrap();
    assert_eq!(loaded.profiles.len(), 1);
    assert!(loaded.unavailable.is_empty());
    assert_eq!(loaded.profiles[0].account.connection_id, expected.account.connection_id);
    let json = serde_json::to_value(&loaded.profiles[0]).unwrap();
    let fields = json.as_object().unwrap();
    assert_eq!(fields.len(), 5);
    assert!(!fields.contains_key("token"));
    assert!(!fields.contains_key("clientSecret"));
    store::remove_provider_profile(&database, &expected.account.connection_id).unwrap();
    assert!(store::get_provider_profile(&database, &expected.account.connection_id)
        .unwrap()
        .is_none());
}

#[test]
fn corrupt_unknown_version_and_secret_injected_records_do_not_hide_valid_profiles() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("store.redb")).unwrap();
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let mut injected = serde_json::to_value(profile(4)).unwrap();
    injected["token"] = serde_json::json!("must-not-enter-diagnostics");
    let mut injected_bytes = vec![store::PROVIDER_PROFILE_ENCODING_VERSION];
    injected_bytes.extend(serde_json::to_vec(&injected).unwrap());
    let bad = [
        (profile(2).account.connection_id, vec![1, b'{']),
        (profile(3).account.connection_id, vec![99]),
        (profile(4).account.connection_id, injected_bytes),
    ];
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
        for (key, value) in &bad {
            table.insert(key.as_str(), value.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    let loaded = store::list_provider_profiles(&database).unwrap();
    assert_eq!(loaded.profiles.len(), 1);
    assert_eq!(loaded.unavailable.len(), 3);
    for error in &loaded.unavailable {
        assert!(!error.error.to_string().contains("must-not-enter-diagnostics"));
    }
    let read = database.begin_read().unwrap();
    let table = read.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
    assert_eq!(table.len().unwrap(), 4);
    for (key, value) in bad {
        assert_eq!(table.get(key.as_str()).unwrap().unwrap().value(), value);
    }
}

#[test]
fn profiles_reject_embedded_credentials_identity_changes_and_private_keys() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("store.redb")).unwrap();
    let mut cases = Vec::new();
    let mut value = profile(1);
    value.proxy = Some("http://user:secret@proxy.test:8080".into());
    cases.push(value);
    let mut value = profile(1);
    value.account.api_origin = "https://user:secret@api.github.com:443".into();
    cases.push(value);
    let mut value = profile(1);
    value.account.web_origin = "https://github.com:443?client_secret=secret".into();
    cases.push(value);
    let mut value = profile(1);
    value.account.account_id = "2".into();
    cases.push(value);
    let mut value = profile(1);
    value.trusted_root_pem =
        Some("-----BEGIN PRIVATE KEY-----\nsecret\n-----END PRIVATE KEY-----".into());
    cases.push(value);
    assert_eq!(cases.len(), 5);
    for value in cases {
        assert!(store::put_provider_profile(&database, &value).is_err());
    }
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 0);
}

#[test]
fn provider_profile_count_and_record_bytes_are_bounded() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("store.redb")).unwrap();
    for id in 0..store::PROVIDER_PROFILE_LIMIT {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    assert_eq!(
        store::list_provider_profiles(&database).unwrap().profiles.len() as u64,
        store::PROVIDER_PROFILE_LIMIT
    );
    assert!(
        store::put_provider_profile(&database, &profile(store::PROVIDER_PROFILE_LIMIT)).is_err()
    );
    let mut updated = profile(0);
    updated.account.login = "renamed".into();
    store::put_provider_profile(&database, &updated).unwrap();
    assert_eq!(
        store::get_provider_profile(&database, &updated.account.connection_id)
            .unwrap()
            .unwrap()
            .account
            .login,
        "renamed"
    );
    updated.trusted_root_pem = Some("A".repeat(store::PROVIDER_PROFILE_BUDGET_BYTES + 1));
    assert!(store::put_provider_profile(&database, &updated).is_err());
}

#[test]
fn migration_from_v5_preserves_all_durable_and_cache_tables() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("store.redb");
    let database = store::open_or_create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 5).unwrap();
        for table in [
            store::WORKTREE_VIEW_STATE_TABLE,
            store::APP_SETTINGS_TABLE,
            store::WORKSPACE_SESSION_TABLE,
        ] {
            write.open_table(table).unwrap().insert("preserved", b"durable".as_slice()).unwrap();
        }
        for table in [store::COMMIT_GRAPH_CACHE_TABLE, store::COMMIT_NODE_CACHE_TABLE] {
            write
                .open_table(table)
                .unwrap()
                .insert(b"preserved".as_slice(), b"cache".as_slice())
                .unwrap();
        }
        for table in [store::CACHE_ENTRY_BYTES_TABLE, store::CACHE_TOTAL_BYTES_TABLE] {
            write.open_table(table).unwrap().insert(b"preserved".as_slice(), 17).unwrap();
        }
    }
    assert!(write.delete_table(store::PROVIDER_PROFILES_TABLE).unwrap());
    write.commit().unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        store::SCHEMA_VERSION
    );
    let mut preserved = 0;
    for table in [
        store::WORKTREE_VIEW_STATE_TABLE,
        store::APP_SETTINGS_TABLE,
        store::WORKSPACE_SESSION_TABLE,
    ] {
        let table = read.open_table(table).unwrap();
        assert_eq!(table.len().unwrap(), 1);
        assert_eq!(table.get("preserved").unwrap().unwrap().value(), b"durable");
        preserved += 1;
    }
    for table in [store::COMMIT_GRAPH_CACHE_TABLE, store::COMMIT_NODE_CACHE_TABLE] {
        let table = read.open_table(table).unwrap();
        assert_eq!(table.len().unwrap(), 1);
        assert_eq!(table.get(b"preserved".as_slice()).unwrap().unwrap().value(), b"cache");
        preserved += 1;
    }
    for table in [store::CACHE_ENTRY_BYTES_TABLE, store::CACHE_TOTAL_BYTES_TABLE] {
        assert_eq!(
            read.open_table(table).unwrap().get(b"preserved".as_slice()).unwrap().unwrap().value(),
            17
        );
        preserved += 1;
    }
    assert_eq!(preserved, 7);
    assert_eq!(read.open_table(store::PROVIDER_PROFILES_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(store::PROVIDER_PROFILES_TABLE.name(), "provider_profiles_v1");
    assert_eq!(read.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(store::AUTHORIZED_REPOSITORY_TABLE.name(), "authorized_repositories_v1");
}

#[test]
fn legacy_profile_reopens_and_upgrades_only_when_saved_while_bad_rows_are_preserved() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy.redb");
    let database = store::open_or_create(&path).unwrap();
    let expected = profile(91);
    let mut json = serde_json::to_value(&expected).unwrap();
    json.as_object_mut().unwrap().remove("oauth");
    let mut legacy = vec![1];
    legacy.extend(serde_json::to_vec(&json).unwrap());
    let rows = [
        (expected.account.connection_id.clone(), legacy),
        (profile(92).account.connection_id, vec![2, b'{']),
        (profile(93).account.connection_id, vec![99, b'{']),
    ];
    assert_eq!(rows.len(), 3);
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
        for (id, bytes) in &rows {
            table.insert(id.as_str(), bytes.as_slice()).unwrap();
        }
    }
    transaction.commit().unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let loaded = store::list_provider_profiles(&database).unwrap();
    assert_eq!(loaded.profiles.len(), 1);
    assert_eq!(loaded.unavailable.len(), 2);
    assert!(loaded.profiles[0].oauth.is_none());
    store::put_provider_profile(&database, &loaded.profiles[0]).unwrap();
    let read = database.begin_read().unwrap();
    let table = read.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
    assert_eq!(table.len().unwrap(), 3);
    assert_eq!(
        table.get(expected.account.connection_id.as_str()).unwrap().unwrap().value()[0],
        store::PROVIDER_PROFILE_ENCODING_VERSION
    );
    for (id, bytes) in &rows[1..] {
        assert_eq!(table.get(id.as_str()).unwrap().unwrap().value(), bytes);
    }
}

#[test]
fn oauth_profile_pairing_is_validated_without_breaking_existing_issued_token_profiles() {
    use shared_types::provider::{ProviderOAuthGrant, ProviderOAuthGrantRecord};
    let mut valid = profile(101);
    valid.token_kind = ProviderTokenKind::OAuth;
    store::validate_provider_profile(&valid).unwrap();
    valid.oauth = Some(ProviderOAuthGrantRecord {
        grant: ProviderOAuthGrant::DeviceCode,
        client_id: "fixture-client".into(),
        scopes: vec!["repo".into(), "read:user".into()],
        expires_at: Some(1_700_007_200),
        refreshable: true,
    });
    store::validate_provider_profile(&valid).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oauth.redb");
    let database = store::open_or_create(&path).unwrap();
    store::put_provider_profile(&database, &valid).unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let restored =
        store::get_provider_profile(&database, &valid.account.connection_id).unwrap().unwrap();
    assert_eq!(restored.oauth, valid.oauth);
    let mut rejected = Vec::new();
    let mut value = valid.clone();
    value.token_kind = ProviderTokenKind::PersonalAccess;
    rejected.push(value);
    let mut value = valid.clone();
    value.oauth.as_mut().unwrap().grant = ProviderOAuthGrant::AuthorizationCodePkce;
    rejected.push(value);
    let mut value = valid.clone();
    value.account.web_origin = "https://foreign.example:443".into();
    rejected.push(value);
    let mut value = valid.clone();
    value.account.deployment = ProviderDeployment::SelfHosted;
    rejected.push(value);
    assert_eq!(rejected.len(), 4);
    for value in rejected {
        assert!(store::put_provider_profile(&database, &value).is_err());
    }
    let loaded = store::list_provider_profiles(&database).unwrap();
    assert_eq!(loaded.profiles.len(), 1);
    assert!(loaded.unavailable.is_empty());
    assert_eq!(loaded.profiles[0].oauth, valid.oauth);
    let mut json = serde_json::to_value(&valid).unwrap();
    json["oauth"]["codeVerifier"] = serde_json::json!("fixture-secret-must-not-persist");
    let mut bytes = vec![store::PROVIDER_PROFILE_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(&json).unwrap());
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
        table.insert(valid.account.connection_id.as_str(), bytes.as_slice()).unwrap();
    }
    transaction.commit().unwrap();
    let loaded = store::list_provider_profiles(&database).unwrap();
    assert!(loaded.profiles.is_empty());
    assert_eq!(loaded.unavailable.len(), 1);
    assert!(!loaded.unavailable[0].error.to_string().contains("fixture-secret"));
}
