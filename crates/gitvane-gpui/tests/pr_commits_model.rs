use std::path::PathBuf;

use gitvane_gpui::model::{CommitRefusal, CommitRequest, PrCommits};
use shared_types::{CommitNode, DiffFileStatus, Signature};
use workspace_runtime::review_inventory::LocalReviewFile;

const HEAD: &str = "head";
const MOVED: &str = "moved";

fn commit(sha: &str, parent: &str) -> CommitNode {
    let signature = Signature {
        name: "a".to_owned(),
        email: "a@a".to_owned(),
        timestamp: 1,
        offset_minutes: 0,
    };
    CommitNode {
        sha: sha.to_owned(),
        parents: vec![parent.to_owned()],
        author: signature.clone(),
        committer: signature,
        summary: "summary".to_owned(),
        body: None,
    }
}

fn file(path: &str) -> LocalReviewFile {
    LocalReviewFile {
        path: path.to_owned(),
        previous_path: None,
        status: DiffFileStatus::Modified,
        additions: 1,
        deletions: 0,
    }
}

fn ask(commits: &mut PrCommits, index: usize) -> CommitRequest {
    let range = Some(("base".to_owned(), HEAD.to_owned()));
    commits.ask(index, Some(PathBuf::from("checkout")), range).expect("request").request
}

#[test]
fn a_commit_shows_its_own_files_until_all_changes_is_chosen() {
    let mut commits = PrCommits::default();
    commits.settle(HEAD, Some(vec![commit("one", "base"), commit("two", "one")]));
    let first = ask(&mut commits, 0);
    let second = ask(&mut commits, 1);
    assert_eq!((second.sha.as_str(), second.parent.as_str()), ("two", "one"));
    assert!(!commits.show(first, vec![file("stale.rs")]).expect("stale"));
    assert!(commits.show(second, vec![file("a.rs"), file("b.rs")]).expect("shown"));
    assert_eq!(commits.shown().map(|shown| shown.file_count()), Some(2));
    commits.show_all();
    assert!(commits.shown().is_none());
}

#[test]
fn a_moved_head_keeps_a_commit_that_is_still_listed_and_reports_one_that_is_gone() {
    let mut commits = PrCommits::default();
    commits.settle(HEAD, Some(vec![commit("one", "base")]));
    let request = ask(&mut commits, 0);
    assert!(commits.show(request, vec![file("a.rs")]).expect("shown"));
    assert!(!commits.settle(HEAD, None));
    assert_eq!(commits.listed().map(<[_]>::len), Some(1));
    assert!(!commits.settle(MOVED, None));
    assert!(commits.listed().is_none());
    assert!(commits.shown().is_some());
    assert!(!commits.settle(MOVED, Some(vec![commit("one", "base"), commit("two", "one")])));
    assert!(commits.shown().is_some());
    assert!(commits.settle(MOVED, Some(vec![commit("other", "base")])));
    commits.show_all();
    let request = ask(&mut commits, 0);
    assert!(!commits.settle(HEAD, None));
    assert!(commits.settle(HEAD, Some(vec![commit("one", "base")])));
    commits.abandon(&request);
    assert!(commits.idle());
}

#[test]
fn a_refused_commit_is_known_before_anything_is_switched() {
    let mut commits = PrCommits::default();
    let mut orphan = commit("root", "base");
    orphan.parents.clear();
    commits.settle(HEAD, Some(vec![commit("one", "base"), orphan]));
    let checkout = Some(PathBuf::from("checkout"));
    let range = Some(("base".to_owned(), HEAD.to_owned()));
    assert_eq!(commits.ask(0, None, range.clone()), Err(CommitRefusal::Unlinked));
    assert_eq!(commits.ask(0, checkout.clone(), None), Err(CommitRefusal::NoBase));
    assert_eq!(commits.ask(1, checkout, range), Err(CommitRefusal::NoParent));
    assert_eq!(commits.cursor(), None);
}

#[test]
fn the_cursor_and_the_neighbours_stop_at_the_ends_of_the_list() {
    let mut commits = PrCommits::default();
    commits.settle(HEAD, Some(vec![commit("one", "base"), commit("two", "one")]));
    assert_eq!(commits.neighbour(1), Some(0));
    assert_eq!(commits.neighbour(-1), Some(1));
    assert_eq!(commits.move_cursor(1), Some(0));
    assert_eq!(commits.move_cursor(1), Some(1));
    assert_eq!(commits.move_cursor(1), None);
    assert_eq!(commits.cursor(), Some(1));
}
