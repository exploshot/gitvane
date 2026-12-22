#![cfg(unix)]
#[path = "support/raw_records.rs"]
mod raw_records;
use raw_records::write_blob;

use serde_json::json;
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerSource};
use store::engine::{RecordKey, TRACKER_CONNECTIONS};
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

fn insert_raw_connection(store: &SqlStore, id: &str, payload: &[u8]) {
    write_blob(store, &TRACKER_CONNECTIONS, &RecordKey::new().text(id), id, payload).unwrap();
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
fn corrupt_future_and_secret_tracker_records_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let sql = sql_store(root.path());
    put_tracker_connection(&sql, &connection("work")).unwrap();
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
        insert_raw_connection(&sql, "work", &bytes);
        assert!(get_tracker_connection(&sql, "work").is_err());
        assert!(list_tracker_connections(&sql).is_err());
    }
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
