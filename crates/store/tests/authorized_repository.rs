use redb::{ReadableTableMetadata, TableHandle};
use shared_types::RepositoryIdentity;
use std::path::PathBuf;

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-authorized-repository-{name}-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn migration_from_v6_preserves_existing_rows_and_adds_empty_grant_table() {
    let path = scratch_path("migrate-v6");
    let database = store::open_or_create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 6).unwrap();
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
    }
    write.commit().unwrap();
    drop(database);

    let database = store::open_or_create(&path).unwrap();
    let read = database.begin_read().unwrap();

    let workspace_sessions = read.open_table(store::WORKSPACE_SESSION_TABLE).unwrap();
    let population = workspace_sessions.len().unwrap();
    assert!(population >= 1, "v6 fixture must retain its pre-existing row after migration");
    assert_eq!(workspace_sessions.get("preserved").unwrap().unwrap().value(), b"durable");

    let provider_profiles = read.open_table(store::PROVIDER_PROFILES_TABLE).unwrap();
    assert_eq!(provider_profiles.len().unwrap(), 1);
    assert_eq!(provider_profiles.get("preserved").unwrap().unwrap().value(), b"profile");

    let grants = read.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
    assert_eq!(grants.len().unwrap(), 0);

    let consents = read.open_table(store::REMOTE_DEPLOYMENT_CONSENT_TABLE).unwrap();
    assert_eq!(consents.len().unwrap(), 0);

    assert_eq!(
        read.open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        store::SCHEMA_VERSION
    );
    assert_eq!(store::AUTHORIZED_REPOSITORY_TABLE.name(), "authorized_repositories_v1");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn reopening_a_v7_database_does_not_migrate_again() {
    let path = scratch_path("reopen-v7");
    let database = store::open_or_create(&path).unwrap();
    store::record_authorized_repository(&database, "directory:1:2", "/repo/one").unwrap();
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
    drop(read);

    let load = store::load_authorized_repositories(&database).unwrap();
    assert!(load.recoveries.is_empty());
    assert_eq!(load.grants.len(), 1);
    assert_eq!(load.grants[0].identity, "directory:1:2");
    assert_eq!(load.grants[0].canonical_path, "/repo/one");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn record_list_and_remove_round_trip_without_duplication() {
    let path = scratch_path("round-trip");
    let database = store::open_or_create(&path).unwrap();

    let repo_a = std::env::temp_dir().join(format!("ngg-authz-a-{}", std::process::id()));
    let repo_b = std::env::temp_dir().join(format!("ngg-authz-b-{}", std::process::id()));
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    let identity_a = RepositoryIdentity::from_directory(&repo_a).unwrap();
    let identity_b = RepositoryIdentity::from_directory(&repo_b).unwrap();
    assert_ne!(identity_a.as_str(), identity_b.as_str());

    store::record_authorized_repository(&database, identity_a.as_str(), repo_a.to_str().unwrap())
        .unwrap();
    store::record_authorized_repository(&database, identity_b.as_str(), repo_b.to_str().unwrap())
        .unwrap();

    let grants = store::load_authorized_repositories(&database).unwrap().grants;
    assert_eq!(grants.len(), 2);

    store::record_authorized_repository(&database, identity_a.as_str(), repo_a.to_str().unwrap())
        .unwrap();
    let grants = store::load_authorized_repositories(&database).unwrap().grants;
    assert_eq!(grants.len(), 2, "recording the same identity twice must not duplicate its entry");

    let removed = store::remove_authorized_repository(&database, identity_a.as_str()).unwrap();
    assert!(removed);
    let grants = store::load_authorized_repositories(&database).unwrap().grants;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].identity, identity_b.as_str());

    let _ = std::fs::remove_dir_all(&repo_a);
    let _ = std::fs::remove_dir_all(&repo_b);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn removing_an_identity_that_was_never_recorded_is_not_an_error() {
    let path = scratch_path("remove-missing");
    let database = store::open_or_create(&path).unwrap();

    let removed = store::remove_authorized_repository(&database, "directory:99:99").unwrap();
    assert!(!removed, "removal of an unrecorded identity must report false, not error");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_corrupt_grant_row_is_skipped_and_the_remaining_rows_still_load() {
    let path = scratch_path("corrupt-row");
    let database = store::open_or_create(&path).unwrap();
    store::record_authorized_repository(&database, "directory:1:2", "/repo/good").unwrap();

    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
        table.insert("directory:3:4", b"\x01{ not json".as_slice()).unwrap();
        let mut wrong_version = vec![store::AUTHORIZED_REPOSITORY_ENCODING_VERSION.wrapping_add(1)];
        wrong_version.extend_from_slice(br#"{"identity":"directory:5:6","#);
        wrong_version.extend_from_slice(br#""canonical_path":"/repo/other","#);
        wrong_version.extend_from_slice(br#""granted_at_unix_seconds":0}"#);
        table.insert("directory:5:6", wrong_version.as_slice()).unwrap();
    }
    write.commit().unwrap();

    let stored = database
        .begin_read()
        .unwrap()
        .open_table(store::AUTHORIZED_REPOSITORY_TABLE)
        .unwrap()
        .len()
        .unwrap();
    assert_eq!(stored, 3, "the fixture must hold one good row and two damaged rows");

    let load = store::load_authorized_repositories(&database).unwrap();
    assert_eq!(load.grants.len(), 1);
    assert_eq!(load.grants[0].identity, "directory:1:2");
    assert_eq!(load.recoveries.len(), 2);

    let surviving = database
        .begin_read()
        .unwrap()
        .open_table(store::AUTHORIZED_REPOSITORY_TABLE)
        .unwrap()
        .len()
        .unwrap();
    assert_eq!(surviving, stored, "a failed decode must not delete the durable grant row");

    let _ = std::fs::remove_file(&path);
}
