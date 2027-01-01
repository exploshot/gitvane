use std::path::Path;

use crate::fixture::Fixture;
use engine_jujutsu::{
    JujutsuChange, JujutsuChanged, JujutsuPart, JujutsuRepository, JujutsuRewrite, JujutsuSplit,
};
use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::{
    CommitIdentity, CommitMoveDirection, HistoryEdit, RebaseAction, RebasePlan, RebaseStep,
};

const NOTE: &str = "note";
const OPERATIONS: &str = ".jj/repo/op_store/operations";
const REMOTE_TOPIC: &str = ".git/refs/remotes/origin";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn open(root: &Path) -> JujutsuRepository {
    let index = tempfile::tempdir().unwrap();
    JujutsuRepository::open(root, index.path()).unwrap()
}

fn rewrite(root: &Path, rewrite: JujutsuRewrite) -> Result<JujutsuChanged, Error> {
    let change = JujutsuChange::Rewrite(rewrite);
    JujutsuRepository::open_to_write(root, Some(&identity()))?.change(&change, &|| Ok(()))
}

fn sha(root: &Path, revision: &str) -> String {
    open(root).revision(revision).unwrap().commit.sha
}

fn history(root: &Path) -> Vec<(String, String)> {
    let history = open(root).history(0, 100, &|| Ok(())).unwrap();
    let revisions = history.revisions.into_iter();
    revisions.map(|revision| (revision.commit.summary, revision.change_id)).collect()
}

fn folder(root: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(root).unwrap();
    let mut names: Vec<_> =
        entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.retain(|name| !name.starts_with('.'));
    names.sort();
    names
}

fn step(action: RebaseAction, commit_oid: String) -> RebaseStep {
    RebaseStep {
        action,
        commit_oid,
        message: None,
        author: None,
        timestamp: None,
        offset_minutes: 0,
    }
}

fn tree(commit: &Commit) -> String {
    commit.tree_ids().as_resolved().unwrap().hex()
}

#[test]
fn each_rewrite_is_one_operation_and_children_and_bookmarks_follow() {
    for mut fixture in [Fixture::beside_git(), Fixture::without_visible_git()] {
        for (file, message) in [("a", "First"), ("b", "Second"), ("c", "Third")] {
            fixture.write(file, "content\n");
            let commit = fixture.commit(message);
            if message == "Third" {
                fixture.bookmark("topic", &commit);
            }
        }
        fixture.write("unsaved", "mine\n");
        let root = fixture.root();
        let before = history(root);
        let [folder_change, third, second, first] = before.as_slice() else {
            panic!("{before:?}");
        };
        let named = |name: &str, known: &(String, String)| (name.to_owned(), known.1.clone());
        let operations = || std::fs::read_dir(root.join(OPERATIONS)).unwrap().count();

        let count = operations();
        let message = "Renamed".to_owned();
        let edit = HistoryEdit::Reword { commit_oid: sha(root, "@--"), message };
        rewrite(root, JujutsuRewrite::Edit(edit)).unwrap();
        assert_eq!(operations(), count + 2);
        let renamed = named("Renamed", second);
        assert_eq!(
            history(root),
            [folder_change.clone(), third.clone(), renamed.clone(), first.clone()]
        );

        let count = operations();
        let direction = CommitMoveDirection::Older;
        let edit = HistoryEdit::Move { commit_oid: sha(root, "@-"), direction };
        rewrite(root, JujutsuRewrite::Edit(edit)).unwrap();
        assert_eq!(operations(), count + 1);
        assert_eq!(history(root), [folder_change.clone(), renamed, third.clone(), first.clone()]);
        assert_eq!(sha(root, "topic"), sha(root, "@--"));
        assert_eq!(folder(root), ["a", "b", "c", "unsaved"]);

        let count = operations();
        let steps = vec![
            step(RebaseAction::Pick, sha(root, "@--")),
            step(RebaseAction::Squash, sha(root, "@-")),
        ];
        let plan = RebasePlan { upstream_oid: sha(root, "@---"), head_oid: sha(root, "@-"), steps };
        let squashed =
            rewrite(root, JujutsuRewrite::Rebase { plan, onto: None, bookmark: None }).unwrap();
        assert_eq!(operations(), count + 1);
        assert_eq!(history(root), [folder_change.clone(), third.clone(), first.clone()]);
        assert_eq!(squashed.commit, sha(root, "topic"));
        assert_eq!(folder(root), ["a", "b", "c", "unsaved"]);

        let count = operations();
        let edit = HistoryEdit::Drop { commit_oid: squashed.commit };
        rewrite(root, JujutsuRewrite::Edit(edit)).unwrap();
        assert_eq!(operations(), count + 1);
        assert_eq!(history(root), [folder_change.clone(), first.clone()]);
        assert_eq!(sha(root, "topic"), sha(root, "@-"));
        assert_eq!(folder(root), ["a", "unsaved"]);
    }
}

#[test]
fn a_conflict_stays_in_the_commits_and_is_counted() {
    let mut fixture = Fixture::beside_git();
    for content in ["one\n", "two\n", "three\n"] {
        fixture.write(NOTE, content);
        fixture.commit(content);
    }
    let root = fixture.root();
    let edit = HistoryEdit::Drop { commit_oid: sha(root, "@--") };
    let changed = rewrite(root, JujutsuRewrite::Edit(edit)).unwrap();
    assert_eq!(changed.conflicted, 2);
    assert!(open(root).revision("@-").unwrap().conflicted);
    assert_eq!(history(root).len(), 3);
}

#[test]
fn a_rewrite_below_a_published_commit_is_refused_as_a_whole() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    fixture.write("other", "two\n");
    let second = fixture.commit("Second").id().hex();
    let root = fixture.root();
    std::fs::create_dir_all(root.join(REMOTE_TOPIC)).unwrap();
    std::fs::write(root.join(REMOTE_TOPIC).join("topic"), format!("{second}\n")).unwrap();

    let message = "Renamed".to_owned();
    let edit = HistoryEdit::Reword { commit_oid: first.clone(), message };
    let refused = rewrite(root, JujutsuRewrite::Edit(edit));
    assert!(matches!(
        refused,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::Published, detail }) if detail == first
    ));
    assert_eq!([sha(root, "@-"), sha(root, "@--")], [second, first]);
}

#[test]
fn a_split_keeps_the_change_in_the_first_part_and_the_rest_in_the_folder() {
    for mut fixture in [Fixture::beside_git(), Fixture::without_visible_git()] {
        fixture.write("a", "content\n");
        let base = fixture.commit("Base");
        fixture.write("b", "content\n");
        let part = fixture.commit("Part");
        fixture.write("c", "content\n");
        let full = fixture.commit("Full");
        let root = fixture.root();
        let new = JujutsuChange::New { revision: base.id().hex(), bookmark: None };
        JujutsuRepository::open_to_write(root, None).unwrap().change(&new, &|| Ok(())).unwrap();
        fixture.write("b", "content\n");
        fixture.write("c", "content\n");
        let change_id = open(root).revision("@").unwrap().change_id;

        let split = |full: String| JujutsuSplit {
            base: tree(&base),
            full,
            parts: vec![JujutsuPart { message: "With b".to_owned(), tree: tree(&part) }],
            author: identity(),
        };
        let stale = rewrite(root, JujutsuRewrite::Split(split(tree(&part))));
        assert!(matches!(stale, Err(Error::Validation { .. })), "{stale:?}");
        let changed = rewrite(root, JujutsuRewrite::Split(split(tree(&full)))).unwrap();

        let first = open(root).revision("@-").unwrap();
        assert_eq!(changed.parts, [first.commit.sha]);
        assert_eq!((first.commit.summary.as_str(), first.change_id), ("With b", change_id));
        let status = open(root).status(&|| Ok(())).unwrap().status;
        let paths: Vec<_> = status.entries.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, ["c"]);
        assert_eq!(folder(root), ["a", "b", "c"]);
    }
}
