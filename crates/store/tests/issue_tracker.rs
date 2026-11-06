#![cfg(unix)]

use diesel::prelude::*;
use diesel::sql_types::{Binary, Text};
use serde_json::json;
use shared_types::{
    MAX_REPOSITORY_ISSUE_PREFIXES, RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection,
    TrackerSource,
};
use store::*;

fn connection(id: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: id.into(),
        base_url: "https://tracker.example/youtrack/".into(),
        label: "Work tracker".into(),
        source: Default::default(),
    }
}
fn binding(path: &std::path::Path, id: &str, prefixes: &[&str]) -> RepositoryTrackerBinding {
    RepositoryTrackerBinding {
        repository_path: path.to_string_lossy().into_owned(),
        connection_id: id.into(),
        prefixes: prefixes.iter().map(|p| (*p).into()).collect(),
    }
}
fn sql_store(root: &std::path::Path) -> SqlStore {
    open_app_sql_store(root).unwrap()
}

#[test]
fn tracker_preview_versions_follow_direct_peer_connection_and_binding_mutations() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let primary = sql_store(root.path());
    let peer = open_peer_sql_store(root.path()).unwrap();
    let original = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_eq!(tracker_preview_version(&peer, "work").unwrap(), Some(original));
    put_tracker_connection(&peer, &connection("work")).unwrap();
    assert_eq!(list_tracker_connections(&primary).unwrap().len(), 1);
    let connected = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_ne!(connected, original);
    put_repository_tracker_binding(&peer, &binding(&repository, "work", &["NGG"])).unwrap();
    let configured = get_repository_tracker_bindings(&primary, &repository).unwrap();
    assert_eq!(configured.len(), 1);
    let bound = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_ne!(bound, connected);
    remove_repository_tracker_binding(&peer, &repository, "work").unwrap();
    let remaining = get_repository_tracker_bindings(&primary, &repository).unwrap();
    assert_eq!(remaining.len() + 1, configured.len());
    let unbound = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_ne!(unbound, bound);
    remove_tracker_connection(&peer, "work").unwrap();
    assert!(get_tracker_connection(&primary, "work").unwrap().is_none());
    let removed = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_ne!(removed, unbound);
    assert_eq!(tracker_preview_version(&peer, "work").unwrap(), Some(removed));
    put_tracker_connection(&peer, &connection("other")).unwrap();
    assert_ne!(tracker_preview_version(&primary, "work").unwrap(), Some(removed));
}

#[test]
fn tracker_binding_ownership_changes_revoke_other_connection_versions() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let primary = sql_store(root.path());
    let peer = open_peer_sql_store(root.path()).unwrap();
    put_tracker_connection(&primary, &connection("automatic")).unwrap();
    put_tracker_connection(&peer, &connection("configured")).unwrap();
    let connections = list_tracker_connections(&primary).unwrap();
    assert_eq!(connections.len(), 2);
    let before = tracker_preview_version(&primary, "automatic").unwrap().unwrap();
    put_repository_tracker_binding(&peer, &binding(&repository, "configured", &["NGG"])).unwrap();
    let configured = get_repository_tracker_bindings(&primary, &repository).unwrap();
    assert_eq!(configured.len(), 1);
    assert_eq!(configured[0].connection_id, "configured");
    assert_ne!(tracker_preview_version(&primary, "automatic").unwrap(), Some(before));
}

#[test]
fn tracker_credential_update_fences_peers_without_nesting_data_locks() {
    let root = tempfile::tempdir().unwrap();
    let primary = sql_store(root.path());
    let peer = open_peer_sql_store(root.path()).unwrap();
    let initial = tracker_preview_version(&primary, "work").unwrap().unwrap();
    let update = begin_tracker_credential_update(&primary, "work").unwrap();
    assert!(tracker_preview_version(&primary, "work").unwrap().is_none());
    assert!(tracker_preview_version(&peer, "work").unwrap().is_none());
    put_tracker_connection(&peer, &connection("work")).unwrap();
    assert_eq!(list_tracker_connections(&primary).unwrap().len(), 1);
    assert!(tracker_preview_version(&peer, "work").unwrap().is_none());
    drop(update);
    let finished = tracker_preview_version(&peer, "work").unwrap().unwrap();
    assert_ne!(finished, initial);
    assert_eq!(tracker_preview_version(&primary, "work").unwrap(), Some(finished));
    let failed = || -> shared_errors::Result<()> {
        let _update = begin_tracker_credential_update(&peer, "work")?;
        assert!(tracker_preview_version(&primary, "work")?.is_none());
        Err(shared_errors::Error::Validation { reason: "fixture mutation failure".to_owned() })
    };
    assert!(failed().is_err());
    let after_failure = tracker_preview_version(&primary, "work").unwrap().unwrap();
    assert_ne!(after_failure, finished);
}

fn tracker_version_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let files: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().contains("-tracker-preview-"))
        .collect();
    assert_eq!(files.len(), 2);
    files
}

#[test]
fn tracker_preview_versions_reject_corrupt_overflow_and_linked_records() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    tracker_preview_version(&sql, "work").unwrap().unwrap();
    let files = tracker_version_files(root.path());
    assert!(
        files.iter().all(|path| path.metadata().unwrap().permissions().mode() & 0o777 == 0o600)
    );
    let credential_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_str().unwrap().contains("-credentials-v1-"))
        .unwrap();
    let mut nonzero = vec![1];
    nonzero.extend_from_slice(&1_u64.to_le_bytes());
    let mut future = nonzero.clone();
    future[0] = 2;
    let mut zero = vec![1];
    zero.extend_from_slice(&0_u64.to_le_bytes());
    let mut trailing = nonzero;
    trailing.push(0);
    let invalid = [vec![1], future, zero, trailing];
    let mut rejected = 0;
    for bytes in invalid {
        std::fs::write(credential_file, bytes).unwrap();
        assert!(tracker_preview_version(&sql, "work").is_err());
        assert!(begin_tracker_credential_update(&sql, "work").is_err());
        rejected += 1;
    }
    assert_eq!(rejected, 4);
    let mut overflow = vec![1];
    overflow.extend_from_slice(&u64::MAX.to_le_bytes());
    std::fs::write(credential_file, overflow).unwrap();
    assert!(tracker_preview_version(&sql, "work").unwrap().is_some());
    assert!(begin_tracker_credential_update(&sql, "work").is_err());
    std::fs::remove_file(credential_file).unwrap();
    let target = root.path().join("target");
    std::fs::write(&target, b"preserve").unwrap();
    std::os::unix::fs::symlink(&target, credential_file).unwrap();
    assert!(tracker_preview_version(&sql, "work").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"preserve");
    std::fs::remove_file(credential_file).unwrap();
    std::fs::hard_link(&target, credential_file).unwrap();
    assert!(tracker_preview_version(&sql, "work").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"preserve");
}

#[test]
fn jira_cloud_source_round_trips_without_credentials() {
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    let mut jira = connection("jira-cloud");
    jira.base_url = "https://fixture.atlassian.net/".to_owned();
    jira.source = TrackerSource::Jira;
    put_tracker_connection(&sql, &jira).unwrap();
    assert_eq!(get_tracker_connection(&sql, "jira-cloud").unwrap(), Some(jira.clone()));
    let encoded = serde_json::to_string(&jira).unwrap();
    assert!(!encoded.contains("token"));
    let mut invalid = jira;
    invalid.base_url = "https://tracker.example/".to_owned();
    assert!(put_tracker_connection(&sql, &invalid).is_err());
}

#[test]
fn tracker_bindings_isolate_repository_account_and_host() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let sql = sql_store(root.path());
    let first_connection = connection("first-account");
    let mut second_connection = connection("second-account");
    second_connection.base_url = "https://other.example/youtrack/".into();
    put_tracker_connection(&sql, &first_connection).unwrap();
    put_tracker_connection(&sql, &second_connection).unwrap();
    put_repository_tracker_binding(&sql, &binding(&first, "first-account", &["NGG"])).unwrap();
    put_repository_tracker_binding(&sql, &binding(&second, "second-account", &["NGG"])).unwrap();
    let first_bindings = get_repository_tracker_bindings(&sql, &first).unwrap();
    let second_bindings = get_repository_tracker_bindings(&sql, &second).unwrap();
    assert_eq!(first_bindings.len(), 1);
    assert_eq!(second_bindings.len(), 1);
    assert_eq!(first_bindings[0].connection_id, first_connection.connection_id);
    assert_eq!(second_bindings[0].connection_id, second_connection.connection_id);
    assert_ne!(
        get_tracker_connection(&sql, &first_bindings[0].connection_id).unwrap(),
        get_tracker_connection(&sql, &second_bindings[0].connection_id).unwrap()
    );
}
fn insert_raw(root: &std::path::Path, table: &str, key: &str, payload: &[u8]) {
    let mut sql = open_migrated(&sql_database_path(root)).unwrap();
    diesel::sql_query(format!("INSERT INTO {table} (record_key, payload) VALUES (?1, ?2) ON CONFLICT(record_key) DO UPDATE SET payload = excluded.payload")).bind::<Text, _>(key).bind::<Binary, _>(payload).execute(&mut sql).unwrap();
}

#[test]
fn sqlite_connections_enforce_canonical_origins_and_retargeting_identity() {
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    let mut original = connection("work");
    original.base_url = "https://tracker.example/no-slash".into();
    put_tracker_connection(&sql, &original).unwrap();
    original.base_url.push('/');
    assert_eq!(get_tracker_connection(&sql, "work").unwrap(), Some(original.clone()));
    let mut renamed = original.clone();
    renamed.label = "Renamed tracker".into();
    put_tracker_connection(&sql, &renamed).unwrap();
    let mut retargeted = original;
    retargeted.base_url = "https://other.example/".into();
    assert!(put_tracker_connection(&sql, &retargeted).is_err());
    assert_eq!(get_tracker_connection(&sql, "work").unwrap(), Some(renamed));
    let invalid_bases = [
        "http://tracker.example/",
        "https://user:secret@tracker.example/",
        "https://tracker.example/?token=x",
        "https://tracker.example/a/../b/",
    ];
    let mut exercised = 0;
    for base in invalid_bases {
        let mut invalid = connection("invalid");
        invalid.base_url = base.into();
        assert!(put_tracker_connection(&sql, &invalid).is_err());
        exercised += 1;
    }
    assert_eq!(exercised, invalid_bases.len());
}

#[test]
fn maximum_length_url_without_slash_is_consistent_on_write_and_read() {
    const URL_LIMIT: usize = 2048;
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    let prefix = "https://tracker.example/";
    let path = "x".repeat(URL_LIMIT - prefix.len());
    let mut value = connection("maximum-url");
    value.base_url = format!("{prefix}{path}");
    assert_eq!(value.base_url.len(), URL_LIMIT);
    let write_result = put_tracker_connection(&sql, &value);
    if write_result.is_err() {
        assert!(get_tracker_connection(&sql, "maximum-url").unwrap().is_none());
    } else {
        value.base_url.push('/');
        assert_eq!(get_tracker_connection(&sql, "maximum-url").unwrap(), Some(value));
    }
}

#[test]
fn bindings_require_connections_keep_repository_identity_and_prefix_rules() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&repository, &alias).unwrap();
    let sql = sql_store(root.path());
    assert!(
        put_repository_tracker_binding(&sql, &binding(&repository, "first", &["NGG"])).is_err()
    );
    put_tracker_connection(&sql, &connection("first")).unwrap();
    put_tracker_connection(&sql, &connection("second")).unwrap();
    put_repository_tracker_binding(&sql, &binding(&alias, "first", &["NGG"])).unwrap();
    assert!(
        put_repository_tracker_binding(&sql, &binding(&repository, "second", &["NGG"])).is_err()
    );
    put_repository_tracker_binding(&sql, &binding(&repository, "second", &["OTHER"])).unwrap();
    let found = get_repository_tracker_bindings(&sql, &repository).unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|value| value.repository_path == repository.to_string_lossy()));
    for prefixes in [vec!["NGG", "NGG"], vec!["_NGG"], vec!["ngg"], vec![]] {
        assert!(
            put_repository_tracker_binding(&sql, &binding(&repository, "first", &prefixes))
                .is_err()
        );
    }
    std::fs::rename(&repository, root.path().join("old")).unwrap();
    std::fs::create_dir(&repository).unwrap();
    assert!(get_repository_tracker_bindings(&sql, &repository).unwrap().is_empty());
}

#[test]
fn corrupt_future_and_secret_tracker_records_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("work")).unwrap();
    drop(sql);
    let mut secret = serde_json::to_value(connection("work")).unwrap();
    secret["token"] = json!("do-not-persist");
    let mut secret_bytes = vec![TRACKER_ENCODING_VERSION];
    secret_bytes.extend(serde_json::to_vec(&secret).unwrap());
    for bytes in [
        vec![],
        vec![TRACKER_ENCODING_VERSION + 1],
        secret_bytes,
        vec![TRACKER_ENCODING_VERSION; TRACKER_RECORD_BUDGET_BYTES + 1],
    ] {
        insert_raw(root.path(), "durable_tracker_connections", "work", &bytes);
        let sql = sql_store(root.path());
        assert!(get_tracker_connection(&sql, "work").is_err());
        assert!(list_tracker_connections(&sql).is_err());
        drop(sql);
    }
}

#[test]
fn decoded_bindings_reject_missing_references_and_duplicate_prefixes() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("first")).unwrap();
    put_tracker_connection(&sql, &connection("second")).unwrap();
    put_repository_tracker_binding(&sql, &binding(&repository, "first", &["NGG"])).unwrap();
    drop(sql);
    let identity = RepositoryIdentity::from_directory(&repository).unwrap();
    let key = format!("{}|second", identity.as_str());
    let record = json!({"repositoryIdentity": identity.as_str(), "binding": binding(&repository, "second", &["NGG"])});
    let mut payload = vec![TRACKER_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&record).unwrap());
    insert_raw(root.path(), "durable_tracker_bindings", &key, &payload);
    let sql = sql_store(root.path());
    assert!(get_repository_tracker_bindings(&sql, &repository).is_err());
    drop(sql);
    insert_raw(root.path(), "durable_tracker_connections", "first", &[99]);
    assert!(get_repository_tracker_bindings(&sql_store(root.path()), &repository).is_err());
}

#[test]
fn connection_capacity_updates_existing_but_refuses_new_and_cascade_is_atomic() {
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    for index in 0..TRACKER_CONNECTION_LIMIT {
        put_tracker_connection(&sql, &connection(&format!("connection-{index}"))).unwrap();
    }
    assert!(put_tracker_connection(&sql, &connection("overflow")).is_err());
    let mut updated = connection("connection-0");
    updated.label = "Renamed".into();
    put_tracker_connection(&sql, &updated).unwrap();
    assert_eq!(get_tracker_connection(&sql, "connection-0").unwrap(), Some(updated));
    drop(sql);
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("removed")).unwrap();
    put_tracker_connection(&sql, &connection("retained")).unwrap();
    put_repository_tracker_binding(&sql, &binding(&first, "removed", &["NGG"])).unwrap();
    put_repository_tracker_binding(&sql, &binding(&second, "retained", &["OTHER"])).unwrap();
    remove_tracker_connection(&sql, "removed").unwrap();
    assert!(get_tracker_connection(&sql, "removed").unwrap().is_none());
    assert!(get_repository_tracker_bindings(&sql, &first).unwrap().is_empty());
    assert_eq!(get_repository_tracker_bindings(&sql, &second).unwrap().len(), 1);
}

#[test]
fn removing_one_binding_preserves_another_connection_binding() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("first")).unwrap();
    put_tracker_connection(&sql, &connection("second")).unwrap();
    put_repository_tracker_binding(&sql, &binding(&repository, "first", &["FIRST"])).unwrap();
    put_repository_tracker_binding(&sql, &binding(&repository, "second", &["SECOND"])).unwrap();
    remove_repository_tracker_binding(&sql, &repository, "first").unwrap();
    let remaining = get_repository_tracker_bindings(&sql, &repository).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].connection_id, "second");
}

#[test]
fn corrupt_binding_aborts_cascade_and_prefix_limit_applies_to_stored_rows() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("work")).unwrap();
    put_repository_tracker_binding(&sql, &binding(&repository, "work", &["NGG"])).unwrap();
    drop(sql);
    insert_raw(root.path(), "durable_tracker_bindings", "malformed", b"bad");
    let sql = sql_store(root.path());
    assert!(remove_tracker_connection(&sql, "work").is_err());
    assert!(get_tracker_connection(&sql, "work").unwrap().is_some());
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("first")).unwrap();
    put_tracker_connection(&sql, &connection("second")).unwrap();
    let mut one = binding(&repository, "first", &[]);
    one.prefixes = (0..9).map(|i| format!("FIRST{i}")).collect();
    let mut two = binding(&repository, "second", &[]);
    two.prefixes = (0..9).map(|i| format!("SECOND{i}")).collect();
    put_repository_tracker_binding(&sql, &one).unwrap();
    assert!(put_repository_tracker_binding(&sql, &two).is_err());
    two.prefixes.truncate(MAX_REPOSITORY_ISSUE_PREFIXES - one.prefixes.len());
    put_repository_tracker_binding(&sql, &two).unwrap();
    assert_eq!(
        get_repository_tracker_bindings(&sql, &repository)
            .unwrap()
            .iter()
            .map(|b| b.prefixes.len())
            .sum::<usize>(),
        MAX_REPOSITORY_ISSUE_PREFIXES
    );
}
