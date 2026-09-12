#![cfg(unix)]

use redb::{ReadableTableMetadata, TableDefinition};
use serde_json::json;
use shared_types::{RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection};
use store::*;

fn connection(id: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: id.into(),
        base_url: "https://tracker.example/youtrack/".into(),
        label: "Work tracker".into(),
    }
}
fn binding(path: &std::path::Path, id: &str, prefixes: &[&str]) -> RepositoryTrackerBinding {
    RepositoryTrackerBinding {
        repository_path: path.to_str().unwrap().into(),
        connection_id: id.into(),
        prefixes: prefixes.iter().map(|value| (*value).into()).collect(),
    }
}

#[test]
fn schema_ten_migration_preserves_every_preexisting_table_and_seeded_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.redb");
    let db = open_or_create(&path).unwrap();
    let text_tables = [
        WORKTREE_VIEW_STATE_TABLE,
        APP_SETTINGS_TABLE,
        WORKSPACE_SESSION_TABLE,
        PROVIDER_PROFILES_TABLE,
        AUTHORIZED_REPOSITORY_TABLE,
        REMOTE_DEPLOYMENT_CONSENT_TABLE,
        REPOSITORY_CONFIGURATION_TABLE,
        ACCOUNT_REGISTRY_TABLE,
    ];
    let byte_tables = [COMMIT_GRAPH_CACHE_TABLE, COMMIT_NODE_CACHE_TABLE];
    let count_tables = [CACHE_ENTRY_BYTES_TABLE, CACHE_TOTAL_BYTES_TABLE];
    let custom: TableDefinition<&str, &[u8]> = TableDefinition::new("fixture_existing_extension");
    let write = db.begin_write().unwrap();
    for definition in text_tables {
        write
            .open_table(definition)
            .unwrap()
            .insert("preserved", b"opaque-prior-record".as_slice())
            .unwrap();
    }
    for definition in byte_tables {
        write
            .open_table(definition)
            .unwrap()
            .insert(b"key".as_slice(), b"old-cache".as_slice())
            .unwrap();
    }
    for definition in count_tables {
        write.open_table(definition).unwrap().insert(b"count".as_slice(), 71_u64).unwrap();
    }
    write.open_table(custom).unwrap().insert("extension", b"custom-record".as_slice()).unwrap();
    write.open_table(META_TABLE).unwrap().insert(SCHEMA_VERSION_KEY, 10).unwrap();
    write.open_table(META_TABLE).unwrap().insert("fixture_metadata", 77).unwrap();
    assert!(write.delete_table(TRACKER_CONNECTIONS_TABLE).unwrap());
    assert!(write.delete_table(TRACKER_BINDINGS_TABLE).unwrap());
    write.commit().unwrap();
    let prior_tables = db.begin_read().unwrap().list_tables().unwrap().count();
    assert_eq!(prior_tables, 14);
    drop(db);
    let db = open_or_create(&path).unwrap();
    let read = db.begin_read().unwrap();
    assert_eq!(read.list_tables().unwrap().count(), prior_tables + 2);
    for definition in text_tables {
        let table = read.open_table(definition).unwrap();
        assert!(table.len().unwrap() >= 1);
        assert_eq!(table.get("preserved").unwrap().unwrap().value(), b"opaque-prior-record");
    }
    for definition in byte_tables {
        let table = read.open_table(definition).unwrap();
        assert!(table.len().unwrap() >= 1);
        assert_eq!(table.get(b"key".as_slice()).unwrap().unwrap().value(), b"old-cache");
    }
    for definition in count_tables {
        let table = read.open_table(definition).unwrap();
        assert!(table.len().unwrap() >= 1);
        assert_eq!(table.get(b"count".as_slice()).unwrap().unwrap().value(), 71);
    }
    assert_eq!(
        read.open_table(custom).unwrap().get("extension").unwrap().unwrap().value(),
        b"custom-record"
    );
    assert_eq!(
        read.open_table(META_TABLE).unwrap().get(SCHEMA_VERSION_KEY).unwrap().unwrap().value(),
        11
    );
    assert_eq!(
        read.open_table(META_TABLE).unwrap().get("fixture_metadata").unwrap().unwrap().value(),
        77
    );
    assert_eq!(read.open_table(TRACKER_CONNECTIONS_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(read.open_table(TRACKER_BINDINGS_TABLE).unwrap().len().unwrap(), 0);
}

#[test]
fn connections_enforce_canonical_origins_and_do_not_allow_retargeting_identity() {
    let db = open_in_memory().unwrap();
    let original = connection("work");
    put_tracker_connection(&db, &original).unwrap();
    let mut renamed = original.clone();
    renamed.label = "New label".into();
    put_tracker_connection(&db, &renamed).unwrap();
    assert_eq!(get_tracker_connection(&db, "work").unwrap(), Some(renamed));
    let mut changed = original.clone();
    changed.base_url = "https://other.example/".into();
    assert!(put_tracker_connection(&db, &changed).is_err());
    assert_eq!(list_tracker_connections(&db).unwrap().len(), 1);
    let rejected = [
        "http://tracker.example/",
        "https://user:secret@tracker.example/",
        "https://tracker.example/?token=x",
        "https://tracker.example/#x",
        "https://tracker.example/no-slash",
        "https://tracker.example/a/../b/",
        "https://tracker.example/%2e/",
        "https://tracker.example/a//b/",
        "https://TRACKER.example/",
        "https://tracker.example:443/",
        "https://tracker.example/space here/",
    ];
    for base in rejected {
        let mut value = connection("invalid");
        value.base_url = base.into();
        assert!(put_tracker_connection(&db, &value).is_err(), "accepted {base}");
    }
    for id in ["", "../secret", "_leading", "embedded|separator"] {
        assert!(put_tracker_connection(&db, &connection(id)).is_err());
    }
    remove_tracker_connection(&db, "work").unwrap();
    assert!(get_tracker_connection(&db, "work").unwrap().is_none());
    assert!(remove_tracker_connection(&db, "work").is_err());
}

#[test]
fn bindings_require_connections_reject_ambiguity_and_remove_independently() {
    let root = tempfile::tempdir().unwrap();
    let db = open_in_memory().unwrap();
    let first = binding(root.path(), "first", &["NGG_CORE", "NGG"]);
    assert!(put_repository_tracker_binding(&db, &first).is_err());
    put_tracker_connection(&db, &connection("first")).unwrap();
    put_tracker_connection(&db, &connection("second")).unwrap();
    put_repository_tracker_binding(&db, &first).unwrap();
    assert!(put_repository_tracker_binding(&db, &binding(root.path(), "second", &["NGG"])).is_err());
    put_repository_tracker_binding(&db, &binding(root.path(), "second", &["OTHER"])).unwrap();
    assert_eq!(get_repository_tracker_bindings(&db, root.path()).unwrap().len(), 2);
    assert!(get_tracker_connection(&db, "first").unwrap().is_some());
    for prefixes in
        [vec!["NGG", "NGG"], vec!["_NGG"], vec!["2NGG"], vec!["ngg"], vec!["NGG?"], vec![]]
    {
        assert!(
            put_repository_tracker_binding(&db, &binding(root.path(), "first", &prefixes)).is_err()
        );
    }
    remove_repository_tracker_binding(&db, root.path(), "first").unwrap();
    remove_tracker_connection(&db, "first").unwrap();
    assert_eq!(get_repository_tracker_bindings(&db, root.path()).unwrap().len(), 1);
}

#[test]
fn aliases_share_a_binding_and_replaced_directory_does_not_inherit_it() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    let alias = root.path().join("alias");
    std::fs::create_dir(&repository).unwrap();
    std::os::unix::fs::symlink(&repository, &alias).unwrap();
    let db = open_in_memory().unwrap();
    put_tracker_connection(&db, &connection("work")).unwrap();
    put_repository_tracker_binding(&db, &binding(&alias, "work", &["NGG"])).unwrap();
    let via_alias = get_repository_tracker_bindings(&db, &alias).unwrap();
    assert_eq!(via_alias.len(), 1);
    assert_eq!(get_repository_tracker_bindings(&db, &repository).unwrap(), via_alias);
    std::fs::rename(&repository, root.path().join("old-repository")).unwrap();
    std::fs::create_dir(&repository).unwrap();
    assert!(get_repository_tracker_bindings(&db, &repository).unwrap().is_empty());
    assert_eq!(
        get_repository_tracker_bindings(&db, &root.path().join("old-repository")).unwrap().len(),
        1
    );
}

#[test]
fn corrupt_secret_bearing_and_future_records_fail_closed() {
    let db = open_in_memory().unwrap();
    let mut secret = serde_json::to_value(connection("work")).unwrap();
    secret["token"] = json!("do-not-persist");
    let mut oversized = vec![TRACKER_ENCODING_VERSION];
    oversized.resize(TRACKER_RECORD_BUDGET_BYTES + 1, b' ');
    let mut secret_bytes = vec![TRACKER_ENCODING_VERSION];
    secret_bytes.extend(serde_json::to_vec(&secret).unwrap());
    let mut mismatched = vec![TRACKER_ENCODING_VERSION];
    mismatched.extend(serde_json::to_vec(&connection("other")).unwrap());
    for bytes in [vec![], vec![TRACKER_ENCODING_VERSION + 1], secret_bytes, oversized, mismatched] {
        let write = db.begin_write().unwrap();
        write
            .open_table(TRACKER_CONNECTIONS_TABLE)
            .unwrap()
            .insert("work", bytes.as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(get_tracker_connection(&db, "work").is_err());
        assert!(list_tracker_connections(&db).is_err());
    }
}

#[test]
fn decoded_bindings_check_references_and_duplicate_prefixes() {
    let root = tempfile::tempdir().unwrap();
    let db = open_in_memory().unwrap();
    let identity = RepositoryIdentity::from_directory(root.path()).unwrap();
    put_tracker_connection(&db, &connection("first")).unwrap();
    put_tracker_connection(&db, &connection("second")).unwrap();
    put_repository_tracker_binding(&db, &binding(root.path(), "first", &["NGG"])).unwrap();
    let key = format!("{}|second", identity.as_str());
    let record = json!({"repositoryIdentity": identity.as_str(), "binding": binding(root.path(), "second", &["NGG"])});
    let mut bytes = vec![TRACKER_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(&record).unwrap());
    let write = db.begin_write().unwrap();
    write
        .open_table(TRACKER_BINDINGS_TABLE)
        .unwrap()
        .insert(key.as_str(), bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(get_repository_tracker_bindings(&db, root.path()).is_err());
    let write = db.begin_write().unwrap();
    write.open_table(TRACKER_CONNECTIONS_TABLE).unwrap().remove("first").unwrap();
    write.commit().unwrap();
    assert!(get_repository_tracker_bindings(&db, root.path()).is_err());
}

#[test]
fn connection_capacity_allows_existing_label_update_but_refuses_new_ids() {
    let db = open_in_memory().unwrap();
    for index in 0..TRACKER_CONNECTION_LIMIT {
        put_tracker_connection(&db, &connection(&format!("connection-{index}"))).unwrap();
    }
    assert_eq!(list_tracker_connections(&db).unwrap().len() as u64, TRACKER_CONNECTION_LIMIT);
    assert!(put_tracker_connection(&db, &connection("overflow")).is_err());
    let mut updated = connection("connection-0");
    updated.label = "Renamed at capacity".into();
    put_tracker_connection(&db, &updated).unwrap();
    assert_eq!(get_tracker_connection(&db, "connection-0").unwrap(), Some(updated));
    let mut overlong = connection("x");
    overlong.label = "x".repeat(129);
    assert!(validate_tracker_connection(&overlong).is_err());
    let mut invalid = connection("x");
    invalid.label = " leading whitespace".into();
    assert!(validate_tracker_connection(&invalid).is_err());
}

#[test]
fn connection_removal_cascades_orphaned_bindings_but_preserves_other_connections() {
    let root = tempfile::tempdir().unwrap();
    let removed_path = root.path().join("removed");
    let retained_path = root.path().join("retained");
    std::fs::create_dir(&removed_path).unwrap();
    std::fs::create_dir(&retained_path).unwrap();
    let db = open_in_memory().unwrap();
    put_tracker_connection(&db, &connection("removed")).unwrap();
    put_tracker_connection(&db, &connection("retained")).unwrap();
    put_repository_tracker_binding(&db, &binding(&removed_path, "removed", &["NGG"])).unwrap();
    put_repository_tracker_binding(&db, &binding(&retained_path, "retained", &["OTHER"])).unwrap();
    assert_eq!(
        db.begin_read().unwrap().open_table(TRACKER_BINDINGS_TABLE).unwrap().len().unwrap(),
        2
    );
    std::fs::remove_dir(&removed_path).unwrap();
    remove_tracker_connection(&db, "removed").unwrap();
    assert!(get_tracker_connection(&db, "removed").unwrap().is_none());
    assert_eq!(list_tracker_connections(&db).unwrap(), vec![connection("retained")]);
    assert_eq!(get_repository_tracker_bindings(&db, &retained_path).unwrap().len(), 1);
    assert_eq!(
        db.begin_read().unwrap().open_table(TRACKER_BINDINGS_TABLE).unwrap().len().unwrap(),
        1
    );
}

#[test]
fn corrupt_binding_aborts_cascade_without_partial_connection_or_binding_deletion() {
    let root = tempfile::tempdir().unwrap();
    let db = open_in_memory().unwrap();
    put_tracker_connection(&db, &connection("work")).unwrap();
    put_repository_tracker_binding(&db, &binding(root.path(), "work", &["NGG"])).unwrap();
    let write = db.begin_write().unwrap();
    write
        .open_table(TRACKER_BINDINGS_TABLE)
        .unwrap()
        .insert("malformed", b"bad".as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(remove_tracker_connection(&db, "work").is_err());
    assert_eq!(get_tracker_connection(&db, "work").unwrap(), Some(connection("work")));
    assert_eq!(
        db.begin_read().unwrap().open_table(TRACKER_BINDINGS_TABLE).unwrap().len().unwrap(),
        2
    );
}

#[test]
fn repository_prefix_limit_applies_across_connections_and_to_stored_rows() {
    let root = tempfile::tempdir().unwrap();
    let db = open_in_memory().unwrap();
    put_tracker_connection(&db, &connection("first")).unwrap();
    put_tracker_connection(&db, &connection("second")).unwrap();
    let first: Vec<_> = (0..9).map(|index| format!("FIRST{index}")).collect();
    let second: Vec<_> = (0..9).map(|index| format!("SECOND{index}")).collect();
    let mut one = binding(root.path(), "first", &[]);
    one.prefixes = first;
    let mut two = binding(root.path(), "second", &[]);
    two.prefixes = second;
    put_repository_tracker_binding(&db, &one).unwrap();
    assert!(put_repository_tracker_binding(&db, &two).is_err());
    assert_eq!(get_repository_tracker_bindings(&db, root.path()).unwrap().len(), 1);
    two.prefixes.truncate(TRACKER_PREFIX_LIMIT - one.prefixes.len());
    put_repository_tracker_binding(&db, &two).unwrap();
    let found = get_repository_tracker_bindings(&db, root.path()).unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(
        found.iter().map(|binding| binding.prefixes.len()).sum::<usize>(),
        TRACKER_PREFIX_LIMIT
    );
    two.prefixes.push("EXTRA".into());
    let identity = RepositoryIdentity::from_directory(root.path()).unwrap();
    let key = format!("{}|second", identity.as_str());
    let record = json!({"repositoryIdentity": identity.as_str(), "binding": two});
    let mut bytes = vec![TRACKER_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(&record).unwrap());
    let write = db.begin_write().unwrap();
    write
        .open_table(TRACKER_BINDINGS_TABLE)
        .unwrap()
        .insert(key.as_str(), bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(get_repository_tracker_bindings(&db, root.path()).is_err());
}
