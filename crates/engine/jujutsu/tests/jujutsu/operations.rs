use std::path::Path;

use crate::fixture::Fixture;
use engine_jujutsu::{
    JujutsuBookmarkChange, JujutsuChange, JujutsuChanged, JujutsuRepository, JujutsuSteps,
};
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, UndoRejection, UndoStop};
use shared_types::{CommitIdentity, UndoKind};

const NOTE: &str = "note";
const OPERATIONS: &str = ".jj/repo/op_store/operations";
const GIT_HEAD: &str = ".git/HEAD";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn open(root: &Path) -> JujutsuRepository {
    let index = tempfile::tempdir().unwrap();
    JujutsuRepository::open(root, index.path()).unwrap()
}

fn write(root: &Path, change: &JujutsuChange) -> Result<JujutsuChanged, Error> {
    JujutsuRepository::open_to_write(root, Some(&identity()))?.change(change, &|| Ok(()))
}

fn steps(root: &Path) -> JujutsuSteps {
    open(root).undo_steps(&|| Ok(())).unwrap()
}

fn undo(root: &Path) -> Result<JujutsuChanged, Error> {
    write(root, &JujutsuChange::Undo { seen: open(root).operation() })
}

fn redo(root: &Path) -> Result<JujutsuChanged, Error> {
    write(root, &JujutsuChange::Redo { seen: open(root).operation() })
}

fn operations(root: &Path) -> usize {
    std::fs::read_dir(root.join(OPERATIONS)).unwrap().count()
}

fn note(root: &Path) -> String {
    std::fs::read_to_string(root.join(NOTE)).unwrap()
}

fn state(root: &Path, visible: bool) -> (String, String, Vec<(String, String)>, Option<String>) {
    let repository = open(root);
    let named = repository.references(&|| Ok(())).unwrap();
    let named = named.into_iter().map(|found| (found.branch.full_name, found.branch.target_sha));
    let head = visible.then(|| std::fs::read_to_string(root.join(GIT_HEAD)).unwrap());
    (repository.revision("@").unwrap().commit.sha, note(root), named.collect(), head)
}

#[test]
fn undo_gives_back_each_state_and_redo_the_later_one() {
    for visible in [true, false] {
        let mut fixture =
            if visible { Fixture::beside_git() } else { Fixture::without_visible_git() };
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First").id().hex();
        fixture.write(NOTE, "two\n");
        let second = fixture.commit("Second").id().hex();
        let root = fixture.root();
        let message = "Described".to_owned();
        let bookmark =
            JujutsuBookmarkChange::Create { name: "topic".to_owned(), revision: second.clone() };
        let changes = [
            JujutsuChange::Describe { message: message.clone() },
            JujutsuChange::Commit { message, author: identity() },
            JujutsuChange::New { revision: first, bookmark: None },
            JujutsuChange::Bookmark(bookmark),
            JujutsuChange::Edit { revision: second },
        ];
        let mut states = vec![state(root, visible)];
        for change in &changes {
            write(root, change).unwrap();
            states.push(state(root, visible));
        }
        assert_eq!(states.len(), 6);
        let before = operations(root);
        for earlier in states.iter().rev().skip(1) {
            undo(root).unwrap();
            assert_eq!(&state(root, visible), earlier);
        }
        for later in &states[1..] {
            redo(root).unwrap();
            assert_eq!(&state(root, visible), later);
        }
        assert_eq!(operations(root), before + 2 * changes.len());
        let nothing = redo(root);
        assert!(matches!(nothing, Err(Error::Undo { reason: UndoRejection::NothingToRedo })));
        undo(root).unwrap();
        assert_eq!(&state(root, visible), &states[4]);
    }
}

#[test]
fn an_edit_made_since_is_recorded_and_undone_only_as_its_own_step() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    let root = fixture.root();
    write(root, &JujutsuChange::Describe { message: "Described".to_owned() }).unwrap();
    assert!(!steps(root).undo[0].moves_files);
    fixture.write(NOTE, "unsaved\n");

    let refused = undo(root);
    assert!(matches!(refused, Err(Error::Undo { reason: UndoRejection::EntryChanged })));
    assert_eq!(note(root), "unsaved\n");
    let recorded = steps(root);
    assert!(recorded.undo[0].kind == UndoKind::SavedFolder && recorded.undo[0].moves_files);
    undo(root).unwrap();
    assert_eq!(note(root), "one\n");
    let undone = steps(root);
    assert_eq!(undone.undo[0].operation, recorded.undo[1].operation);
    assert!(undone.redo.unwrap().kind == UndoKind::SavedFolder);
    redo(root).unwrap();
    assert_eq!(note(root), "unsaved\n");
}

#[test]
fn a_step_of_gitvane_has_its_own_kind_and_any_other_keeps_the_text_of_jujutsu() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    let root = fixture.root();
    let (old, new) = ("old".to_owned(), "new".to_owned());
    for change in [
        JujutsuBookmarkChange::Create { name: old.clone(), revision: first.clone() },
        JujutsuBookmarkChange::Rename { from: old, to: new.clone() },
        JujutsuBookmarkChange::Delete { name: new, expected: None },
    ] {
        write(root, &JujutsuChange::Bookmark(change)).unwrap();
    }
    write(root, &JujutsuChange::Edit { revision: first.clone() }).unwrap();
    let undo = steps(root).undo;
    let worded = undo.iter().map(|step| (step.kind, step.label.as_str())).collect::<Vec<_>>();
    assert_eq!(
        worded[..5],
        [
            (UndoKind::EditCommit, &first[..12]),
            (UndoKind::DeleteBranch, "new"),
            (UndoKind::RenameBranch, "old → new"),
            (UndoKind::CreateBranch, "old"),
            (UndoKind::Operation, "First"),
        ]
    );
}

#[test]
fn undo_stops_before_it_would_drop_what_git_made() {
    for (reference, named_before) in
        [(".git/refs/heads/topic", false), (".git/refs/heads/topic", true), (GIT_HEAD, false)]
    {
        let mut fixture = Fixture::beside_git();
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First");
        let side = fixture.commit_on(&[&first], &[&first]).id().hex();
        let root = fixture.root();
        if named_before {
            let (name, revision) = ("topic".to_owned(), first.id().hex());
            let create = JujutsuBookmarkChange::Create { name, revision };
            write(root, &JujutsuChange::Bookmark(create)).unwrap();
        }
        let reference = root.join(reference);
        std::fs::write(&reference, format!("{side}\n")).unwrap();
        write(root, &JujutsuChange::Describe { message: "Described".to_owned() }).unwrap();
        let listed = steps(root);
        assert_eq!((listed.undo.len(), listed.stop), (1, Some(UndoStop::MadeWithGit)));
        undo(root).unwrap();
        let stopped = UndoRejection::Stopped { reason: UndoStop::MadeWithGit };
        assert!(matches!(undo(root), Err(Error::Undo { reason }) if reason == stopped));
        assert_eq!(std::fs::read_to_string(reference).unwrap().trim(), side);
    }
}
