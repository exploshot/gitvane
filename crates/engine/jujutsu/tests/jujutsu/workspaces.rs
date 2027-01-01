use std::path::Path;

use crate::fixture::Fixture;
use engine_jujutsu::{JujutsuChange, JujutsuRepository};
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

const NOTE: &str = "note";
const OTHER: &str = "other";
const DRAFT: &str = "draft";
const SECOND: &str = "second";
const RECOVERED: &str = "recovered";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn open(root: &Path) -> JujutsuRepository {
    let index = tempfile::tempdir().unwrap();
    JujutsuRepository::open(root, index.path()).unwrap()
}

fn writable(root: &Path) -> JujutsuRepository {
    JujutsuRepository::open_to_write(root, Some(&identity())).unwrap()
}

fn write(root: &Path, change: &JujutsuChange) {
    writable(root).change(change, &|| Ok(())).unwrap();
}

fn commit(root: &Path, message: &str) {
    write(root, &JujutsuChange::Commit { message: message.to_owned(), author: identity() });
}

fn read(root: &Path, file: &str) -> String {
    std::fs::read_to_string(root.join(file)).unwrap()
}

#[test]
fn two_workspaces_commit_without_losing_work_and_forgetting_deletes_nothing() {
    for mut fixture in [Fixture::beside_git(), Fixture::without_visible_git()] {
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First");
        let elsewhere = tempfile::tempdir().unwrap();
        let second = elsewhere.path().canonicalize().unwrap().join(SECOND);
        let root = fixture.root();
        writable(root).add_workspace(SECOND, &second, &first.id().hex(), None, &|| Ok(())).unwrap();
        assert_eq!(read(&second, NOTE), "one\n");

        std::fs::write(second.join(OTHER), "theirs\n").unwrap();
        commit(&second, "Theirs");
        fixture.write(DRAFT, "mine\n");
        commit(root, "Mine");
        assert_eq!(read(root, DRAFT), "mine\n");
        assert_eq!(read(&second, OTHER), "theirs\n");
        let history = open(root).history(0, 100, &|| Ok(())).unwrap();
        let summaries: Vec<_> =
            history.revisions.iter().map(|revision| revision.commit.summary.as_str()).collect();
        assert!(summaries.contains(&"Theirs") && summaries.contains(&"Mine"));
        assert_eq!(open(root).workspaces().unwrap().len(), 2);

        writable(root).forget_workspace(&second, &|| Ok(())).unwrap();
        assert_eq!(open(root).workspaces().unwrap().len(), 1);
        assert_eq!(read(&second, OTHER), "theirs\n");
    }
}

#[test]
fn a_folder_that_is_behind_is_brought_up_to_date_without_losing_a_byte() {
    let mut fixture = Fixture::without_visible_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    let elsewhere = tempfile::tempdir().unwrap();
    let second = elsewhere.path().canonicalize().unwrap().join(SECOND);
    let root = fixture.root();
    writable(root).add_workspace(SECOND, &second, &first.id().hex(), None, &|| Ok(())).unwrap();
    write(&second, &JujutsuChange::Edit { revision: first.id().hex() });
    std::fs::write(second.join(NOTE), "reworked\n").unwrap();
    write(&second, &JujutsuChange::Describe { message: "Reworked".to_owned() });

    fixture.write(DRAFT, "unsaved\n");
    assert!(open(root).status(&|| Ok(())).unwrap().status.stale);
    let describe = JujutsuChange::Describe { message: "Too early".to_owned() };
    assert!(matches!(
        writable(root).change(&describe, &|| Ok(())),
        Err(Error::Jujutsu { refusal: JujutsuRefusal::StaleWorkingCopy, .. })
    ));

    let updated = writable(root).update_stale(&|| Ok(())).unwrap();
    assert_eq!(read(root, NOTE), "reworked\n");
    let repository = open(root);
    assert!(!repository.status(&|| Ok(())).unwrap().status.stale);
    let history = repository.history(0, 100, &|| Ok(())).unwrap();
    let recovered = history
        .revisions
        .iter()
        .find(|revision| revision.commit.summary.starts_with(RECOVERED))
        .unwrap();
    let kept = repository.file_at(&recovered.commit.sha, DRAFT).unwrap();
    assert_eq!(kept.as_deref(), Some(b"unsaved\n".as_slice()));
    let again = writable(root).update_stale(&|| Ok(())).unwrap();
    assert_eq!(again.operation, updated.operation);
}
