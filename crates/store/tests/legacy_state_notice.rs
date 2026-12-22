use std::path::Path;
use store::{LEGACY_STATE_FILE_NAME, LEGACY_STATE_MARKER_FILE_NAME, take_legacy_state_notice};

const LEGACY_BYTES: &[u8] = b"SQLite format 3\0 pre-engine profile";

fn plant_legacy_state(profile: &Path) {
    std::fs::write(profile.join(LEGACY_STATE_FILE_NAME), LEGACY_BYTES).unwrap();
}

fn marker_exists(profile: &Path) -> bool {
    profile.join(LEGACY_STATE_MARKER_FILE_NAME).exists()
}

#[test]
fn a_present_file_yields_one_notice_then_none() {
    let profile = tempfile::tempdir().unwrap();
    plant_legacy_state(profile.path());

    assert!(take_legacy_state_notice(profile.path()).unwrap().is_some());
    assert!(marker_exists(profile.path()));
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
