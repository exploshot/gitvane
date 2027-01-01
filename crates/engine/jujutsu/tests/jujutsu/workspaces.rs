use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use crate::fixture::Fixture;
use engine_jujutsu::{Checkpoint, JujutsuChange, JujutsuRemovalSteps, JujutsuRepository};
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

        writable(root).forget_workspace(SECOND, &|| Ok(())).unwrap();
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

fn remove(root: &Path, folder: &Path, checkpoint: Checkpoint<'_>) -> Result<(), Error> {
    remove_with(root, folder, checkpoint, &|| Ok(()))
}

fn remove_with(
    root: &Path,
    folder: &Path,
    checkpoint: Checkpoint<'_>,
    unregister: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let repository = writable(root);
    let workspace = repository.removable_workspace(folder)?.unwrap();
    let require = |_| Ok(Vec::new());
    let steps = JujutsuRemovalSteps { require: &require, unregister, checkpoint };
    repository.remove_workspace(writable(folder), &workspace, &steps)
}

fn unrecorded(removed: Result<(), Error>, named: &str) {
    match removed {
        Err(Error::Jujutsu { refusal: JujutsuRefusal::Unrecorded, detail })
            if detail.contains(named) => {}
        answer => panic!("{named} should stay unrecorded, got {answer:?}"),
    }
}

#[test]
fn a_workspace_folder_stays_unless_all_of_it_is_recorded_and_forgotten() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    let elsewhere = tempfile::tempdir().unwrap();
    let second = elsewhere.path().canonicalize().unwrap().join(SECOND);
    let root = fixture.root();
    writable(root).add_workspace(SECOND, &second, &first.id().hex(), None, &|| Ok(())).unwrap();

    std::fs::create_dir(second.join(".git")).unwrap();
    unrecorded(remove(root, &second, &|| Ok(())), ".git");
    std::fs::remove_dir(second.join(".git")).unwrap();

    std::fs::create_dir_all(second.join("inner/.jj")).unwrap();
    unrecorded(remove(root, &second, &|| Ok(())), "inner");
    std::fs::remove_dir_all(second.join("inner")).unwrap();

    let late = elsewhere.path().canonicalize().unwrap().join("second.gitvane-removing/late");
    let written = remove(root, &second, &|| {
        if !second.exists() {
            std::fs::write(&late, "late\n").unwrap();
        }
        Ok(())
    });
    unrecorded(written, "late");
    assert_eq!(read(&second, "late"), "late\n");

    let calls = Cell::new(0);
    let failed = remove(root, &second, &|| {
        if !second.exists() {
            calls.set(calls.get() + 1);
        }
        match calls.get() {
            2 => Err(Error::JujutsuRepository),
            _ => Ok(()),
        }
    });
    assert!(matches!(failed, Err(Error::JujutsuRepository)));
    assert_eq!(read(&second, NOTE), "one\n");
    assert_eq!(open(root).workspaces().unwrap().len(), 2);

    remove(root, &second, &|| Ok(())).unwrap();
    assert!(!second.exists());
    assert_eq!(open(root).workspaces().unwrap().len(), 1);
}

#[test]
fn a_removal_cancelled_after_the_move_leaves_the_folder_up_to_date() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    let elsewhere = tempfile::tempdir().unwrap();
    let second = elsewhere.path().canonicalize().unwrap().join(SECOND);
    let root = fixture.root();
    writable(root).add_workspace(SECOND, &second, &first, None, &|| Ok(())).unwrap();
    std::fs::write(second.join(DRAFT), "unsaved\n").unwrap();
    let cancelled = remove(root, &second, &|| match second.exists() {
        true => Ok(()),
        false => Err(Error::JujutsuRepository),
    });
    assert!(matches!(cancelled, Err(Error::JujutsuRepository)));
    assert_eq!(read(&second, DRAFT), "unsaved\n");
    remove(root, &second, &|| Ok(())).unwrap();
    assert!(!second.exists());
}

#[test]
fn a_folder_left_over_after_forgetting_is_deleted_only_when_nothing_in_it_changed() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    let elsewhere = tempfile::tempdir().unwrap();
    let second = elsewhere.path().canonicalize().unwrap().join(SECOND);
    let aside = second.with_file_name("second.gitvane-removing");
    let root = fixture.root();
    for changed in [false, true] {
        writable(root).add_workspace(SECOND, &second, &first, None, &|| Ok(())).unwrap();
        let crashed = catch_unwind(AssertUnwindSafe(|| {
            remove_with(root, &second, &|| Ok(()), &|| panic!("crash"))
        }));
        assert!(crashed.is_err() && aside.exists() && !second.exists());
        if changed {
            std::fs::write(aside.join(DRAFT), "late\n").unwrap();
        }
        let leftovers = writable(root).recover_removals(&|| Ok(())).unwrap();
        let [leftover] = leftovers.as_slice() else {
            panic!("{leftovers:?}");
        };
        assert_eq!(leftover.deleted, !changed);
        assert!(!aside.exists());
        assert_eq!(second.exists(), changed);
    }
    assert_eq!(read(&second, DRAFT), "late\n");
}
