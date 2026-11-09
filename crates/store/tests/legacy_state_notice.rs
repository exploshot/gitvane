use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Barrier};

use store::{
    DISCARDED_RECORD_FAMILIES, LEGACY_STATE_FILE_NAME, LEGACY_STATE_MARKER_FILE_NAME,
    take_legacy_state_notice,
};

const LEGACY_BYTES: &[u8] = b"SQLite format 3\0 pre-engine profile";
const RACING_TAKERS: usize = 8;

fn plant_legacy_state(profile: &Path) {
    std::fs::write(profile.join(LEGACY_STATE_FILE_NAME), LEGACY_BYTES).unwrap();
}

fn marker_exists(profile: &Path) -> bool {
    profile.join(LEGACY_STATE_MARKER_FILE_NAME).exists()
}

#[test]
fn an_absent_file_yields_no_notice_and_no_marker() {
    let profile = tempfile::tempdir().unwrap();

    assert!(take_legacy_state_notice(profile.path()).unwrap().is_none());
    assert!(!marker_exists(profile.path()));
}

#[test]
fn a_present_file_yields_one_notice_then_none() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());

    let notice = take_legacy_state_notice(profile.path()).unwrap().unwrap();

    assert_eq!(notice.families.len(), DISCARDED_RECORD_FAMILIES.len());
    assert!(!notice.families.is_empty());
    assert!(marker_exists(profile.path()));
    assert!(take_legacy_state_notice(profile.path()).unwrap().is_none());
}

#[test]
fn an_existing_marker_yields_no_notice() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    std::fs::write(profile.path().join(LEGACY_STATE_MARKER_FILE_NAME), b"").unwrap();

    assert!(take_legacy_state_notice(profile.path()).unwrap().is_none());
}

#[test]
fn the_legacy_file_is_left_untouched() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    assert!(take_legacy_state_notice(profile.path()).unwrap().is_some());

    let kept = std::fs::read(profile.path().join(LEGACY_STATE_FILE_NAME)).unwrap();

    assert_eq!(kept, LEGACY_BYTES);
}

#[test]
fn racing_takers_produce_exactly_one_notice() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());
    let barrier = Arc::new(Barrier::new(RACING_TAKERS));
    let takers: Vec<_> = (0..RACING_TAKERS)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let directory = profile.path().to_path_buf();
            std::thread::spawn(move || {
                barrier.wait();
                take_legacy_state_notice(&directory).unwrap()
            })
        })
        .collect();

    let winners = takers.into_iter().filter_map(|taker| taker.join().unwrap()).count();

    assert_eq!(winners, 1);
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
