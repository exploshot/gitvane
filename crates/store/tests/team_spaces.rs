use shared_errors::{Error, TeamDocumentRejection};
use shared_types::SpaceRole;
use store::{
    SpaceKey, SpaceLogPage, SpaceRejection, SqlStore, StoredSpace, StoredSpaceAdminWork,
    StoredSpaceChange, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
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
fn a_team_change_against_a_moved_log_head_is_refused() {
    let (_directory, store) = opened();
    store::create_team_document(&store, DOCUMENT, "repository", "first", b"1").expect("create");
    let head = store::read_team_log(&store, DOCUMENT).expect("log").head;
    store::append_team_change_after(&store, DOCUMENT, "second", b"2", head).expect("append");
    let raced = store::append_team_change_after(&store, DOCUMENT, "third", b"3", head);
    let reason = TeamDocumentRejection::ChangeLogMoved;
    assert!(matches!(raced, Err(Error::TeamDocument { reason: moved }) if moved == reason));
    assert_eq!(store::read_team_log(&store, DOCUMENT).expect("log").changes.len(), 2);
}
