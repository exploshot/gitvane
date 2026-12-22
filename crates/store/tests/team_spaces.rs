use shared_types::SpaceRole;
use store::{
    SpaceKey, SpaceLogPage, SpaceRejection, SqlStore, StoredSpace, StoredSpaceAdminWork,
    StoredSpaceChange, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
    StoredSpaceLink,
};
use tempfile::TempDir;

const SPACE: SpaceKey = [7; 16];
const OTHER_SPACE: SpaceKey = [8; 16];
const DOCUMENT: &str = "branch-review.one";

fn space() -> StoredSpace {
    StoredSpace { genesis: [1; 32], head: [1; 32], role: SpaceRole::Admin, admin_work: None }
}

fn entry(hash: u8) -> StoredSpaceEntry {
    StoredSpaceEntry {
        hash: [hash; 32],
        size: 10,
        kind: StoredSpaceEntryKind::Difference,
        document: Some(DOCUMENT.to_owned()),
        author: [2; 32],
        state: StoredSpaceEntryState::Merged,
    }
}

fn page(entries: &[(u64, u8)]) -> SpaceLogPage {
    SpaceLogPage {
        after: 0,
        generation: 0,
        entries: entries.iter().map(|&(seq, hash)| (seq, entry(hash))).collect(),
        known_versions: vec![(DOCUMENT.to_owned(), vec![3])],
    }
}

fn opened() -> (TempDir, SqlStore) {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("open");
    store::put_space(&store, &SPACE, &space()).expect("space");
    (directory, store)
}

fn cursor(store: &SqlStore) -> u64 {
    store::get_space(store, &SPACE).expect("get").expect("stored").cursor
}

#[test]
fn a_page_stores_rows_versions_and_cursor_that_never_moves_back() {
    let (_directory, store) = opened();
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1), (9, 2)])).expect("page");
    store::commit_space_page(&store, &SPACE, &page(&[(5, 3)])).expect("retried row");
    assert_eq!(cursor(&store), 9);
    let seqs: Vec<u64> = store::list_space_entries(&store, &SPACE)
        .expect("entries")
        .into_iter()
        .map(|(seq, _)| seq)
        .collect();
    assert_eq!(seqs, vec![4, 5, 9]);
    let version = store::space_document_version(&store, &SPACE, DOCUMENT).expect("version");
    assert_eq!(version, Some(vec![3]));
}

#[test]
fn a_page_that_cannot_be_written_leaves_the_cursor_and_rows() {
    let (_directory, store) = opened();
    let mut broken = page(&[(4, 1)]);
    broken.known_versions = vec![(String::new(), vec![3])];
    assert!(store::commit_space_page(&store, &SPACE, &broken).is_err());
    assert_eq!(cursor(&store), 0);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
    assert!(store::commit_space_page(&store, &OTHER_SPACE, &page(&[(4, 1)])).is_err());
    assert!(store::list_space_entries(&store, &OTHER_SPACE).expect("entries").is_empty());
}

#[test]
fn the_same_seq_with_another_hash_replaces_the_row() {
    let (_directory, store) = opened();
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).expect("first");
    store::commit_space_page(&store, &SPACE, &page(&[(4, 2)])).expect("replacement");
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    assert_eq!(entries, vec![(4, entry(2))]);
    assert!(!store::remove_space_entry(&store, &SPACE, 4, &[1; 32]).expect("stale"));
    assert_eq!(store::list_space_entries(&store, &SPACE).expect("entries").len(), 1);
    assert!(store::remove_space_entry(&store, &SPACE, 4, &[2; 32]).expect("remove"));
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
}

#[test]
fn attempts_count_per_hash_without_moving_the_cursor() {
    let (directory, store) = opened();
    let first = store::begin_space_entry_attempt(&store, &SPACE, 4, &entry(1)).expect("first");
    drop(store);
    let store = store::open_app_sql_store(directory.path()).expect("reopen");
    let second = store::begin_space_entry_attempt(&store, &SPACE, 4, &entry(1)).expect("second");
    let other = store::begin_space_entry_attempt(&store, &SPACE, 4, &entry(2)).expect("other");
    let attempting = StoredSpaceEntryState::Attempting;
    assert_eq!((first, second, other), (attempting(1), attempting(2), attempting(1)));
    assert_eq!(cursor(&store), 0);
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    assert_eq!(entries[0].1.state, StoredSpaceEntryState::Attempting(1));
}

#[test]
fn unfinished_admin_work_survives_reopen_and_keeps_the_cursor() {
    let (directory, store) = opened();
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).expect("page");
    let work = StoredSpaceAdminWork {
        changes: vec![StoredSpaceChange::RemoveDevice([5; 32])],
        record: Some(vec![9; 64]),
    };
    store::update_space(&store, &SPACE, |space| space.admin_work = Some(work.clone()))
        .expect("intent");
    drop(store);
    let store = store::open_app_sql_store(directory.path()).expect("reopen");
    let stored = store::get_space(&store, &SPACE).expect("get").expect("stored");
    assert_eq!((stored.space.admin_work, stored.cursor), (Some(work), 4));
    store::put_space(&store, &SPACE, &space()).expect("replace");
    assert_eq!(cursor(&store), 4);
    assert_eq!(store::list_spaces(&store).expect("spaces")[0].0, SPACE);
}

#[test]
fn a_rewind_restarts_the_log_and_forgets_known_versions() {
    let (_directory, store) = opened();
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).expect("page");
    store::rewind_space_cursor(&store, &SPACE).expect("rewind");
    assert_eq!(cursor(&store), 0);
    let version = store::space_document_version(&store, &SPACE, DOCUMENT).expect("version");
    assert_eq!(version, None);
    assert_eq!(store::list_space_entries(&store, &SPACE).expect("entries").len(), 1);
}

#[test]
fn clones_with_the_same_root_keep_separate_links() {
    let (_directory, store) = opened();
    store::put_space(&store, &OTHER_SPACE, &space()).expect("other space");
    let public = StoredSpaceLink { root: "a".repeat(40), space: SPACE };
    let private = StoredSpaceLink { root: "a".repeat(40), space: OTHER_SPACE };
    store::link_space_repository(&store, "clone-public", &public).expect("public");
    store::link_space_repository(&store, "clone-private", &private).expect("private");
    let links = store::list_space_links(&store).expect("links");
    assert_eq!(
        links,
        vec![("clone-private".to_owned(), private), ("clone-public".to_owned(), public)]
    );
}

#[test]
fn a_page_that_does_not_follow_the_log_is_refused() {
    let (_directory, store) = opened();
    let mut gap = page(&[(9, 1)]);
    gap.after = 4;
    assert!(store::commit_space_page(&store, &SPACE, &gap).is_err());
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(5, 1), (4, 2)])).is_err());
    store::rewind_space_cursor(&store, &SPACE).expect("rewind");
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).is_err());
    assert_eq!(cursor(&store), 0);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
}

#[test]
fn an_epoch_record_row_is_only_replaced_after_its_removal() {
    let (_directory, store) = opened();
    let mut epoch = page(&[(4, 1)]);
    epoch.entries[0].1.kind = StoredSpaceEntryKind::Epoch { record: vec![6; 8] };
    store::commit_space_page(&store, &SPACE, &epoch).expect("epoch");
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(4, 2)])).is_err());
    assert!(store::begin_space_entry_attempt(&store, &SPACE, 4, &entry(2)).is_err());
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    assert_eq!(entries, epoch.entries);
    assert!(store::remove_space_entry(&store, &SPACE, 4, &[1; 32]).expect("remove"));
    store::commit_space_page(&store, &SPACE, &page(&[(4, 2)])).expect("replacement");
}

#[test]
fn a_settled_entry_is_not_run_again_after_a_rewind() {
    let (_directory, store) = opened();
    let crashed = StoredSpaceEntryState::Rejected(SpaceRejection::Crashed);
    let mut rejected = page(&[(4, 1)]);
    rejected.entries[0].1.state = crashed;
    store::commit_space_page(&store, &SPACE, &rejected).expect("rejected");
    store::commit_space_page(&store, &SPACE, &page(&[(5, 2)])).expect("merged");
    store::rewind_space_cursor(&store, &SPACE).expect("rewind");
    for (seq, hash, settled) in [(4, 1, crashed), (8, 1, crashed), (5, 2, entry(2).state)] {
        let state = store::begin_space_entry_attempt(&store, &SPACE, seq, &entry(hash));
        assert_eq!(state.expect("state"), settled);
    }
    let mut again = page(&[(4, 1)]);
    again.generation = 1;
    store::commit_space_page(&store, &SPACE, &again).expect("same hash");
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    assert_eq!(entries[0].1.state, crashed);
}

#[test]
fn a_removed_space_leaves_nothing_and_a_clone_can_be_unlinked() {
    let (_directory, store) = opened();
    store::put_space(&store, &OTHER_SPACE, &space()).expect("other space");
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).expect("page");
    let link = StoredSpaceLink { root: "a".repeat(40), space: SPACE };
    let other = StoredSpaceLink { root: "a".repeat(40), space: OTHER_SPACE };
    store::link_space_repository(&store, "clone-one", &link).expect("one");
    store::link_space_repository(&store, "clone-two", &other).expect("two");
    store::remove_space(&store, &SPACE).expect("remove");
    assert_eq!(store::get_space(&store, &SPACE).expect("get"), None);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
    let version = store::space_document_version(&store, &SPACE, DOCUMENT).expect("version");
    assert_eq!(version, None);
    let links = store::list_space_links(&store).expect("links");
    assert_eq!(links, vec![("clone-two".to_owned(), other)]);
    assert!(store::link_space_repository(&store, "clone-one", &link).is_err());
    assert!(store::unlink_space_repository(&store, "clone-two").expect("unlink"));
    assert!(store::list_space_links(&store).expect("links").is_empty());
}
