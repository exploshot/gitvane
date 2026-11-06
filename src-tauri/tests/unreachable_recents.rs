use std::collections::HashSet;
use std::sync::Arc;

use ngg::unreachable_recents::UnreachableRecents;
use workspace_runtime::recent_repositories::RemoteRecentLocation;

const HOST: &str = "build-host";
const USER: &str = "exploshot";
const PORT: u16 = 2222;
const PATH: &str = "/home/dev/projects/sample-workspace";
const OTHER_PATH: &str = "/srv/git/other";

fn location(path: &str) -> RemoteRecentLocation {
    RemoteRecentLocation::new(HOST, Some(USER), PORT, path)
}

fn no_live_sessions() -> HashSet<RemoteRecentLocation> {
    HashSet::new()
}

#[test]
fn lost_session_is_remembered_for_its_owner_only() {
    let owner = Arc::new(());
    let other_owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.remember(&owner, location(PATH), &no_live_sessions());
    let expected_population = 1;
    assert_eq!(recents.locations(&owner).len(), expected_population);
    assert!(recents.locations(&owner).contains(&location(PATH)));
    assert!(recents.locations(&other_owner).is_empty());
}

#[test]
fn remembering_the_same_location_twice_keeps_one_entry() {
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.remember(&owner, location(PATH), &no_live_sessions());
    recents.remember(&owner, location(PATH), &no_live_sessions());
    let expected_population = 1;
    assert_eq!(recents.locations(&owner).len(), expected_population);
}

#[test]
fn reconnect_commit_forgets_only_the_reconnected_location() {
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.remember(&owner, location(PATH), &no_live_sessions());
    recents.remember(&owner, location(OTHER_PATH), &no_live_sessions());
    let remembered_population = 2;
    assert_eq!(recents.locations(&owner).len(), remembered_population);
    recents.forget(&owner, &location(PATH));
    assert_eq!(recents.locations(&owner), HashSet::from([location(OTHER_PATH)]));
}

#[test]
fn reconnect_committing_during_the_loss_record_leaves_no_stale_entry() {
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.forget(&owner, &location(PATH));
    let live = HashSet::from([location(PATH)]);
    recents.remember(&owner, location(PATH), &live);
    assert!(recents.locations(&owner).is_empty());
}

#[test]
fn loss_remembered_before_the_reconnect_commit_is_forgotten_by_it() {
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.remember(&owner, location(PATH), &no_live_sessions());
    assert!(recents.locations(&owner).contains(&location(PATH)));
    recents.forget(&owner, &location(PATH));
    assert!(recents.locations(&owner).is_empty());
}

#[test]
fn live_session_for_another_location_does_not_suppress_the_loss() {
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    let live = HashSet::from([location(OTHER_PATH)]);
    recents.remember(&owner, location(PATH), &live);
    assert_eq!(recents.locations(&owner), HashSet::from([location(PATH)]));
}

#[test]
fn closed_owner_entries_are_pruned_on_the_next_change() {
    let closed_owner = Arc::new(());
    let owner = Arc::new(());
    let mut recents = UnreachableRecents::default();
    recents.remember(&closed_owner, location(PATH), &no_live_sessions());
    drop(closed_owner);
    recents.remember(&owner, location(OTHER_PATH), &no_live_sessions());
    assert_eq!(recents.locations(&owner), HashSet::from([location(OTHER_PATH)]));
}
