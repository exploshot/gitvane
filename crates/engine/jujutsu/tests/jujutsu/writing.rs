use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::fixture::Fixture;
use engine_jujutsu::{JujutsuChange, JujutsuChanged, JujutsuRepository};
use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::{CommitIdentity, WorkingTreeStatus};

const LOCAL_FILE: &str = ".env";
const NOTE: &str = "note";
const LARGE_FILE: &str = "large";
const MAX_NEW_FILE_BYTES: usize = 1024 * 1024;
const UNSAVED: &str = "unsaved";
const OPERATIONS: &str = ".jj/repo/op_store/operations";
const OPERATION_HEADS: &str = ".jj/repo/op_heads/heads";
const REPOSITORY: &str = ".jj/repo";
const INDEX_SEGMENTS: &str = ".jj/repo/index/segments";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn open(root: &Path) -> JujutsuRepository {
    let index = tempfile::tempdir().unwrap();
    JujutsuRepository::open(root, index.path()).unwrap()
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.join(REPOSITORY)];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    files
}

fn operation_head(root: &Path) -> PathBuf {
    let mut heads = std::fs::read_dir(root.join(OPERATION_HEADS)).unwrap();
    let head = heads.next().unwrap().unwrap().path();
    assert!(heads.next().is_none());
    head
}

fn write(root: &Path, change: &JujutsuChange) -> Result<JujutsuChanged, Error> {
    JujutsuRepository::open_to_write(root, Some(&identity()))?.change(change, &|| Ok(()))
}

fn operations(root: &Path) -> usize {
    std::fs::read_dir(root.join(OPERATIONS)).unwrap().count()
}

fn note(root: &Path) -> String {
    std::fs::read_to_string(root.join(NOTE)).unwrap()
}

#[test]
fn each_change_is_one_operation_and_unsaved_work_is_recorded_first() {
    for mut fixture in [Fixture::beside_git(), Fixture::without_visible_git()] {
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First");
        fixture.write(NOTE, "two\n");
        fixture.commit("Second");
        let root = fixture.root();

        let before = operations(root);
        write(root, &JujutsuChange::Describe { message: "Named".to_owned() }).unwrap();
        assert_eq!(operations(root), before + 1);
        let named = open(root).revision("@").unwrap();
        assert_eq!(named.commit.summary, "Named");

        fixture.write(NOTE, "three\n");
        let before = operations(root);
        let change = JujutsuChange::Commit { message: "Third".to_owned(), author: identity() };
        let third = write(root, &change).unwrap();
        assert_eq!(operations(root), before + 2);
        let repository = open(root);
        let revision = repository.revision("@-").unwrap();
        assert_eq!((revision.commit.sha, revision.change_id), (third.commit, named.change_id));
        assert_eq!(note(root), "three\n");

        fixture.write(NOTE, "unsaved\n");
        let new = JujutsuChange::New { revision: first.id().hex(), bookmark: None };
        write(root, &new).unwrap();
        assert_eq!(note(root), "one\n");
        let history = open(root).history(0, 100, &|| Ok(())).unwrap();
        let left = history
            .revisions
            .iter()
            .find(|revision| revision.commit.summary.is_empty() && revision.workspaces.is_empty());
        let left = left.unwrap().commit.sha.clone();
        write(root, &JujutsuChange::Edit { revision: left.clone() }).unwrap();
        assert_eq!(note(root), "unsaved\n");
        let current = open(root).revision("@").unwrap();
        assert_eq!(current.commit.sha, left);
    }
}

fn split_operations(fixture: &mut Fixture, bookmarked_commit: &Commit) {
    let shared = operation_head(fixture.root());
    fixture.bookmark("kept", bookmarked_commit);
    let root = fixture.root();
    let bookmarked = operation_head(root);
    std::fs::remove_file(&bookmarked).unwrap();
    std::fs::write(shared, "").unwrap();
    write(root, &JujutsuChange::Describe { message: "Named".to_owned() }).unwrap();
    std::fs::write(bookmarked, "").unwrap();
    assert_eq!(std::fs::read_dir(root.join(OPERATION_HEADS)).unwrap().count(), 2);
}

#[test]
fn a_refused_change_on_two_operation_heads_leaves_the_repository_writable() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    split_operations(&mut fixture, &first);
    let root = fixture.root();

    let absent = JujutsuChange::Edit { revision: "absent".to_owned() };
    assert!(matches!(write(root, &absent), Err(Error::RevisionNotFound { .. })));
    operation_head(root);
    fixture.write(NOTE, "two\n");
    write(root, &JujutsuChange::Describe { message: "Again".to_owned() }).unwrap();
    operation_head(root);
    let repository = open(root);
    assert_eq!(repository.revision("@").unwrap().commit.summary, "Again");
    assert_eq!(repository.revision("kept").unwrap().commit.sha, first.id().hex());
}

#[test]
fn a_commit_that_brings_an_ignored_local_file_is_refused_by_name() {
    let mut fixture = Fixture::beside_git();
    fixture.write(LOCAL_FILE, "theirs\n");
    let with_file = fixture.commit("With the file");
    std::fs::remove_file(fixture.root().join(LOCAL_FILE)).unwrap();
    fixture.write(".gitignore", LOCAL_FILE);
    fixture.commit("Without the file");
    fixture.write(LOCAL_FILE, "mine\n");
    fixture.write(UNSAVED, "mine\n");
    let root = fixture.root();
    let before = operation_head(root);

    let new = JujutsuChange::New { revision: with_file.id().hex(), bookmark: None };
    let Err(Error::Jujutsu { refusal: JujutsuRefusal::FilesInTheWay, detail }) = write(root, &new)
    else {
        panic!("the local file was not named");
    };
    assert_eq!(detail, LOCAL_FILE);
    assert_eq!(std::fs::read_to_string(root.join(LOCAL_FILE)).unwrap(), "mine\n");
    assert_eq!(operation_head(root), before);

    std::fs::remove_file(root.join(LOCAL_FILE)).unwrap();
    write(root, &new).unwrap();
    assert_eq!(std::fs::read_to_string(root.join(LOCAL_FILE)).unwrap(), "theirs\n");
    assert!(!root.join(UNSAVED).exists());
    let history = open(root).history(0, 100, &|| Ok(())).unwrap();
    let mut left = history
        .revisions
        .iter()
        .filter(|revision| revision.commit.summary.is_empty() && revision.workspaces.is_empty());
    let edit = JujutsuChange::Edit { revision: left.next().unwrap().commit.sha.clone() };
    write(root, &edit).unwrap();
    assert_eq!(std::fs::read_to_string(root.join(UNSAVED)).unwrap(), "mine\n");
}

#[test]
fn two_operation_heads_are_read_together_and_nothing_is_stored() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    let revisions = open(fixture.root()).history(0, 100, &|| Ok(())).unwrap().revisions.len();
    split_operations(&mut fixture, &first);
    let root = fixture.root();

    let untouched = files(root);
    let repository = open(root);
    assert_eq!(repository.revision("@").unwrap().commit.summary, "Named");
    assert_eq!(repository.revision("kept").unwrap().commit.sha, first.id().hex());
    let history = repository.history(0, 100, &|| Ok(())).unwrap();
    assert_eq!(history.revisions.len(), revisions);
    assert_eq!(files(root), untouched);
}

#[test]
fn an_index_of_another_version_refuses_writing() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    let root = fixture.root();
    let segments: Vec<_> = std::fs::read_dir(root.join(INDEX_SEGMENTS)).unwrap().collect();
    assert!(!segments.is_empty());
    for segment in segments {
        let path = segment.unwrap().path();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0] = u8::MAX;
        std::fs::write(&path, bytes).unwrap();
    }
    let before = operations(root);
    let untouched = files(root);
    assert_eq!(open(root).revision("@-").unwrap().commit.summary, "First");
    assert!(untouched.keys().any(|path| path.starts_with(root.join(INDEX_SEGMENTS))));
    assert_eq!(files(root), untouched);
    let describe = JujutsuChange::Describe { message: "Named".to_owned() };
    let refusal = write(root, &describe).unwrap_err();
    assert!(matches!(refusal, Error::Jujutsu { refusal: JujutsuRefusal::OtherIndex, .. }));
    assert_eq!(operations(root), before);
}

#[test]
fn a_new_file_too_large_for_the_commit_is_named_and_stays_in_the_folder() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    fixture.write(NOTE, "two\n");
    fixture.write(LARGE_FILE, &"x".repeat(MAX_NEW_FILE_BYTES + 1));
    let root = fixture.root();
    let commit = JujutsuChange::Commit { message: "Second".to_owned(), author: identity() };
    assert_eq!(write(root, &commit).unwrap().left_out, [LARGE_FILE]);

    assert_eq!(open(root).file_at("@-", LARGE_FILE).unwrap(), None);
    let status = open(root).status(&|| Ok(())).unwrap().status;
    let [left] = status.entries.as_slice() else {
        panic!("{:?}", status.entries);
    };
    assert_eq!(
        (left.path.as_str(), left.worktree_status),
        (LARGE_FILE, WorkingTreeStatus::Untracked)
    );
}
