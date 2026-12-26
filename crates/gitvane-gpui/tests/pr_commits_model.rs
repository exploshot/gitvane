use gitvane_gpui::model::PrCommits;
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

#[test]
fn a_commit_shows_its_own_files_until_all_changes_is_chosen() {
    let mut commits = PrCommits::default();
    commits.settle(HEAD, Some(vec![commit("one", "base"), commit("two", "one")]));
    let first = commits.ask(0).expect("first");
    let second = commits.ask(1).expect("second");
    assert_eq!((second.sha.as_str(), second.parent.as_str()), ("two", "one"));
    assert!(!commits.show(first, vec![file("stale.rs")]).expect("stale"));
    assert!(commits.show(second, vec![file("a.rs"), file("b.rs")]).expect("shown"));
    assert_eq!(commits.shown().map(|shown| shown.file_count()), Some(2));
    commits.show_all();
    assert!(commits.shown().is_none());
}

#[test]
fn a_force_push_drops_the_list_and_the_shown_commit() {
    let mut commits = PrCommits::default();
    commits.settle(HEAD, Some(vec![commit("one", "base")]));
    let request = commits.ask(0).expect("request");
    assert!(commits.show(request, vec![file("a.rs")]).expect("shown"));
    commits.settle(HEAD, None);
    assert_eq!(commits.listed().map(<[_]>::len), Some(1));
    commits.settle(MOVED, None);
    assert!(commits.listed().is_none());
    assert!(commits.shown().is_none());
}
