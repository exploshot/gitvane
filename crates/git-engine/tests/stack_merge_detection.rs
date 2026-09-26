use crate::common;

use common::{scratch_repo_path, test_signature};
use git2::{Commit, Oid, Repository, Signature, Tree};
use git_engine::{
    reparent_onto_merged_upstream, StackMergeDetector, STACK_MERGE_DETECTION_MAX_COMMITS,
};
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackEdge, StackMergeDetection, StackMergeKind, StackMergePatchPairing, StackMergeProviderHint,
};

const FILE_MODE: i32 = 0o100644;
const WALK_BOUND: usize = 500;
const MISSING_COMMIT_OID: &str = "1234567890abcdef1234567890abcdef12345678";
const UPPERCASE_OID_SUFFIX: &str = "abcdef";
const EMPTY_OID: &str = "";
const CHILD_BRANCH: &str = "stack/child";
const PARENT_BRANCH: &str = "stack/parent";
const REPARENTED_BRANCH: &str = "stack/reparented-upstream";
const UPSTREAM_BRANCH: &str = "stack/upstream";
const MERGED_UPSTREAM_BRANCH: &str = "stack/upstream-merged";
const MISSING_BRANCH: &str = "stack/missing";
const OTHER_AUTHOR_NAME: &str = "Other Contributor";
const OTHER_AUTHOR_EMAIL: &str = "other@example.test";

struct ScratchRepo {
    repo: Repository,
    path: std::path::PathBuf,
}

impl Drop for ScratchRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn init_repo(name: &str) -> ScratchRepo {
    let path = scratch_repo_path(name);
    std::fs::create_dir_all(&path).unwrap();
    let repo = Repository::init(&path).unwrap();
    ScratchRepo { repo, path }
}

fn detector(scratch: &ScratchRepo) -> StackMergeDetector {
    StackMergeDetector::open(scratch.path.to_str().unwrap(), WALK_BOUND).unwrap()
}

fn detector_with_bound(scratch: &ScratchRepo, max_walk_commits: usize) -> StackMergeDetector {
    StackMergeDetector::open(scratch.path.to_str().unwrap(), max_walk_commits).unwrap()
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

fn empty_commit(repo: &Repository, parent: Oid, message: &str) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let tree = parent_commit.tree().unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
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

fn squash_commit(repo: &Repository, parent: Oid, message: &str, files: &[(&str, &str)]) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let mut builder = repo.treebuilder(Some(&parent_commit.tree().unwrap())).unwrap();
    for (path, content) in files {
        let blob = repo.blob(content.as_bytes()).unwrap();
        builder.insert(*path, blob, FILE_MODE).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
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
fn a_deleted_parent_that_never_merged_refuses_apart_from_an_unverifiable_tip() {
    let scratch = init_repo("reparent-deleted-unmerged-parent");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let parent_tip = add_file_commit(repo, fork, "parent work", "parent.txt", "P");
    let upstream_tip = add_file_commit(repo, fork, "upstream work", "upstream.txt", "U");
    repo.branch(UPSTREAM_BRANCH, &repo.find_commit(upstream_tip).unwrap(), false).unwrap();

    let gate = detector(&scratch);
    let unmerged = gate
        .verified_reparent_detection(
            &gone_parent_edge(),
            UPSTREAM_BRANCH,
            &parent_tip.to_string(),
            &merged_detection(),
        )
        .expect_err("a deleted parent whose work is not upstream must refuse");
    assert!(matches!(
        unmerged,
        Error::Stack { reason: StackRejection::ReparentParentBranchGoneUnmerged { .. } }
    ));

    let uppercase_tip = MISSING_COMMIT_OID.to_uppercase();
    let unverifiable_tips = [MISSING_COMMIT_OID, EMPTY_OID, uppercase_tip.as_str()];
    let refusals: Vec<Error> = unverifiable_tips
        .iter()
        .map(|tip| {
            gate.verified_reparent_detection(
                &gone_parent_edge(),
                UPSTREAM_BRANCH,
                tip,
                &merged_detection(),
            )
            .expect_err("a recorded tip this repository cannot read must refuse")
        })
        .collect();
    assert_eq!(refusals.len(), unverifiable_tips.len());
    for refusal in &refusals {
        assert!(
            matches!(
                refusal,
                Error::Stack {
                    reason: StackRejection::ReparentRecordedParentTipUnverifiable { .. }
                }
            ),
            "{refusal:?}"
        );
    }
}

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
fn rebase_merge_tolerates_a_dropped_empty_commit() {
    let scratch = init_repo("rebase-dropped-empty");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p_empty = empty_commit(repo, p1, "empty note, no content change");
    let p2 = add_file_commit(repo, p_empty, "add b", "b.txt", "B");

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
            assert_eq!(
                matched.len(),
                2,
                "the empty commit must be skipped, not counted: {matched:?}"
            );
            assert_eq!(oid_of(&matched, 0), p1.to_string());
            assert_eq!(oid_of(&matched, 1), p2.to_string());
        }
        other => {
            panic!("expected Merged(Rebase) tolerating the dropped empty commit, got {other:?}")
        }
    }
}

#[test]
fn rebase_detection_tolerates_a_trailing_unrelated_upstream_commit() {
    let scratch = init_repo("rebase-trailing-upstream");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let trunk1 = add_file_commit(repo, fork, "trunk unrelated", "trunk.txt", "T");
    let up1 = add_file_commit(repo, trunk1, "add a", "a.txt", "A");
    let up2 = add_file_commit(repo, up1, "add b", "b.txt", "B");
    let up3 = add_file_commit(repo, up2, "revert something unrelated", "revert.txt", "R");

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &up3.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::Rebase);
            assert_eq!(
                matched.len(),
                2,
                "a trailing upstream commit must not block a match: {matched:?}"
            );
            assert_eq!(oid_of(&matched, 0), p1.to_string());
            assert_eq!(oid_of(&matched, 1), p2.to_string());
        }
        other => {
            panic!("expected Merged(Rebase) despite a trailing upstream commit, got {other:?}")
        }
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
fn squash_survives_a_trunk_edit_near_the_branch_hunk() {
    let scratch = init_repo("squash-near-context");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "a\nb\nc\nd\ne\n");
    let p1 = add_file_commit(repo, fork, "change c", "base.txt", "a\nb\nc-branch\nd\ne\n");

    let trunk1 = add_file_commit(repo, fork, "change a", "base.txt", "a-trunk\nb\nc\nd\ne\n");
    let squash = squash_commit(
        repo,
        trunk1,
        "Squash merge PR #2",
        &[("base.txt", "a-trunk\nb\nc-branch\nd\ne\n")],
    );

    let outcome = detector(&scratch)
        .detect(
            &p1.to_string(),
            &fork.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::Squash);
            assert_eq!(matched.len(), 1);
            assert_eq!(oid_of(&matched, 0), p1.to_string());
            assert_eq!(matched[0].upstream_commit_oid, squash.to_string());
        }
        other => panic!(
            "a nearby non-overlapping trunk edit must not defeat tree-equivalence squash detection, got {other:?}"
        ),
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
fn squash_after_update_branch_merges_trunk_into_the_pr_head() {
    let scratch = init_repo("squash-after-update-branch");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");

    let trunk1 = add_file_commit(repo, fork, "trunk advance", "t.txt", "T");
    let updated_head = merge_commit_with_files(
        repo,
        p1,
        trunk1,
        "Merge branch trunk into feature",
        &[("t.txt", "T")],
    );
    let squash = squash_commit(repo, trunk1, "Squash merge PR #3", &[("a.txt", "A")]);

    let outcome = detector(&scratch)
        .detect(
            &updated_head.to_string(),
            &fork.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::Merged { merge_kind, matched } => {
            assert_eq!(merge_kind, StackMergeKind::Squash);
            assert_eq!(matched.len(), 1);
            assert_eq!(oid_of(&matched, 0), updated_head.to_string());
            assert_eq!(matched[0].upstream_commit_oid, squash.to_string());
        }
        other => panic!(
            "a squash of a PR head that has absorbed trunk via 'Update branch' must still be detected, got {other:?}"
        ),
    }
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
fn changelog_only_unrelated_commit_is_not_falsely_squash_matched() {
    let scratch = init_repo("squash-path-only-guard");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 =
        add_file_commit(repo, fork, "note in changelog", "CHANGELOG.md", "release notes for v1");

    let unrelated =
        add_file_commit(repo, fork, "fix typo in changelog", "CHANGELOG.md", "typo fix");

    let outcome = detector(&scratch)
        .detect(
            &p1.to_string(),
            &fork.to_string(),
            &unrelated.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "matching paths alone must not be enough to pair an unrelated squash candidate"
    );
}

#[test]
fn partially_landed_rebase_reports_the_unmatched_commit() {
    let scratch = init_repo("rebase-partial");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let trunk1 = add_file_commit(repo, fork, "trunk unrelated", "trunk.txt", "T");
    let up1 = add_file_commit(repo, trunk1, "add a", "a.txt", "A");

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &up1.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    match outcome {
        StackMergeDetection::PartiallyMerged { merge_kind, matched, unmatched_branch_commits } => {
            assert_eq!(merge_kind, StackMergeKind::Rebase);
            assert_eq!(matched.len(), 1);
            assert_eq!(oid_of(&matched, 0), p1.to_string());
            assert_eq!(unmatched_branch_commits, vec![p2.to_string()]);
        }
        other => panic!("expected PartiallyMerged(Rebase), got {other:?}"),
    }
}

#[test]
fn unrelated_branch_is_not_merged() {
    let scratch = init_repo("unrelated-branch");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");

    let outcome = detector(&scratch)
        .detect(
            &p2.to_string(),
            &fork.to_string(),
            &fork.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(outcome, StackMergeDetection::NotMerged);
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
fn identical_patch_from_an_unrelated_pr_is_not_falsely_attributed() {
    let scratch = init_repo("false-positive-guard");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add dup content", "x.txt", "dup");
    let p2 = add_file_commit(repo, p1, "add y2", "y.txt", "Y2");

    let unrelated = add_file_commit(repo, fork, "independent identical patch", "x.txt", "dup");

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
        "an unrelated commit with matching patch-id but a different message must not be matched"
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
fn provider_hint_of_rebase_skips_squash_and_still_verifies_locally() {
    let scratch = init_repo("provider-hint-skips-squash");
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
            StackMergeProviderHint::Rebase,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "a Rebase hint must skip the squash check rather than mislabel it: {outcome:?}"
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
fn empty_branch_is_not_merged_without_panicking() {
    let scratch = init_repo("empty-branch");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");

    let outcome = detector(&scratch)
        .detect(
            &fork.to_string(),
            &fork.to_string(),
            &fork.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();

    assert_eq!(
        outcome,
        StackMergeDetection::NotMerged,
        "a branch with zero commits past fork has nothing pending, so it must never report Merged"
    );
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

#[test]
fn missing_commit_oid_is_a_typed_error_not_a_panic() {
    let scratch = init_repo("missing-ref");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let tip = add_file_commit(repo, fork, "add a", "a.txt", "A");

    let result = detector(&scratch).detect(
        &tip.to_string(),
        &fork.to_string(),
        MISSING_COMMIT_OID,
        StackMergeProviderHint::Unknown,
    );

    match result {
        Err(Error::Git { operation, .. }) => assert_eq!(operation, "stack_merge_detection"),
        other => panic!("expected a typed Error::Git for a missing commit, got {other:?}"),
    }
}

#[test]
fn malformed_oid_is_a_typed_validation_error() {
    let scratch = init_repo("malformed-oid");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let tip = add_file_commit(repo, fork, "add a", "a.txt", "A");

    let non_canonical = format!("{}{UPPERCASE_OID_SUFFIX}", &tip.to_string()[..34]).to_uppercase();
    let result = detector(&scratch).detect(
        &non_canonical,
        &fork.to_string(),
        &tip.to_string(),
        StackMergeProviderHint::Unknown,
    );
    assert!(matches!(result, Err(Error::Validation { .. })));

    let empty_result = detector(&scratch).detect(
        EMPTY_OID,
        &fork.to_string(),
        &tip.to_string(),
        StackMergeProviderHint::Unknown,
    );
    assert!(matches!(empty_result, Err(Error::Validation { .. })));
}

#[test]
fn fork_not_ancestor_of_parent_tip_is_a_typed_error() {
    let scratch = init_repo("stale-fork");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let unrelated_root = root_commit(repo, "other.txt", "other");
    let tip = add_file_commit(repo, unrelated_root, "add a", "a.txt", "A");

    let result = detector(&scratch).detect(
        &tip.to_string(),
        &fork.to_string(),
        &fork.to_string(),
        StackMergeProviderHint::Unknown,
    );

    match result {
        Err(Error::Stack { reason: StackRejection::ForkNotAncestorOfParentTip { .. } }) => {}
        other => panic!("expected ForkNotAncestorOfParentTip, got {other:?}"),
    }
}

#[test]
fn open_rejects_a_walk_bound_outside_the_supported_range() {
    let scratch = init_repo("walk-bound");
    let result = StackMergeDetector::open(scratch.path.to_str().unwrap(), 0);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn open_rejects_a_walk_bound_above_the_supported_range() {
    let scratch = init_repo("walk-bound-upper");
    let result = StackMergeDetector::open(
        scratch.path.to_str().unwrap(),
        STACK_MERGE_DETECTION_MAX_COMMITS + 1,
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn walk_bound_exceeded_during_the_actual_walk_is_a_typed_error() {
    let scratch = init_repo("walk-bound-exceeded");
    let repo = &scratch.repo;
    let fork = root_commit(repo, "base.txt", "base");
    let p1 = add_file_commit(repo, fork, "add a", "a.txt", "A");
    let p2 = add_file_commit(repo, p1, "add b", "b.txt", "B");
    let p3 = add_file_commit(repo, p2, "add c", "c.txt", "C");

    let result = detector_with_bound(&scratch, 2).detect(
        &p3.to_string(),
        &fork.to_string(),
        &fork.to_string(),
        StackMergeProviderHint::Unknown,
    );

    match result {
        Err(Error::Stack { reason: StackRejection::AncestryWalkBoundExceeded { .. } }) => {}
        other => panic!("expected AncestryWalkBoundExceeded, got {other:?}"),
    }
}

#[test]
fn reparent_onto_merged_upstream_rewrites_only_the_parent_branch() {
    let edge = merged_edge();
    let detection = merged_detection();

    let reparented = reparent_onto_merged_upstream(&edge, REPARENTED_BRANCH, &detection).unwrap();

    assert_eq!(reparented.child_branch, edge.child_branch);
    assert_eq!(reparented.fork_oid, edge.fork_oid);
    assert_eq!(reparented.primary, edge.primary);
    assert_eq!(reparented.parent_branch, REPARENTED_BRANCH);
    assert_ne!(reparented.parent_branch, edge.parent_branch);
}

#[test]
fn reparent_onto_merged_upstream_rejects_a_self_loop() {
    let edge = merged_edge();
    let detection = merged_detection();

    let result = reparent_onto_merged_upstream(&edge, CHILD_BRANCH, &detection);

    match result {
        Err(Error::Stack { reason: StackRejection::ReparentSelfLoop { .. } }) => {}
        other => panic!("expected ReparentSelfLoop, got {other:?}"),
    }
}

#[test]
fn reparent_onto_merged_upstream_rejects_an_empty_target_branch() {
    let edge = merged_edge();
    let detection = merged_detection();

    let result = reparent_onto_merged_upstream(&edge, "", &detection);

    match result {
        Err(Error::Stack { reason: StackRejection::ReparentTargetBranchEmpty { .. } }) => {}
        other => panic!("expected ReparentTargetBranchEmpty, got {other:?}"),
    }
}

#[test]
fn reparent_onto_merged_upstream_rejects_a_non_merged_detection() {
    let edge = merged_edge();
    let not_merged = StackMergeDetection::NotMerged;

    let result = reparent_onto_merged_upstream(&edge, REPARENTED_BRANCH, &not_merged);

    match result {
        Err(Error::Stack { reason: StackRejection::ReparentRequiresMergedDetection { .. } }) => {}
        other => panic!("expected ReparentRequiresMergedDetection, got {other:?}"),
    }
}
