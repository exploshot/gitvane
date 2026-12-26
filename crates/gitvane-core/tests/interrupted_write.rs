use gitvane_core::interrupted_write::{InterruptedWrite, Settlement};
use shared_types::{BranchRef, CommitNode, RefKind, Signature};

fn branch(kind: RefKind, full_name: &str, name: &str, target: &str) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: full_name.to_owned(),
        kind,
        remote_name: None,
        target_sha: target.to_owned(),
        is_head: false,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}

fn commit(sha: &str, parent: &str, summary: &str) -> CommitNode {
    let signature = Signature {
        name: "A".to_owned(),
        email: "a@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    CommitNode {
        sha: sha.to_owned(),
        parents: vec![parent.to_owned()],
        author: signature.clone(),
        committer: signature,
        summary: summary.to_owned(),
        body: None,
    }
}

fn local(target: &str) -> BranchRef {
    branch(RefKind::LocalBranch, "refs/heads/main", "main", target)
}

#[test]
fn an_interrupted_commit_and_push_are_told_apart_by_reading() {
    let before = [local("old")];
    let written = InterruptedWrite::commit(&before, Some("main"), false, "Add it").unwrap();
    let landed = commit("new", "old", "Add it");
    let other = commit("new", "old", "Something else");
    assert_eq!(written.settle(&before, |_| None), Some(Settlement::Missing));
    assert_eq!(written.settle(&[local("new")], |_| None), None);
    assert_eq!(written.settle(&[local("new")], |_| Some(&landed)), Some(Settlement::Arrived));
    assert_eq!(written.settle(&[local("new")], |_| Some(&other)), Some(Settlement::Unclear));

    let pushed =
        InterruptedWrite::push(&before, Some("main"), "origin", "refs/heads/main").unwrap();
    let tracking =
        |target| branch(RefKind::RemoteBranch, "refs/remotes/origin/main", "origin/main", target);
    assert_eq!(pushed.settle(&[tracking("old")], |_| None), Some(Settlement::Arrived));
    assert_eq!(pushed.settle(&[tracking("older")], |_| None), Some(Settlement::Missing));
}
