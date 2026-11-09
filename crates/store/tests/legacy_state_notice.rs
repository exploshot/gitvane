use std::collections::HashSet;
use std::path::Path;

use store::{
    DISCARDED_RECORD_FAMILIES, LEGACY_STATE_FILE_NAME, SqlStore, legacy_state_present,
    open_peer_sql_store,
};

const LEGACY_BYTES: &[u8] = b"SQLite format 3\0 pre-engine profile";

fn plant_legacy_state(profile: &Path) {
    std::fs::write(profile.join(LEGACY_STATE_FILE_NAME), LEGACY_BYTES).unwrap();
}

fn reopen(profile: &Path, previous: SqlStore) -> SqlStore {
    drop(previous);
    open_peer_sql_store(profile).unwrap()
}

#[test]
fn notice_fires_once_when_the_legacy_file_exists() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    let store = open_peer_sql_store(profile.path()).unwrap();

    let notice = store.take_legacy_state_notice().unwrap().unwrap();

    assert!(!notice.families.is_empty());
    assert_eq!(notice.families, DISCARDED_RECORD_FAMILIES.to_vec());
    assert!(store.take_legacy_state_notice().unwrap().is_none());
}

#[test]
fn notice_never_fires_without_the_legacy_file() {
    let profile = tempfile::tempdir().unwrap();
    let store = open_peer_sql_store(profile.path()).unwrap();

    assert!(!legacy_state_present(profile.path()).unwrap());
    assert!(store.take_legacy_state_notice().unwrap().is_none());
}

#[test]
fn an_absent_file_does_not_acknowledge_a_later_one() {
    let profile = tempfile::tempdir().unwrap();
    let store = open_peer_sql_store(profile.path()).unwrap();
    assert!(store.take_legacy_state_notice().unwrap().is_none());

    plant_legacy_state(profile.path());

    assert!(store.take_legacy_state_notice().unwrap().is_some());
}

#[test]
fn acknowledgement_survives_reopening_the_profile() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    let store = open_peer_sql_store(profile.path()).unwrap();
    assert!(store.take_legacy_state_notice().unwrap().is_some());

    let reopened = reopen(profile.path(), store);

    assert!(reopened.take_legacy_state_notice().unwrap().is_none());
}

#[test]
fn the_legacy_file_is_left_untouched() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    let store = open_peer_sql_store(profile.path()).unwrap();
    assert!(store.take_legacy_state_notice().unwrap().is_some());

    let kept = std::fs::read(profile.path().join(LEGACY_STATE_FILE_NAME)).unwrap();

    assert_eq!(kept, LEGACY_BYTES);
    let siblings = std::fs::read_dir(profile.path())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(LEGACY_STATE_FILE_NAME)
        })
        .count();
    assert_eq!(siblings, 1);
}

#[test]
fn every_discarded_family_has_a_distinct_label() {
    let labels: HashSet<&str> =
        DISCARDED_RECORD_FAMILIES.iter().map(|family| family.label()).collect();
    let families: HashSet<_> = DISCARDED_RECORD_FAMILIES.iter().collect();

    assert!(!families.is_empty());
    assert_eq!(families.len(), DISCARDED_RECORD_FAMILIES.len());
    assert_eq!(labels.len(), families.len());
}
