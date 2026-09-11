use redb::{ReadableTableMetadata, TableHandle};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use std::path::PathBuf;

const SCHEMA_BEFORE_CONSENT: u32 = 7;
const SCHEMA_WITH_CONSENT: u32 = 8;
const GRANTED_AT: i64 = 1_757_000_000;
const DIGEST_A: &str = "aa11bb22cc33dd44ee55ff6600778899aabbccddeeff00112233445566778899";
const DIGEST_B: &str = "bb22cc33dd44ee55ff6600778899aabbccddeeff001122334455667788990011";

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-remote-consent-{name}-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn target(host: &str) -> RemoteDeploymentTarget {
    RemoteDeploymentTarget::new(host.to_owned(), Some("operator".to_owned()), 2222)
        .unwrap_or_else(|error| panic!("consent target rejected: {error}"))
}

fn artifact(digest: &str) -> RemoteConsentArtifact {
    RemoteConsentArtifact {
        target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        binary_version: "0.1.0".to_owned(),
        protocol_version: shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,
        sha256: digest.to_owned(),
        byte_length: 14_088_336,
    }
}

fn request(host: &str, digest: &str) -> RemoteDeploymentConsentRequest {
    RemoteDeploymentConsentRequest::new(target(host), vec![artifact(digest)])
        .unwrap_or_else(|error| panic!("consent request rejected: {error}"))
}

#[test]
fn a_recorded_consent_grant_survives_a_store_reopen() {
    let path = scratch_path("reopen");
    let database = store::open_or_create(&path).unwrap();
    let recorded = store::record_remote_deployment_consent(
        &database,
        &request("reopen.example.test", DIGEST_A),
    )
    .unwrap_or_else(|error| panic!("recording consent failed: {error}"));
    assert!(
        recorded.granted_at_unix_seconds > 0,
        "recorded consent must carry a backend timestamp, got {}",
        recorded.granted_at_unix_seconds
    );
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    {
        let read = database.begin_read().unwrap();
        let table = read.open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE).unwrap();
        let population = table.len().unwrap();
        assert!(population >= 1, "reopened store must retain the consent row, held {population}");
    }

    let key = target("reopen.example.test").consent_key();
    let loaded = store::get_remote_deployment_consent(&database, &key)
        .unwrap_or_else(|error| panic!("reading consent failed: {error}"))
        .unwrap_or_else(|| panic!("consent for key {key} was absent after reopen"));
    assert_eq!(loaded, recorded);
    assert_eq!(loaded.artifacts.len(), 1);
    assert_eq!(loaded.artifacts[0].sha256, DIGEST_A);
    assert_eq!(loaded.host, "reopen.example.test");
    assert_eq!(loaded.user.as_deref(), Some("operator"));
    assert_eq!(loaded.port, 2222);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn migration_from_schema_seven_preserves_rows_and_adds_an_empty_consent_table() {
    let path = scratch_path("migrate-v7");
    let database = store::open_or_create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, SCHEMA_BEFORE_CONSENT)
            .unwrap();
        write
            .open_table(store::WORKSPACE_SESSION_TABLE)
            .unwrap()
            .insert("preserved", b"durable".as_slice())
            .unwrap();
        write
            .open_table(store::PROVIDER_PROFILES_TABLE)
            .unwrap()
            .insert("preserved", b"profile".as_slice())
            .unwrap();
        write
            .open_table(store::AUTHORIZED_REPOSITORY_TABLE)
            .unwrap()
            .insert("directory:1:2", b"grant".as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    let read = database.begin_read().unwrap();
    let sessions = read.open_table(store::WORKSPACE_SESSION_TABLE).unwrap();
    let sessions_population = sessions.len().unwrap();
    assert!(
        sessions_population >= 1,
        "schema 7 fixture must retain its workspace session row, held {sessions_population}"
    );
    assert_eq!(sessions.get("preserved").unwrap().unwrap().value(), b"durable");

    let profiles = read.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
    let profiles_population = profiles.len().unwrap();
    assert!(
        profiles_population >= 1,
        "schema 7 fixture must retain its provider profile row, held {profiles_population}"
    );
    assert_eq!(profiles.get("preserved").unwrap().unwrap().value(), b"profile");

    let repositories = read.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
    let repositories_population = repositories.len().unwrap();
    assert!(
        repositories_population >= 1,
        "schema 7 fixture must retain its repository grant row, held {repositories_population}"
    );
    assert_eq!(repositories.get("directory:1:2").unwrap().unwrap().value(), b"grant");

    let consent = read.open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE).unwrap();
    assert_eq!(consent.len().unwrap(), 0);

    let migrated_schema_version = read
        .open_table(store::META_TABLE)
        .unwrap()
        .get(store::SCHEMA_VERSION_KEY)
        .unwrap()
        .unwrap()
        .value();
    assert_eq!(migrated_schema_version, store::SCHEMA_VERSION);
    assert!(
        migrated_schema_version >= SCHEMA_WITH_CONSENT,
        "migrated store must reach at least schema {SCHEMA_WITH_CONSENT}, reached {migrated_schema_version}"
    );
    assert_eq!(store::REMOTE_DEPLOYMENT_CONSENT_TABLE.name(), "remote_deployment_consent_v1");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn consent_recorded_for_one_host_is_never_returned_for_another() {
    let path = scratch_path("per-host");
    let database = store::open_or_create(&path).unwrap();
    store::record_remote_deployment_consent(&database, &request("approved.example.test", DIGEST_A))
        .unwrap_or_else(|error| panic!("recording consent failed: {error}"));

    let load = store::list_remote_deployment_consent(&database)
        .unwrap_or_else(|error| panic!("listing consent failed: {error}"));
    assert_eq!(load.grants.len(), 1);
    assert_eq!(load.recoveries.len(), 0);

    let other = target("never-approved.example.test").consent_key();
    let found = store::get_remote_deployment_consent(&database, &other)
        .unwrap_or_else(|error| panic!("reading consent failed: {error}"));
    let found_host = found.as_ref().map(|grant| grant.host.clone());
    assert!(found.is_none(), "an unapproved host must have no grant, found {found_host:?}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn revocation_removes_the_grant_and_reports_whether_a_row_existed() {
    let path = scratch_path("revoke");
    let database = store::open_or_create(&path).unwrap();
    let key = target("revoke.example.test").consent_key();
    store::record_remote_deployment_consent(&database, &request("revoke.example.test", DIGEST_B))
        .unwrap_or_else(|error| panic!("recording consent failed: {error}"));
    assert!(store::get_remote_deployment_consent(&database, &key).unwrap().is_some());

    let removed = store::remove_remote_deployment_consent(&database, &key)
        .unwrap_or_else(|error| panic!("revoking consent failed: {error}"));
    assert!(removed, "revoking a recorded grant must report the removal");

    let after = store::get_remote_deployment_consent(&database, &key)
        .unwrap_or_else(|error| panic!("reading consent failed: {error}"));
    assert!(after.is_none(), "revoked consent must be gone, found {after:?}");

    let repeated = store::remove_remote_deployment_consent(&database, &key)
        .unwrap_or_else(|error| panic!("repeated revoke failed: {error}"));
    assert!(!repeated, "revoking an absent grant must report that nothing was removed");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_corrupt_consent_row_is_refused_rather_than_treated_as_approval() {
    let path = scratch_path("corrupt");
    let database = store::open_or_create(&path).unwrap();
    let key = target("corrupt.example.test").consent_key();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE)
            .unwrap()
            .insert(key.as_str(), b"not a consent record".as_slice())
            .unwrap();
    }
    write.commit().unwrap();

    match store::get_remote_deployment_consent(&database, &key) {
        Err(shared_errors::Error::Store { operation, table, detail }) => {
            assert_eq!(table, "remote_deployment_consent_v1");
            assert_eq!(operation, "remote_deployment_consent_validation");
            assert!(detail.contains("unsupported encoding"), "unexpected refusal detail: {detail}");
        }
        other => panic!("a corrupt consent row must be refused, got {other:?}"),
    }

    let load = store::list_remote_deployment_consent(&database)
        .unwrap_or_else(|error| panic!("listing consent failed: {error}"));
    assert_eq!(load.grants.len(), 0);
    let recoveries = load.recoveries.len();
    assert!(recoveries >= 1, "the corrupt row must surface as a recovery, saw {recoveries}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_grant_only_authorizes_the_destination_and_digest_it_records() {
    let approved = RemoteDeploymentConsentGrant::approve(
        &request("scoped.example.test", DIGEST_A),
        GRANTED_AT,
    )
    .unwrap_or_else(|error| panic!("approving consent failed: {error}"));

    assert!(approved.authorizes(&request("scoped.example.test", DIGEST_A)));
    assert!(
        !approved.authorizes(&request("scoped.example.test", DIGEST_B)),
        "digest {DIGEST_A} must not authorize digest {DIGEST_B}"
    );
    assert!(
        !approved.authorizes(&request("other.example.test", DIGEST_A)),
        "a grant for scoped.example.test must not authorize other.example.test"
    );
}
