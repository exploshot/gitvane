use std::cell::Cell;
use std::collections::HashSet;

use git_engine::{
    CommitHistorySnapshot, cached_history_matches, capture_commit_history_snapshot,
    preserved_tip_history, stream_commit_history, stream_commit_history_from_cache,
};
use git2::{Oid, Repository, Signature, Time};
use shared_types::CommitNode;

fn commit(
    repo: &Repository,
    reference: &str,
    message: &str,
    timestamp: i64,
    parents: &[Oid],
) -> Oid {
    let tree = repo
        .find_tree(repo.treebuilder(None).expect("tree builder").write().expect("tree"))
        .expect("tree object");
    let signature = Signature::new("Author", "author@example.test", &Time::new(timestamp, 0))
        .expect("signature");
    let parents =
        parents.iter().map(|oid| repo.find_commit(*oid).expect("parent")).collect::<Vec<_>>();
    let borrowed = parents.iter().collect::<Vec<_>>();
    repo.commit(Some(reference), &signature, &signature, message, &tree, &borrowed).expect("commit")
}

fn snapshot(directory: &tempfile::TempDir) -> CommitHistorySnapshot {
    capture_commit_history_snapshot(directory.path().to_str().expect("path"), None, || Ok(()))
        .expect("snapshot")
}

fn full(snapshot: &CommitHistorySnapshot) -> Vec<CommitNode> {
    let mut nodes = Vec::new();
    let population = stream_commit_history(
        snapshot,
        32,
        || Ok(()),
        |_, batch| {
            nodes.extend_from_slice(batch);
            Ok(())
        },
    )
    .expect("full index");
    assert!(population > 0);
    assert_eq!(population as usize, nodes.len());
    nodes
}

fn incremental(
    snapshot: &CommitHistorySnapshot,
    cached: &[CommitNode],
) -> (Vec<CommitNode>, usize) {
    let indexed = cached.iter().map(|node| node.sha.as_str()).collect::<HashSet<_>>();
    assert!(!indexed.is_empty());
    let population = Cell::new(0);
    let members = Cell::new(0);
    let mut result = Vec::new();
    let total = stream_commit_history_from_cache(
        snapshot,
        cached,
        32,
        || Ok(()),
        |count| {
            population.set(count);
            Ok(())
        },
        |membership| {
            members.set(membership.len());
            Ok(())
        },
        |_, batch, _| {
            result.extend_from_slice(batch);
            Ok(())
        },
    )
    .expect("incremental index");
    assert!(members.get() > 0);
    assert_eq!(population.get(), total);
    assert_eq!(result.len(), total as usize);
    let expected = full(snapshot);
    assert_eq!(
        result.iter().map(|node| node.sha.as_str()).collect::<Vec<_>>(),
        expected.iter().map(|node| node.sha.as_str()).collect::<Vec<_>>()
    );
    let fresh = result.iter().filter(|node| !indexed.contains(node.sha.as_str())).count();
    (result, fresh)
}

fn fixture() -> (tempfile::TempDir, Repository, Oid, Oid) {
    let directory = tempfile::tempdir().expect("directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let root = commit(&repo, "refs/heads/main", "root", 100, &[]);
    let main = commit(&repo, "refs/heads/main", "main", 200, &[root]);
    repo.set_head("refs/heads/main").expect("head");
    (directory, repo, root, main)
}

fn tips(snapshot: &CommitHistorySnapshot) -> Vec<String> {
    let tips = snapshot
        .refs()
        .tips()
        .iter()
        .map(|tip| tip.target_oid().to_owned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    assert!(!tips.is_empty());
    tips
}

#[test]
fn one_new_commit_indexes_one_oid() {
    let (directory, repo, _, main) = fixture();
    let before_snapshot = snapshot(&directory);
    let before = full(&before_snapshot);
    commit(&repo, "refs/heads/main", "next", 300, &[main]);
    let after_snapshot = snapshot(&directory);
    assert!(
        !preserved_tip_history(&after_snapshot, &tips(&before_snapshot), &[]).expect("changed tip")
    );
    let (after, fresh) = incremental(&after_snapshot, &before);
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(fresh, 1);
}

#[test]
fn deleting_merged_branches_indexes_zero_oids() {
    const BRANCHES: usize = 7;
    let (directory, repo, root, _) = fixture();
    for index in 0..BRANCHES {
        repo.reference(&format!("refs/heads/merged-{index}"), root, false, "fixture")
            .expect("branch");
    }
    let before_snapshot = snapshot(&directory);
    let before = full(&before_snapshot);
    let members = before.iter().map(|node| node.sha.clone()).collect::<HashSet<_>>();
    assert_eq!(members.len(), before.len());
    for index in 0..BRANCHES {
        repo.find_reference(&format!("refs/heads/merged-{index}"))
            .expect("branch")
            .delete()
            .expect("delete branch");
    }
    let after_snapshot = snapshot(&directory);
    assert!(
        preserved_tip_history(&after_snapshot, &tips(&before_snapshot), &[])
            .expect("preserved tips")
    );
    assert!(cached_history_matches(&after_snapshot, &before, &members));
    let (after, fresh) = incremental(&after_snapshot, &before);
    assert_eq!(after.len(), before.len());
    assert_eq!(fresh, 0);
}

#[test]
fn deleting_unmerged_branch_keeps_immutable_records_without_new_indexing() {
    let (directory, repo, root, _) = fixture();
    commit(&repo, "refs/heads/abandoned", "abandoned", 250, &[root]);
    let before_snapshot = snapshot(&directory);
    let before = full(&before_snapshot);
    repo.find_reference("refs/heads/abandoned").expect("branch").delete().expect("delete branch");
    let after_snapshot = snapshot(&directory);
    assert!(
        !preserved_tip_history(&after_snapshot, &tips(&before_snapshot), &[])
            .expect("unreachable tip")
    );
    let (after, fresh) = incremental(&after_snapshot, &before);
    assert_eq!(before.len(), 3);
    assert_eq!(after.len(), 2);
    assert_eq!(fresh, 0);
}

#[test]
fn fetching_m_commits_indexes_m_oids() {
    const FETCHED: usize = 4;
    let (directory, repo, _, main) = fixture();
    let before = full(&snapshot(&directory));
    let mut parent = main;
    for index in 0..FETCHED {
        parent = commit(
            &repo,
            "refs/remotes/origin/topic",
            &format!("fetched-{index}"),
            300 + index as i64,
            &[parent],
        );
    }
    let (after, fresh) = incremental(&snapshot(&directory), &before);
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), before.len() + FETCHED);
    assert_eq!(fresh, FETCHED);
}

#[test]
fn rebasing_k_commits_indexes_only_the_new_side() {
    const REBASED: usize = 3;
    let (directory, repo, root, main) = fixture();
    let mut parent = root;
    for index in 0..REBASED {
        parent = commit(
            &repo,
            "refs/heads/topic",
            &format!("old-{index}"),
            300 + index as i64,
            &[parent],
        );
    }
    let before = full(&snapshot(&directory));
    repo.reference("refs/heads/topic", main, true, "rebase").expect("reset topic for rebase");
    let mut rewritten_parent = main;
    for index in 0..REBASED {
        rewritten_parent = commit(
            &repo,
            "refs/heads/topic",
            &format!("new-{index}"),
            400 + index as i64,
            &[rewritten_parent],
        );
    }
    let (after, fresh) = incremental(&snapshot(&directory), &before);
    assert_eq!(before.len(), REBASED + 2);
    assert_eq!(after.len(), before.len());
    assert_eq!(fresh, REBASED);
}
