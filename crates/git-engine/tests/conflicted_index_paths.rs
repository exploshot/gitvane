#[path = "../src/conflicts/index_paths.rs"]
mod index_paths;

use git2::{Index, IndexConflict, IndexEntry, IndexTime, Oid};

const OPERATION: &str = "conflicted_index_paths_test";
const REGULAR_FILE_MODE: u32 = 0o100644;
const INDEX_STAGE_SHIFT: u16 = 12;
const ANCESTOR_STAGE: u16 = 1;
const OUR_STAGE: u16 = 2;
const THEIR_STAGE: u16 = 3;
const INVALID_UTF8_PATH: &[u8] = &[0xff];

fn entry(path: &[u8], stage: u16) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: REGULAR_FILE_MODE,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: Oid::zero(),
        flags: stage << INDEX_STAGE_SHIFT,
        flags_extended: 0,
        path: path.to_vec(),
    }
}

#[test]
fn collects_each_conflicted_path_in_sorted_order() {
    let mut index = Index::new().expect("create index");
    let paths = [b"z.txt".as_slice(), b"a.txt".as_slice()];
    for path in paths {
        index.add(&entry(path, ANCESTOR_STAGE)).expect("add ancestor");
        index.add(&entry(path, OUR_STAGE)).expect("add our stage");
        index.add(&entry(path, THEIR_STAGE)).expect("add their stage");
    }
    let population = index.conflicts().expect("open conflicts").count();
    assert!(population > 0);
    let actual = index_paths::conflicted_index_paths(&index, OPERATION).expect("collect paths");
    assert_eq!(actual.len(), population);
    assert_eq!(actual.into_iter().collect::<Vec<_>>(), ["a.txt", "z.txt"]);
}

#[test]
fn rejects_non_utf8_conflicted_path() {
    assert_eq!(index_paths::NON_UTF8_CONFLICT_PATH, "conflicted path is not UTF-8");
    let mut index = Index::new().expect("create index");
    index.add(&entry(INVALID_UTF8_PATH, OUR_STAGE)).expect("add conflict");
    let population = index.conflicts().expect("open conflicts").count();
    assert!(population > 0);
    let error = index_paths::conflicted_index_paths(&index, OPERATION).unwrap_err();
    match error {
        index_paths::ConflictPathsError::NonUtf8(error) => {
            assert_eq!(error.valid_up_to(), 0);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn git_conflict_error_keeps_operation_and_detail() {
    let error = index_paths::ConflictPathsError::Git {
        operation: OPERATION,
        detail: "index conflict failed".to_string(),
    };
    let index_paths::ConflictPathsError::Git { operation, detail } = error else {
        panic!("expected git conflict error");
    };
    assert_eq!(operation, OPERATION);
    assert_eq!(detail, "index conflict failed");
}

#[test]
fn first_conflict_side_prefers_ours_then_theirs_then_ancestor() {
    let conflict = IndexConflict {
        ancestor: Some(entry(b"ancestor", ANCESTOR_STAGE)),
        our: Some(entry(b"ours", OUR_STAGE)),
        their: Some(entry(b"theirs", THEIR_STAGE)),
    };
    let selected = index_paths::first_conflict_side_entry(&conflict).expect("select side");
    assert_eq!(selected.path, b"ours");

    let conflict = IndexConflict {
        ancestor: Some(entry(b"ancestor", ANCESTOR_STAGE)),
        our: None,
        their: Some(entry(b"theirs", THEIR_STAGE)),
    };
    let selected = index_paths::first_conflict_side_entry(&conflict).expect("select side");
    assert_eq!(selected.path, b"theirs");

    let conflict = IndexConflict {
        ancestor: Some(entry(b"ancestor", ANCESTOR_STAGE)),
        our: None,
        their: None,
    };
    let selected = index_paths::first_conflict_side_entry(&conflict).expect("select side");
    assert_eq!(selected.path, b"ancestor");
}
