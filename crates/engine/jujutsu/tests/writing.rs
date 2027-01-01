mod fixture;

use std::path::Path;

use engine_jujutsu::{JujutsuChange, JujutsuChanged, JujutsuRepository};
use fixture::Fixture;
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

const NOTE: &str = "note";
const OPERATIONS: &str = ".jj/repo/op_store/operations";
const INDEX_SEGMENTS: &str = ".jj/repo/index/segments";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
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
        let named = JujutsuRepository::open(root).unwrap().revision("@").unwrap();
        assert_eq!(named.commit.summary, "Named");

        fixture.write(NOTE, "three\n");
        let before = operations(root);
        let change = JujutsuChange::Commit { message: "Third".to_owned(), author: identity() };
        let third = write(root, &change).unwrap();
        assert_eq!(operations(root), before + 2);
        let repository = JujutsuRepository::open(root).unwrap();
        let revision = repository.revision("@-").unwrap();
        assert_eq!((revision.commit.sha, revision.change_id), (third.commit, named.change_id));
        assert_eq!(note(root), "three\n");

        fixture.write(NOTE, "unsaved\n");
        let new = JujutsuChange::New { revision: first.id().hex() };
        write(root, &new).unwrap();
        assert_eq!(note(root), "one\n");
        let history = JujutsuRepository::open(root).unwrap().history(0, 100, &|| Ok(())).unwrap();
        let left = history
            .revisions
            .iter()
            .find(|revision| revision.commit.summary.is_empty() && revision.workspaces.is_empty());
        let left = left.unwrap().commit.sha.clone();
        write(root, &JujutsuChange::Edit { revision: left.clone() }).unwrap();
        assert_eq!(note(root), "unsaved\n");
        let current = JujutsuRepository::open(root).unwrap().revision("@").unwrap();
        assert_eq!(current.commit.sha, left);
    }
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
    let describe = JujutsuChange::Describe { message: "Named".to_owned() };
    let refusal = write(root, &describe).unwrap_err();
    assert!(matches!(refusal, Error::Jujutsu { refusal: JujutsuRefusal::OtherIndex, .. }));
    assert_eq!(operations(root), before);
}
