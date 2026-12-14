use std::collections::HashMap;

use gitvane_gpui::model::{OfflineMark, OfflineMarks, open_offline_synced_at};

const READY_PR: u64 = 1;
const PENDING_PR: u64 = 2;
const CLOSED_PR: u64 = 3;
const OLD_SYNC: i64 = 100;
const NEW_SYNC: i64 = 200;

fn ready(synced_at: i64) -> OfflineMark {
    OfflineMark { ready: true, synced_at: Some(synced_at), ..OfflineMark::default() }
}

#[test]
fn one_pending_open_pull_request_is_not_available_offline() {
    let marks: OfflineMarks = HashMap::from([(READY_PR, ready(OLD_SYNC))]);
    assert_eq!(open_offline_synced_at(&marks, [READY_PR, PENDING_PR]), None);
}

#[test]
fn closed_pull_request_marks_are_ignored_and_oldest_sync_wins() {
    let marks: OfflineMarks = HashMap::from([
        (READY_PR, ready(NEW_SYNC)),
        (PENDING_PR, ready(OLD_SYNC)),
        (CLOSED_PR, OfflineMark::default()),
    ]);
    assert_eq!(open_offline_synced_at(&marks, [READY_PR, PENDING_PR]), Some(Some(OLD_SYNC)));
    assert_eq!(open_offline_synced_at(&marks, []), None);
}
