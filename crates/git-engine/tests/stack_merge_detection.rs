use crate::common;

use common::{ScratchRepo, commit_with_files as squash_commit, init_repo, test_signature};
use git_engine::{StackMergeDetector, reparent_onto_merged_upstream};
use git2::{Commit, Oid, Repository, Signature, Tree};
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackEdge, StackMergeDetection, StackMergeKind, StackMergePatchPairing, StackMergeProviderHint,
};

const FILE_MODE: i32 = 0o100644;
const WALK_BOUND: usize = 500;
const MISSING_COMMIT_OID: &str = "1234567890abcdef1234567890abcdef12345678";
const CHILD_BRANCH: &str = "stack/child";
const PARENT_BRANCH: &str = "stack/parent";
const UPSTREAM_BRANCH: &str = "stack/upstream";
const MERGED_UPSTREAM_BRANCH: &str = "stack/upstream-merged";
const MISSING_BRANCH: &str = "stack/missing";
const OTHER_AUTHOR_NAME: &str = "Other Contributor";
const OTHER_AUTHOR_EMAIL: &str = "other@example.test";

fn detector(scratch: &ScratchRepo) -> StackMergeDetector {
    StackMergeDetector::open(scratch.path.to_str().unwrap(), WALK_BOUND).unwrap()
}

fn root_commit(repo: &Repository, path: &str, content: &str) -> Oid {
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, "root", &tree, &[]).unwrap()
}

fn add_file_commit(
    repo: &Repository,
    parent: Oid,
    message: &str,
    path: &str,
    content: &str,
) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(Some(&parent_commit.tree().unwrap())).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
}

fn add_file_commit_authored_by(
    repo: &Repository,
    parent: Oid,
    message: &str,
    path: &str,
    content: &str,
    author_name: &str,
    author_email: &str,
) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(Some(&parent_commit.tree().unwrap())).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let author = Signature::now(author_name, author_email).unwrap();
    let committer = test_signature();
    repo.commit(None, &author, &committer, message, &tree, &[&parent_commit]).unwrap()
}

fn merge_commit(repo: &Repository, first_parent: Oid, second_parent: Oid, message: &str) -> Oid {
    let first: Commit<'_> = repo.find_commit(first_parent).unwrap();
    let second: Commit<'_> = repo.find_commit(second_parent).unwrap();
    let tree: Tree<'_> = second.tree().unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&first, &second]).unwrap()
}

fn merge_commit_with_files(
    repo: &Repository,
    first_parent: Oid,
    second_parent: Oid,
    message: &str,
    files: &[(&str, &str)],
) -> Oid {
    let first: Commit<'_> = repo.find_commit(first_parent).unwrap();
    let second: Commit<'_> = repo.find_commit(second_parent).unwrap();
    let mut builder = repo.treebuilder(Some(&first.tree().unwrap())).unwrap();
    for (path, content) in files {
        let blob = repo.blob(content.as_bytes()).unwrap();
        builder.insert(*path, blob, FILE_MODE).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&first, &second]).unwrap()
}

fn oid_of(matched: &[StackMergePatchPairing], index: usize) -> &str {
    matched
        .get(index)
        .unwrap_or_else(|| panic!("matched pairing at index {index} must be present"))
        .branch_commit_oid
        .as_str()
}

fn merged_edge() -> StackEdge {
    StackEdge {
        child_branch: CHILD_BRANCH.to_string(),
        parent_branch: PARENT_BRANCH.to_string(),
        fork_oid: MISSING_COMMIT_OID.to_string(),
        primary: true,
    }
}

fn merged_detection() -> StackMergeDetection {
    StackMergeDetection::Merged { merge_kind: StackMergeKind::Rebase, matched: Vec::new() }
}

fn gone_parent_edge() -> StackEdge {
    StackEdge { parent_branch: MISSING_BRANCH.to_string(), ..merged_edge() }
}

fn merge_commit_detection() -> StackMergeDetection {
    StackMergeDetection::Merged { merge_kind: StackMergeKind::MergeCommit, matched: Vec::new() }
}

// see NGG-428: the reparent gate must read the refs, so a caller's Merged
// claim over an unmerged repository refuses instead of rewriting the edge.
#[test]
fn verified_reparent_detection_reads_the_refs_and_refuses_a_forged_claim() {
    let scratch = init_repo("reparent-detection");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let parent_tip = add_file_commit(repo, fork, "parent work", "parent.txt", "P");
    repo.branch(PARENT_BRANCH, &repo.find_commit(parent_tip).unwrap(), false).unwrap();
    repo.branch(UPSTREAM_BRANCH, &repo.find_commit(fork).unwrap(), false).unwrap();
    let recorded_tip = parent_tip.to_string();

    let unmerged = detector(&scratch);
    assert_eq!(
        unmerged
            .verified_reparent_detection(
                &merged_edge(),
                UPSTREAM_BRANCH,
                &recorded_tip,
                &StackMergeDetection::NotMerged,
            )
            .unwrap(),
        StackMergeDetection::NotMerged
    );
    let forged = unmerged
        .verified_reparent_detection(
            &merged_edge(),
            UPSTREAM_BRANCH,
            &recorded_tip,
            &merged_detection(),
        )
        .expect_err("a Merged claim over an unmerged repository must refuse");
    assert!(matches!(
        forged,
        Error::Stack { reason: StackRejection::ReparentDetectionMismatch { .. } }
    ));

    let live_ref_wins = unmerged
        .verified_reparent_detection(
            &merged_edge(),
            UPSTREAM_BRANCH,
            MISSING_COMMIT_OID,
            &StackMergeDetection::NotMerged,
        )
        .expect("a live parent ref must outrank the recorded tip");
    assert_eq!(live_ref_wins, StackMergeDetection::NotMerged);

    let merge = merge_commit(repo, fork, parent_tip, "Merge parent");
    repo.branch(MERGED_UPSTREAM_BRANCH, &repo.find_commit(merge).unwrap(), false).unwrap();
    let merged = detector(&scratch)
        .verified_reparent_detection(
            &merged_edge(),
            MERGED_UPSTREAM_BRANCH,
            &recorded_tip,
            &merged_detection(),
        )
        .unwrap();
    assert_eq!(merged, merge_commit_detection());
}

// see NGG-428: deleting the parent branch once its merge landed is the default
// on GitHub and GitLab, so the gate reparents on the recorded tip it can still
// see rather than refusing on the missing ref.
#[test]
fn a_parent_branch_deleted_after_its_merge_reparents_on_its_recorded_tip() {
    let scratch = init_repo("reparent-deleted-merged-parent");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let parent_tip = add_file_commit(repo, fork, "parent work", "parent.txt", "P");
    let merge = merge_commit(repo, fork, parent_tip, "Merge parent");
    repo.branch(MERGED_UPSTREAM_BRANCH, &repo.find_commit(merge).unwrap(), false).unwrap();

    let detected = detector(&scratch)
        .verified_reparent_detection(
            &gone_parent_edge(),
            MERGED_UPSTREAM_BRANCH,
            &parent_tip.to_string(),
            &merged_detection(),
        )
        .expect("a parent deleted after its merge must reparent");
    assert_eq!(detected, merge_commit_detection());
    let reparented =
        reparent_onto_merged_upstream(&gone_parent_edge(), MERGED_UPSTREAM_BRANCH, &detected)
            .unwrap();
    assert_eq!(reparented.parent_branch, MERGED_UPSTREAM_BRANCH);
    assert_eq!(reparented.child_branch, CHILD_BRANCH);
}

// see NGG-428: a gone parent whose work never reached the upstream branch is
// the real refusal, and it is not the same answer as an unreadable tip.
#[test]
fn true_merge_commit_is_detected_by_ancestry() {
    let scratch = init_repo("merge-commit");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let feature = add_file_commit(repo, fork, "feature work", "feature.txt", "feature v1");
    let merge = merge_commit(repo, fork, feature, "Merge branch 'feature'");

    let outcome = detector(&scratch)
        .detect(
            &feature.to_string(),
            &fork.to_string(),
            &merge.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::MergeCommit);
            assert!(matched.is_empty());
        }
        other => panic!("expected Merged(MergeCommit), got {other:?}"),
    }
}

#[test]
fn rebase_merge_is_detected_across_two_commits() {
    let scratch = init_repo("rebase-merge");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let trunk1 = add_file_commit(repo, fork, "trunk unrelated", "trunk.txt", "T");
    let up1 = add_file_commit(repo, trunk1, "add a", "a.txt", "A");
    let up2 = add_file_commit(repo, up1, "add b", "b.txt", "B");

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &up2.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::Rebase);
            assert_eq!(matched.len(), 2, "both branch commits must be matched: {matched:?}");
            assert_eq!(oid_of(&matched, 0), p1.to_string());
            assert_eq!(matched[0].upstream_commit_oid, up1.to_string());
            assert_eq!(oid_of(&matched, 1), p2.to_string());
            assert_eq!(matched[1].upstream_commit_oid, up2.to_string());
        }
        other => panic!("expected Merged(Rebase), got {other:?}"),
    }
}

#[test]
fn squash_merge_is_detected_onto_an_advanced_trunk() {
    let scratch = init_repo("squash-merge");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let trunk1 = add_file_commit(repo, fork, "unrelated trunk advance", "unrelated.txt", "U");
    let squash =
        squash_commit(repo, trunk1, "Squash merge PR #1", &[("a.txt", "A"), ("b.txt", "B")]);

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::Squash);
            assert_eq!(matched.len(), 1, "squash reports one branch-tip pairing: {matched:?}");
            assert_eq!(oid_of(&matched, 0), p2.to_string());
            assert_eq!(matched[0].upstream_commit_oid, squash.to_string());
        }
        other => panic!("expected Merged(Squash), got {other:?}"),
    }
}

#[test]
fn squash_declines_when_a_trunk_edit_touches_the_branch_hunk() {
    let scratch = init_repo("squash-touching-context");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "a\nb\nc\nd\ne\n");
    let p1 = add_file_commit(repo, fork, "change c", "base.txt", "a\nb\nc-branch\nd\ne\n");

    let trunk1 =
        add_file_commit(repo, fork, "change b touching", "base.txt", "a\nb-trunk\nc\nd\ne\n");
    let squash = squash_commit(
        repo,
        trunk1,
        "Squash merge PR #4",
        &[("base.txt", "a\nb-trunk\nc-branch\nd\ne\n")],
    );

    let outcome = detector(&scratch)
        .detect(
            &p1.to_string(),
            &fork.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "a trunk edit touching the branch hunk conflicts under git's own merge, so detection must decline rather than guess: {outcome:?}"
    );
}

#[test]
fn amended_squash_is_reported_as_partially_merged() {
    let scratch = init_repo("squash-amended");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let trunk1 = add_file_commit(repo, fork, "unrelated trunk advance", "unrelated.txt", "U");
    let squash = squash_commit(
        repo,
        trunk1,
        "Squash merge PR #1 (amended)\n\n* add a\n* add b",
        &[("a.txt", "A-amended-on-merge"), ("b.txt", "B")],
    );

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::PartiallyMerged { merge_kind, matched, unmatched_branch_commits } => {
            assert_eq!(merge_kind, StackMergeKind::Squash);
            assert_eq!(matched.len(), 1, "same file-shape squash still pairs the branch tip");
            assert_eq!(oid_of(&matched, 0), p2.to_string());
            assert_eq!(matched[0].upstream_commit_oid, squash.to_string());
            assert_eq!(
                unmatched_branch_commits,
                vec![p1.to_string()],
                "the branch tip is already represented in matched, so it must not double as unmatched: {unmatched_branch_commits:?}"
            );
        }
        other => panic!("expected PartiallyMerged(Squash), got {other:?}"),
    }
}

#[test]
fn merge_commit_inside_branch_does_not_leak_trunk_commits_into_match() {
    let scratch = init_repo("merge-commit-inside-branch");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add p1-only", "p1-only.txt", "P1");
    let trunk1 = add_file_commit(repo, fork, "trunk change", "trunk-only.txt", "T");
    let merged_in = merge_commit_with_files(
        repo,
        p1,
        trunk1,
        "Merge trunk into feature",
        &[("trunk-only.txt", "T")],
    );

    let outcome = detector(&scratch)
        .detect(
            &merged_in.to_string(),
            &fork.to_string(),
            &trunk1.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "a merge commit pulling trunk into the branch must not make the branch appear merged: {outcome:?}"
    );
}

#[test]
fn identical_patch_and_message_from_a_different_author_is_not_falsely_attributed() {
    let scratch = init_repo("false-positive-guard-author");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "Bump serde", "Cargo.toml", "serde = 2");
    let p2 = add_file_commit(repo, p1, "add feature", "feature.txt", "feature v1");

    let unrelated = add_file_commit_authored_by(
        repo,
        fork,
        "Bump serde",
        "Cargo.toml",
        "serde = 2",
        OTHER_AUTHOR_NAME,
        OTHER_AUTHOR_EMAIL,
    );

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &unrelated.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "identical patch and message from a different author must not be matched: {outcome:?}"
    );
}

#[test]
fn provider_hint_never_forces_a_merged_result_without_local_verification() {
    let scratch = init_repo("provider-hint-untrusted");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    for hint in [
        StackMergeProviderHint::Squash,
        StackMergeProviderHint::MergeCommit,
        StackMergeProviderHint::Rebase,
    ] {
        let outcome = detector(&scratch)
            .detect(&p2.to_string(), &fork.to_string(), &fork.to_string(), hint)
            .unwrap();
        assert_eq!(
            outcome,
            StackMergeDetection::NotMerged,
            "a claimed hint of {hint:?} must never fabricate a Merged result: {outcome:?}"
        );
    }
}

#[test]
fn fresh_stack_layer_is_not_merged_even_when_fork_is_on_an_advanced_trunk() {
    let scratch = init_repo("empty-branch-advanced-trunk");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let trunk1 = add_file_commit(repo, fork, "trunk advance", "t.txt", "T");

    let outcome = detector(&scratch)
        .detect(
            &fork.to_string(),
            &fork.to_string(),
            &trunk1.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "a freshly created layer must be NotMerged regardless of how far trunk has advanced"
    );
}
