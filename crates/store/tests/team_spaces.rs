use shared_errors::{Error, TeamDocumentRejection};
use shared_types::SpaceRole;
use store::{
    SpaceKey, SpaceLogPage, SpaceRejection, SqlStore, StoredSpace, StoredSpaceAdminWork,
    StoredSpaceChange, StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind,
    StoredSpaceEntryState, StoredSpaceLink,
};
use tempfile::TempDir;

const SPACE: SpaceKey = [7; 16];
const OTHER_SPACE: SpaceKey = [8; 16];
const DOCUMENT: &str = "branch-review.one";

fn space() -> StoredSpace {
    StoredSpace {
        genesis: [1; 32],
        head: [1; 32],
        seen: [1; 32],
        role: SpaceRole::Admin,
        admin_work: None,
        unanswered_cuts: Vec::new(),
    }
}

fn entry(hash: u8) -> StoredSpaceEntry {
    StoredSpaceEntry {
        hash: [hash; 32],
        size: 10,
        kind: StoredSpaceEntryKind::Difference,
        document: Some(DOCUMENT.to_owned()),
        author: [2; 32],
        spans: vec![],
        seen_at: 1,
        state: StoredSpaceEntryState::Merged,
    }
}

fn document(name: &str) -> StoredSpaceDocument {
    StoredSpaceDocument { name: name.to_owned(), root: "a".repeat(40), scope: "main".to_owned() }
}

fn page(entries: &[(u64, u8)]) -> SpaceLogPage {
    SpaceLogPage {
        after: 0,
        generation: 0,
        entries: entries.iter().map(|&(seq, hash)| (seq, entry(hash))).collect(),
        documents: vec![document(DOCUMENT)],
        head: Some(([5; 32], SpaceRole::Writer)),
    }
}

fn opened() -> (TempDir, SqlStore) {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("open");
    store::adopt_space(&store, &SPACE, &space(), &[]).expect("space");
    (directory, store)
}

fn cursor(store: &SqlStore) -> u64 {
    store::get_space(store, &SPACE).expect("get").expect("stored").cursor
}

#[test]
fn a_page_stores_rows_documents_head_and_cursor_that_never_moves_back() {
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
    let documents = store::list_space_documents(&store, &SPACE).expect("documents");
    assert_eq!(documents, vec![document(DOCUMENT)]);
    let stored = store::get_space(&store, &SPACE).expect("get").expect("stored").space;
    assert_eq!((stored.head, stored.role), ([5; 32], SpaceRole::Writer));
}

#[test]
fn a_page_that_cannot_be_written_leaves_the_cursor_and_rows() {
    let (_directory, store) = opened();
    let mut broken = page(&[(4, 1)]);
    broken.documents = vec![document("")];
    assert!(store::commit_space_page(&store, &SPACE, &broken).is_err());
    assert_eq!(cursor(&store), 0);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
    assert!(store::commit_space_page(&store, &OTHER_SPACE, &page(&[(4, 1)])).is_err());
    assert!(store::list_space_entries(&store, &OTHER_SPACE).expect("entries").is_empty());
}

#[test]
fn unfinished_admin_work_survives_reopen_and_adoption_starts_the_log_again() {
    let (directory, store) = opened();
    store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).expect("page");
    let work = StoredSpaceAdminWork {
        changes: vec![StoredSpaceChange::RemoveDevice([5; 32])],
        record: Some(vec![9; 64]),
    };
    store::update_space(&store, &SPACE, |space| space.admin_work = Some(work.clone()))
        .expect("intent");
    let cut = StoredSpaceChange::RemoveDevice([6; 32]);
    store::update_space(&store, &SPACE, |space| space.unanswered_cuts = vec![cut.clone()])
        .expect("cut");
    drop(store);
    let store = store::open_app_sql_store(directory.path()).expect("reopen");
    let stored = store::get_space(&store, &SPACE).expect("get").expect("stored");
    assert_eq!((stored.space.admin_work, stored.cursor), (Some(work.clone()), 4));
    store::adopt_space(&store, &SPACE, &space(), &[]).expect("replace");
    let kept = store::get_space(&store, &SPACE).expect("get").expect("stored").space;
    assert_eq!(kept.admin_work, Some(StoredSpaceAdminWork { record: None, ..work }));
    assert_eq!(kept.unanswered_cuts, [cut]);
    assert_eq!(cursor(&store), 0);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
    assert_eq!(store::list_spaces(&store).expect("spaces")[0].0, SPACE);
}

#[test]
fn a_page_that_does_not_follow_the_log_is_refused() {
    let (_directory, store) = opened();
    let mut gap = page(&[(9, 1)]);
    gap.after = 4;
    assert!(store::commit_space_page(&store, &SPACE, &gap).is_err());
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(5, 1), (4, 2)])).is_err());
    store::rewind_space_cursor(&store, &SPACE, &[]).expect("rewind");
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(4, 1)])).is_err());
    assert_eq!(cursor(&store), 0);
    assert!(store::list_space_entries(&store, &SPACE).expect("entries").is_empty());
}

#[test]
fn an_epoch_record_row_is_never_replaced() {
    let (_directory, store) = opened();
    let mut epoch = page(&[(4, 1)]);
    epoch.entries[0].1.kind = StoredSpaceEntryKind::Epoch { record: vec![6; 8] };
    store::commit_space_page(&store, &SPACE, &epoch).expect("epoch");
    assert!(store::commit_space_page(&store, &SPACE, &page(&[(4, 2)])).is_err());
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    assert_eq!(entries, epoch.entries);
    store::commit_space_page(&store, &SPACE, &page(&[(5, 2)])).expect("next");
    let mut later = page(&[(6, 3)]);
    later.entries[0].1.kind = StoredSpaceEntryKind::Epoch { record: vec![6; 8] };
    store::commit_space_page(&store, &SPACE, &later).expect("later epoch");
    assert!(store::rewind_space_cursor(&store, &SPACE, &[(1, [2; 32])]).is_err());
    let moved = [(1, [2; 32]), (2, [3; 32]), (3, [1; 32])];
    store::rewind_space_cursor(&store, &SPACE, &moved).expect("moved");
    let entries = store::list_space_entries(&store, &SPACE).expect("entries");
    let records = [&later, &epoch].map(|page| page.entries[0].1.clone());
    let [later, epoch] = records;
    assert_eq!(entries, vec![(1, entry(2)), (2, later), (3, epoch)]);
}

#[test]
fn a_settled_entry_is_not_run_again_after_a_rewind() {
    let (_directory, store) = opened();
    let crashed = StoredSpaceEntryState::Rejected(SpaceRejection::Crashed);
    let mut rejected = page(&[(4, 1)]);
    rejected.entries[0].1.state = crashed;
    store::commit_space_page(&store, &SPACE, &rejected).expect("rejected");
    store::commit_space_page(&store, &SPACE, &page(&[(5, 2)])).expect("merged");
    let log = [(4, [1; 32]), (5, [2; 32]), (8, [1; 32])];
    store::rewind_space_cursor(&store, &SPACE, &log).expect("rewind");
    let mut again = page(&[(4, 1), (5, 2), (8, 1)]);
    let record = store::get_space(&store, &SPACE).expect("space").expect("stored");
    assert_eq!((record.adoption(), record.cursor), (0, 0));
    again.generation = record.generation;
    for (_, row) in &mut again.entries {
        row.state = StoredSpaceEntryState::Attempting(1);
    }
    store::commit_space_page(&store, &SPACE, &again).expect("same hashes");
    let states: Vec<_> = store::list_space_entries(&store, &SPACE)
        .expect("entries")
        .into_iter()
        .map(|(seq, row)| (seq, row.state))
        .collect();
    assert_eq!(states, vec![(4, crashed), (5, entry(2).state), (8, crashed)]);
    store::adopt_space(&store, &SPACE, &space(), &[]).expect("adopted again");
    let record = store::get_space(&store, &SPACE).expect("space").expect("stored");
    assert_eq!(record.adoption(), 1);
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

#[test]
fn a_repository_cloned_onto_a_reused_directory_number_inherits_no_team_trust() {
    const REPOSITORY: &str = "directory:1:2";
    const RETIRED: &str = "directory:1:2@10";
    let device = "d".repeat(64);
    let (_directory, store) = opened();
    let link = StoredSpaceLink { root: "a".repeat(40), space: SPACE };
    store::trust_device(&store, REPOSITORY, &device).expect("trusted");
    store::link_space_repository(&store, REPOSITORY, &link, None).expect("linked");
    let trusted = |repository| store::list_trusted_devices(&store, repository).expect("trusted");
    let linked = |repository| store::get_space_link(&store, repository).expect("link");
    for created_ns in [10, 10] {
        store::recognise_team_repository(&store, REPOSITORY, created_ns).expect("recognised");
        assert_eq!(trusted(REPOSITORY), [device.clone()]);
        assert_eq!(linked(REPOSITORY), Some(link.clone()));
    }

    let claimed =
        store::claim_team_document(&store, DOCUMENT, REPOSITORY, store::ForeignOwner::Keep);
    assert!(claimed.expect("claimed"));
    store::recognise_team_repository(&store, REPOSITORY, 11).expect("another repository");
    assert!(trusted(REPOSITORY).is_empty());
    assert!(store::list_space_links(&store).expect("links").is_empty());
    assert_eq!(trusted(RETIRED), [device.clone()]);
    assert!(store::untrust_device(&store, REPOSITORY, &device).expect("untrusted"));
    assert!(store::list_all_trusted_devices(&store).expect("devices").is_empty());

    store::trust_device(&store, REPOSITORY, &device).expect("trusted again");
    store::recognise_team_repository(&store, REPOSITORY, 12).expect("a third repository");
    assert!(store::list_all_trusted_devices(&store).expect("devices").is_empty());
}
