use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderOAuthGrant,
    ProviderOAuthGrantRecord, ProviderProfile, ProviderTokenKind,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PROVIDER_PROFILES, RecordKey, WriteSet};
use store::{
    PROVIDER_PROFILE_BUDGET_BYTES, PROVIDER_PROFILE_ENCODING_VERSION,
    PROVIDER_PROFILE_LEGACY_ENCODING_VERSION, PROVIDER_PROFILE_LIMIT, StoredProviderProfile,
    durable_engine_path, get_provider_profile, list_provider_profiles, open_app_sql_store,
    open_peer_sql_store, put_provider_profile, remove_provider_profile, sql_database_path,
    validate_provider_profile,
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
fn store(root: &std::path::Path) -> store::SqlStore {
    open_app_sql_store(root).unwrap()
}

fn assert_profile_eq(actual: &ProviderProfile, expected: &ProviderProfile) {
    assert_eq!(actual.account.connection_id, expected.account.connection_id);
    assert_eq!(actual.account.kind, expected.account.kind);
    assert_eq!(actual.account.deployment, expected.account.deployment);
    assert_eq!(actual.account.account_id, expected.account.account_id);
    assert_eq!(actual.account.login, expected.account.login);
    assert_eq!(actual.account.api_origin, expected.account.api_origin);
    assert_eq!(actual.account.web_origin, expected.account.web_origin);
    assert_eq!(actual.account.server_version, expected.account.server_version);
    assert_eq!(actual.token_kind, expected.token_kind);
    assert_eq!(actual.proxy, expected.proxy);
    assert_eq!(actual.trusted_root_pem, expected.trusted_root_pem);
    assert_eq!(actual.oauth, expected.oauth);
}

fn assert_profiles_eq(actual: &[ProviderProfile], expected: &[ProviderProfile]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_profile_eq(actual, expected);
    }
}
fn open_engine(root: &std::path::Path) -> Engine {
    Engine::open(&durable_engine_path(&sql_database_path(root)), DEFAULT_COMMIT_LIMITS).unwrap()
}

fn insert_raw(root: &std::path::Path, key: &str, payload: &[u8]) {
    let engine = open_engine(root);
    let mut writes = WriteSet::new();
    let stored = StoredProviderProfile { connection_id: key.to_owned(), encoded: payload.to_vec() };
    writes.put(&PROVIDER_PROFILES, &RecordKey::new().text(key), &stored).unwrap();
    engine.submit(writes).unwrap().wait().unwrap();
    engine.close().unwrap();
}

fn raw(root: &std::path::Path, key: &str) -> Vec<u8> {
    let engine = open_engine(root);
    let record = engine
        .snapshot()
        .unwrap()
        .get(&PROVIDER_PROFILES, &RecordKey::new().text(key))
        .unwrap()
        .unwrap();
    engine.close().unwrap();
    record.value.encoded
}

#[test]
fn provider_profile_roundtrip_survives_reopen_without_secret_fields() {
    let root = tempfile::tempdir().unwrap();
    let expected = profile(1);
    let sql = store(root.path());
    put_provider_profile(&sql, &expected).unwrap();
    drop(sql);
    let sql = store(root.path());
    let loaded = list_provider_profiles(&sql).unwrap();
    assert_profiles_eq(&loaded.profiles, std::slice::from_ref(&expected));
    assert!(loaded.unavailable.is_empty());
    let fields = serde_json::to_value(&loaded.profiles[0]).unwrap();
    assert!(!fields.as_object().unwrap().contains_key("token"));
    remove_provider_profile(&sql, &expected.account.connection_id).unwrap();
    assert!(get_provider_profile(&sql, &expected.account.connection_id).unwrap().is_none());
}

#[test]
fn corrupt_future_and_secret_profile_rows_do_not_hide_valid_profiles() {
    let root = tempfile::tempdir().unwrap();
    let sql = store(root.path());
    put_provider_profile(&sql, &profile(1)).unwrap();
    drop(sql);
    let mut secret = serde_json::to_value(profile(4)).unwrap();
    secret["token"] = serde_json::json!("secret-must-not-appear");
    let mut secret_bytes = vec![PROVIDER_PROFILE_ENCODING_VERSION];
    secret_bytes.extend(serde_json::to_vec(&secret).unwrap());
    for (id, bytes) in [
        (profile(2).account.connection_id, vec![1, b'{']),
        (profile(3).account.connection_id, vec![99]),
        (profile(4).account.connection_id, secret_bytes),
    ] {
        insert_raw(root.path(), &id, &bytes);
    }
    let loaded = list_provider_profiles(&store(root.path())).unwrap();
    assert_profiles_eq(&loaded.profiles, &[profile(1)]);
    assert_eq!(loaded.unavailable.len(), 3);
    assert!(
        loaded
            .unavailable
            .iter()
            .all(|failure| !failure.error.to_string().contains("secret-must-not-appear"))
    );
}

#[test]
fn profiles_reject_credentials_identity_changes_and_private_keys() {
    let root = tempfile::tempdir().unwrap();
    let sql = store(root.path());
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
    for value in cases {
        assert!(put_provider_profile(&sql, &value).is_err());
    }
    assert!(list_provider_profiles(&sql).unwrap().profiles.is_empty());
}

#[test]
fn provider_profile_count_and_record_bytes_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    let sql = store(root.path());
    for id in 0..PROVIDER_PROFILE_LIMIT {
        put_provider_profile(&sql, &profile(id)).unwrap();
    }
    assert!(put_provider_profile(&sql, &profile(PROVIDER_PROFILE_LIMIT)).is_err());
    let mut updated = profile(0);
    updated.account.login = "renamed".into();
    put_provider_profile(&sql, &updated).unwrap();
    assert_eq!(
        get_provider_profile(&sql, &updated.account.connection_id).unwrap().unwrap().account.login,
        "renamed"
    );
    updated.trusted_root_pem = Some("A".repeat(PROVIDER_PROFILE_BUDGET_BYTES + 1));
    assert!(put_provider_profile(&sql, &updated).is_err());
}

#[test]
fn legacy_profile_reopens_and_upgrades_only_when_saved() {
    let root = tempfile::tempdir().unwrap();
    let expected = profile(91);
    let mut legacy_json = serde_json::to_value(&expected).unwrap();
    legacy_json.as_object_mut().unwrap().remove("oauth");
    let mut legacy = vec![PROVIDER_PROFILE_LEGACY_ENCODING_VERSION];
    legacy.extend(serde_json::to_vec(&legacy_json).unwrap());
    let malformed_id = profile(92).account.connection_id;
    let malformed = vec![99, b'{'];
    insert_raw(root.path(), &expected.account.connection_id, &legacy);
    insert_raw(root.path(), &malformed_id, &malformed);
    let sql = store(root.path());
    let loaded = list_provider_profiles(&sql).unwrap();
    assert_profiles_eq(&loaded.profiles, std::slice::from_ref(&expected));
    assert_eq!(loaded.unavailable.len(), 1);
    drop(sql);
    assert_eq!(raw(root.path(), &expected.account.connection_id), legacy);
    assert_eq!(raw(root.path(), &malformed_id), malformed);
    let sql = store(root.path());
    put_provider_profile(&sql, &expected).unwrap();
    drop(sql);
    let upgraded = raw(root.path(), &expected.account.connection_id);
    assert_eq!(upgraded.first(), Some(&PROVIDER_PROFILE_ENCODING_VERSION));
    assert_ne!(upgraded, legacy);
    assert_eq!(raw(root.path(), &malformed_id), malformed);
    let loaded =
        get_provider_profile(&store(root.path()), &expected.account.connection_id).unwrap();
    let loaded = match loaded {
        Some(profile) => profile,
        None => panic!("saved provider profile was not found after reopening"),
    };
    assert_profile_eq(&loaded, &expected);
}

#[test]
fn oauth_profile_pairing_is_validated_without_breaking_issued_token_profiles() {
    let mut valid = profile(101);
    valid.token_kind = ProviderTokenKind::OAuth;
    valid.oauth = Some(ProviderOAuthGrantRecord {
        grant: ProviderOAuthGrant::DeviceCode,
        client_id: "fixture-client".into(),
        scopes: vec!["repo".into(), "read:user".into()],
        expires_at: Some(1_700_007_200),
        refreshable: true,
    });
    validate_provider_profile(&valid).unwrap();
    let root = tempfile::tempdir().unwrap();
    let sql = store(root.path());
    put_provider_profile(&sql, &valid).unwrap();
    let mut rejected = valid.clone();
    rejected.token_kind = ProviderTokenKind::PersonalAccess;
    assert!(put_provider_profile(&sql, &rejected).is_err());
    let mut rejected = valid.clone();
    rejected.oauth.as_mut().unwrap().grant = ProviderOAuthGrant::AuthorizationCodePkce;
    assert!(put_provider_profile(&sql, &rejected).is_err());
    drop(sql);
    assert_eq!(
        get_provider_profile(&store(root.path()), &valid.account.connection_id)
            .unwrap()
            .unwrap()
            .oauth,
        valid.oauth
    );
}

#[test]
fn concurrent_profile_inserts_from_peer_stores_never_exceed_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let stores = [
        std::sync::Arc::new(store(root.path())),
        std::sync::Arc::new(open_peer_sql_store(root.path()).unwrap()),
    ];
    let contenders = PROVIDER_PROFILE_LIMIT * 2;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(contenders as usize));
    let writers: Vec<_> = (0..contenders)
        .map(|id| {
            let sql = std::sync::Arc::clone(&stores[id as usize % stores.len()]);
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                put_provider_profile(&sql, &profile(id))
            })
        })
        .collect();
    let outcomes: Vec<_> = writers.into_iter().map(|writer| writer.join().unwrap()).collect();
    assert_eq!(outcomes.len() as u64, contenders);
    assert!(contenders > PROVIDER_PROFILE_LIMIT);
    let accepted = outcomes.iter().filter(|outcome| outcome.is_ok()).count() as u64;
    assert_eq!(accepted, PROVIDER_PROFILE_LIMIT);
    assert!(
        outcomes
            .iter()
            .filter_map(|outcome| outcome.as_ref().err())
            .all(|error| { error.to_string().contains("provider profile limit reached") })
    );
    for sql in &stores {
        let loaded = list_provider_profiles(sql).unwrap();
        assert_eq!(loaded.profiles.len() as u64, PROVIDER_PROFILE_LIMIT);
        assert!(loaded.unavailable.is_empty());
    }
}
