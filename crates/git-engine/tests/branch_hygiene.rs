use crate::common;

use std::collections::BTreeSet;

use common::{scratch_repo_path, test_signature};
use git_engine::{BranchHygieneLimits, branch_divergences, branch_tip_activity};
use git2::{Oid, Repository, build::CheckoutBuilder};
use shared_errors::{BranchHygieneRejection, Error, StackRejection};
use shared_types::{
    BranchContentEquivalence, BranchContentVerdict, BranchHygieneEntry, BranchHygieneReport,
    BranchHygieneVerdict, BranchTipUnresolvedCause, BranchUnclassifiedReason,
    BranchWorktreeCleanliness,
};

const FILE_MODE: i32 = 0o100644;
const MAX_BRANCHES: usize = 64;
const MAX_WORKTREES: usize = 8;
const MAX_WALK_COMMITS: usize = 64;
const BASE_BRANCH: &str = "main";
const BASE_REF_NAME: &str = "refs/heads/main";
const BASE_FILE: &str = "base.txt";
const BASE_CONTENT: &str = "base\n";
const FEATURE_FILE: &str = "feature.txt";
const FEATURE_CONTENT: &str = "feature\n";
const RIVAL_CONTENT: &str = "rival\n";
const FOLLOWUP_FILE: &str = "feature_fix.txt";
const FOLLOWUP_CONTENT: &str = "fix\n";
const SECOND_FEATURE_FILE: &str = "feature_two.txt";
const SECOND_FEATURE_CONTENT: &str = "feature two\n";
const OTHER_FILE: &str = "other.txt";
const OTHER_CONTENT: &str = "other\n";
const UNIQUE_FILE: &str = "unique.txt";
const UNIQUE_CONTENT: &str = "unique\n";
const DIRTY_CONTENT: &str = "locally edited\n";
const LANDED_BRANCH: &str = "wip/landed";
const SUPERSEDED_BRANCH: &str = "wip/superseded";
const DIVERGED_BRANCH: &str = "wip/diverged";
const UNCLASSIFIED_BRANCH: &str = "wip/unclassified";
const BOUNDED_BRANCH: &str = "wip/bounded";
const LINKED_BRANCH: &str = "wip/linked";
const FRESH_BRANCH: &str = "wip/fresh";
const LINKED_WORKTREE_NAME: &str = "linked";
const SYMBOLIC_BRANCH_REF: &str = "refs/heads/wip/symbolic";
const SYMBOLIC_BRANCH_NAME: &str = "wip/symbolic";
const PACKED_REFS_FILE: &str = "packed-refs";
const PACKED_REFS_HEADER: &str = "# pack-refs with: peeled fully-peeled sorted \n";
const NON_UTF8_REF_BYTE: u8 = 0xff;
const EXPECTED_VERDICT_BRANCHES: usize = 6;
const FRESH_GRACE: std::time::Duration = std::time::Duration::from_secs(600);
const EXPECTED_BOUNDED_BRANCHES: usize = 2;
const VERDICT_WALK_BOUND: usize = 4;
const UNCLASSIFIED_COMMIT_COUNT: usize = 5;
const UNCLASSIFIED_PATH_PREFIX: &str = "step_";
const FEATURE_MESSAGE: &str = "add feature";
const AMENDED_MESSAGE: &str = "add feature and follow-up fix";
const SQUASH_MESSAGE: &str = "squash feature work";
const SECOND_FEATURE_MESSAGE: &str = "add second feature";
const REVERT_MESSAGE: &str = "revert the feature";
const OTHER_MESSAGE: &str = "add other";
const RIVAL_MESSAGE: &str = "rewrite the feature differently";
const WIP_BRANCH: &str = "wip/feature";
const REMOTE_NAME: &str = "origin";
const REMOTE_URL: &str = "https://example.test/ngg.git";
const GONE_UPSTREAM_REF: &str = "refs/remotes/origin/wip/feature";
const GONE_MERGE_REF: &str = "refs/heads/wip/feature";
const MISSING_BASE_REF: &str = "no-such-base";
const EMPTY_BASE_REF: &str = "";
const SINGLE_COMMIT_WALK_BOUND: usize = 1;
const SINGLE_BRANCH_BOUND: usize = 1;
const SINGLE_WORKTREE_BOUND: usize = 1;
const ZERO_BOUND: usize = 0;
const DEFENSIVE_BRANCH_TIP: &str = "0000000000000000000000000000000000000000";
const DEFENSIVE_MAX_COMMITS: usize = 1;
const TREE_TIP_BRANCH: &str = "wip/tree-tip";
const TREE_TIP_BRANCH_REF: &str = "refs/heads/wip/tree-tip";
const REFERENCE_LOG_MESSAGE: &str = "hygiene fixture";
const GIT_ADMIN_DIR: &str = ".git";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const INDEX_FILE: &str = "index";
const CORRUPT_INDEX_CONTENT: &[u8] = b"not a git index";
const EXPECTED_TWO_BRANCHES: usize = 2;
const EXPECTED_TOTAL_WORKTREE_RECORDS: usize = 2;
const EXPECTED_WORKTREE_RECORDS_FOR_BRANCH: usize = 2;
const SINGLE_BRANCH_CLASSIFIER_DECLARATION: &str = "pub fn classify_local_branch(";
const SINGLE_BRANCH_CLASSIFIER_TICKET_POINTER: &str = "// see NGG-444";
const IGNORED_FINDER_FILE: &str = ".DS_Store";
const IGNORED_GATE_FILE: &str = ".gate.fast.log";
const IGNORED_REMOVED_FILE: &str = ".gate.fast.sha";
const IGNORED_DIRECTORY: &str = "build-cache";
const IGNORED_DIRECTORY_FILE: &str = "artifact";
const IGNORED_INITIAL_CONTENT: &str = "initial";
const IGNORED_CHANGED_CONTENT: &str = "changed";
const IGNORED_EXCLUSIONS: &str = ".DS_Store\n.gate.fast.log\n.gate.fast.sha\nbuild-cache/\n";
#[cfg(unix)]
const DELETE_LOCK_FILE: &str = "refs/heads/wip/linked.lock";
const LATE_UNTRACKED_FILE: &str = "late-untracked-file";
const DEPENDENT_BRANCH: &str = "wip/dependent";
const DEPENDENT_WORKTREE_NAME: &str = "dependent-worktree";
const DEPENDENT_MERGE_KEY: &str = "branch.wip/dependent.merge";
const PAUSED_BRANCH: &str = "wip/paused";
const PAUSED_WORKTREE_NAME: &str = "paused-worktree";
const CONFLICTING_BRANCH: &str = "wip/conflicting";
const CONFLICTING_REF: &str = "refs/heads/wip/conflicting";
const OPERATION_ACTIVE_DETAIL: &str = "operation in progress";

#[test]
fn single_branch_classifier_has_no_explanatory_comment() {
    let source = include_str!("../src/branch_hygiene.rs");
    let declaration = source.find(SINGLE_BRANCH_CLASSIFIER_DECLARATION).unwrap();
    let comment_lines: Vec<&str> = source[..declaration]
        .lines()
        .rev()
        .skip_while(|line| line.trim().is_empty())
        .take_while(|line| line.trim_start().starts_with("//"))
        .collect();
    assert!(!comment_lines.is_empty());
    assert_eq!(comment_lines, [SINGLE_BRANCH_CLASSIFIER_TICKET_POINTER]);
}

struct ScratchRepo {
    repo: Repository,
    path: std::path::PathBuf,
}

impl Drop for ScratchRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl ScratchRepo {
    fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

fn init_repo(name: &str) -> ScratchRepo {
    let path = scratch_repo_path(name);
    std::fs::create_dir_all(&path).unwrap();
    let repo = Repository::init(&path).unwrap();
    ScratchRepo { repo, path }
}

fn root_commit(repo: &Repository) -> Oid {
    let blob = repo.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(BASE_FILE, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, "root", &tree, &[]).unwrap()
}

fn commit_with_files(repo: &Repository, parent: Oid, message: &str, files: &[(&str, &str)]) -> Oid {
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

fn commit_removing_file(repo: &Repository, parent: Oid, message: &str, path: &str) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let mut builder = repo.treebuilder(Some(&parent_commit.tree().unwrap())).unwrap();
    builder.remove(path).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
}

fn unrelated_root_commit(repo: &Repository, path: &str, content: &str) -> Oid {
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, FEATURE_MESSAGE, &tree, &[]).unwrap()
}

fn merge_commit(repo: &Repository, first: Oid, side: Oid, message: &str) -> Oid {
    let first_commit = repo.find_commit(first).unwrap();
    let side_commit = repo.find_commit(side).unwrap();
    let signature = test_signature();
    repo.commit(
        None,
        &signature,
        &signature,
        message,
        &first_commit.tree().unwrap(),
        &[&first_commit, &side_commit],
    )
    .unwrap()
}

fn set_branch(repo: &Repository, name: &str, tip: Oid) {
    let commit = repo.find_commit(tip).unwrap();
    repo.branch(name, &commit, true).unwrap();
}

fn check_out(scratch: &ScratchRepo, branch_name: &str) {
    scratch.repo.set_head(&format!("refs/heads/{branch_name}")).unwrap();
    scratch.repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
}

fn limits() -> BranchHygieneLimits {
    BranchHygieneLimits::bounded(MAX_BRANCHES, MAX_WORKTREES, MAX_WALK_COMMITS).unwrap()
}

pub(crate) fn classify_local_branches(
    repo_path: &str,
    base_ref: &str,
    limits: BranchHygieneLimits,
) -> Result<BranchHygieneReport, Error> {
    let scan = git_engine::scan_local_branches(repo_path, base_ref, limits)?;
    Ok(scan.classify(Default::default())?.0)
}

fn classify(scratch: &ScratchRepo) -> BranchHygieneReport {
    classify_local_branches(scratch.path(), BASE_BRANCH, limits()).unwrap()
}

#[test]
fn branch_divergences_count_ahead_and_behind_against_selected_base() {
    let scratch = init_repo("branch-health-divergence");
    let root = root_commit(&scratch.repo);
    let base =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let feature =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let counts = branch_divergences(
        scratch.path(),
        &base.to_string(),
        &[feature.to_string(), base.to_string()],
    )
    .unwrap();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts, [Some((1, 1)), Some((0, 0))]);
    assert_eq!(
        branch_tip_activity(scratch.path(), &base.to_string()).unwrap(),
        scratch.repo.find_commit(base).unwrap().time().seconds()
    );
}

fn entry<'a>(report: &'a BranchHygieneReport, branch_name: &str) -> &'a BranchHygieneEntry {
    assert!(!report.entries.is_empty(), "report classified no branches");
    report.entries.iter().find(|entry| entry.branch_name == branch_name).unwrap()
}

fn patch_id(repo: &Repository, commit_oid: Oid) -> Oid {
    let commit = repo.find_commit(commit_oid).unwrap();
    let parent = commit.parent(0).unwrap();
    let diff = repo
        .diff_tree_to_tree(Some(&parent.tree().unwrap()), Some(&commit.tree().unwrap()), None)
        .unwrap();
    diff.patchid(None).unwrap()
}

fn rejection(error: Error) -> BranchHygieneRejection {
    match error {
        Error::BranchHygiene { reason } => reason,
        other => panic!("expected a branch hygiene rejection, got {other:?}"),
    }
}

#[test]
fn replayed_then_amended_branch_is_superseded_with_naming_evidence() {
    let scratch = init_repo("hygiene-amended");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(
        repo,
        root,
        AMENDED_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT), (FOLLOWUP_FILE, FOLLOWUP_CONTENT)],
    );
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert_ne!(branch_tip, base_tip);
    assert!(!repo.graph_descendant_of(base_tip, branch_tip).unwrap());
    assert_ne!(patch_id(repo, branch_tip), patch_id(repo, base_tip));

    let report = classify(&scratch);
    assert_eq!(report.base_ref_name, BASE_REF_NAME);
    assert_eq!(report.base_tip_oid, base_tip.to_string());
    assert_eq!(report.entries.len(), 1);

    let entry = entry(&report, WIP_BRANCH);
    assert_eq!(entry.tip_oid, Some(branch_tip.to_string()));
    let BranchHygieneVerdict::Superseded { evidence } = &entry.verdict else {
        panic!("expected superseded, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.base_tip_oid, base_tip.to_string());
    assert_eq!(evidence.fork_oid, root.to_string());
    assert_eq!(evidence.unmatched_branch_commits, vec![branch_tip.to_string()]);
    assert_eq!(evidence.superseded_paths, vec![FEATURE_FILE.to_string()]);
    assert_eq!(evidence.superseding_base_commits.len(), 1);
    assert_eq!(evidence.superseding_base_commits[0].commit_oid, base_tip.to_string());
    assert_eq!(evidence.superseding_base_commits[0].subject, AMENDED_MESSAGE);
    assert!(evidence.superseding_base_commits[0].paths.contains(&FEATURE_FILE.to_string()));
}

#[test]
fn rebased_branch_is_landed_by_patch_identity() {
    let scratch = init_repo("hygiene-rebased");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_middle = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let base_tip =
        commit_with_files(repo, base_middle, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert!(!repo.graph_descendant_of(base_tip, branch_tip).unwrap());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::PatchIdentity);
    assert_eq!(evidence.base_tip_oid, base_tip.to_string());
    assert_eq!(evidence.matched.len(), 1);
    assert_eq!(evidence.matched[0].branch_commit_oid, branch_tip.to_string());
    assert_eq!(evidence.matched[0].upstream_commit_oid, base_tip.to_string());
}

#[test]
fn squashed_branch_is_landed_by_tree_equivalence() {
    let scratch = init_repo("hygiene-squashed");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let first = commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let branch_tip = commit_with_files(
        repo,
        first,
        SECOND_FEATURE_MESSAGE,
        &[(SECOND_FEATURE_FILE, SECOND_FEATURE_CONTENT)],
    );
    let base_tip = commit_with_files(
        repo,
        root,
        SQUASH_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT), (SECOND_FEATURE_FILE, SECOND_FEATURE_CONTENT)],
    );
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::TreeEquivalence);
    assert_eq!(evidence.matched.len(), 1);
    assert_eq!(evidence.matched[0].branch_commit_oid, branch_tip.to_string());
    assert_eq!(evidence.matched[0].upstream_commit_oid, base_tip.to_string());
    assert_eq!(entry.commits_since_fork, Some(2));
}

#[test]
fn side_parent_descending_from_the_fork_point_counts_the_branch_commits() {
    let scratch = init_repo("hygiene-side-descends");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let first = commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, first, FOLLOWUP_FILE, &[(FOLLOWUP_FILE, FOLLOWUP_CONTENT)]);
    let diverged = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let base_tip = merge_commit(repo, diverged, branch_tip, OTHER_MESSAGE);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert_eq!(repo.merge_base(diverged, branch_tip).unwrap(), root);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::Reachable);
    assert_eq!(entry.commits_since_fork, Some(2));
}

#[test]
fn side_parent_unrelated_to_the_fork_point_is_not_mistaken_for_the_branch() {
    let scratch = init_repo("hygiene-side-unrelated");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let unrelated = unrelated_root_commit(repo, UNIQUE_FILE, UNIQUE_CONTENT);
    let merged = merge_commit(repo, branch_tip, unrelated, OTHER_MESSAGE);
    let base_tip = commit_with_files(repo, merged, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert!(repo.merge_base(unrelated, branch_tip).is_err());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::Reachable);
    assert_eq!(entry.commits_since_fork, None);
}

#[test]
fn ancestor_branch_is_landed_by_reachability() {
    let scratch = init_repo("hygiene-reachable");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::Reachable);
    assert!(evidence.matched.is_empty());
}

#[test]
fn branch_whose_work_is_undone_contributes_nothing_and_is_landed() {
    let scratch = init_repo("hygiene-no-contribution");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let added = commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let branch_tip = commit_removing_file(repo, added, REVERT_MESSAGE, FEATURE_FILE);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert_eq!(
        repo.find_commit(branch_tip).unwrap().tree_id(),
        repo.find_commit(root).unwrap().tree_id()
    );
    assert!(!repo.graph_descendant_of(base_tip, branch_tip).unwrap());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Landed { evidence } = &entry.verdict else {
        panic!("expected landed, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.equivalence, BranchContentEquivalence::TreeEquivalence);
    assert_eq!(evidence.base_tip_oid, base_tip.to_string());
    assert!(evidence.matched.is_empty());
    assert_eq!(entry.commits_since_fork, Some(2));
}

#[test]
fn cleanup_removes_patch_equivalent_landed_branch() {
    let scratch = init_repo("hygiene-cleanup-patch-landed");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_middle =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let base_tip = commit_with_files(
        &scratch.repo,
        base_middle,
        FEATURE_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT)],
    );
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, WIP_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let classified = entry(&report, WIP_BRANCH);
    assert!(matches!(
        &classified.verdict,
        BranchHygieneVerdict::Landed { evidence }
            if evidence.equivalence == BranchContentEquivalence::PatchIdentity
    ));
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: WIP_BRANCH.to_owned(),
        tip_oid: classified.tip_oid.clone().unwrap(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: false,
    };

    let result = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert!(scratch.repo.find_branch(WIP_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn cleanup_removes_contained_branch_with_commits_and_linked_worktree() {
    let scratch = init_repo("hygiene-cleanup-contained-worktree");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let report = classify(&scratch);
    let classified = entry(&report, LINKED_BRANCH);
    assert_eq!(classified.worktrees.len(), 1);
    assert_eq!(scratch.repo.graph_ahead_behind(branch_tip, root).unwrap(), (1, 0));
    assert!(matches!(classified.verdict, BranchHygieneVerdict::Landed { .. }));
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: false,
    };
    #[cfg(unix)]
    {
        std::fs::create_dir_all(scratch.repo.path().join("hooks")).unwrap();
        let hook = crate::common::script_fixture::write_executable(
            &scratch.repo.path().join("hooks/reference-transaction"),
            "#!/bin/sh\ncat > /dev/null\nexit 0\n",
        );
        let error = git_engine::cleanup_branch(
            scratch.path(),
            &candidate,
            &condition,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::BranchMutationRefused { detail, .. } if detail.contains("reference-transaction hook"))
        );
        assert_eq!(
            scratch.repo.refname_to_id(&format!("refs/heads/{LINKED_BRANCH}")).unwrap(),
            branch_tip
        );
        assert!(std::path::Path::new(&linked.worktree.path).is_dir());
        assert_eq!(scratch.repo.worktrees().unwrap().len(), 1);
        std::fs::remove_file(hook).unwrap();
    }
    let result = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert_eq!(result.worktree_removed, Some(linked.worktree.path.clone()));
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn cleanup_including_ignored_accepts_snapshot_churn_and_new_ignored_file() {
    let scratch = init_repo("hygiene-cleanup-ignored-snapshot-churn");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    std::fs::write(scratch.repo.path().join("info/exclude"), IGNORED_EXCLUSIONS).unwrap();
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(
        std::path::Path::new(&linked.worktree.path).join(IGNORED_FINDER_FILE),
        IGNORED_INITIAL_CONTENT,
    )
    .unwrap();
    std::fs::write(
        std::path::Path::new(&linked.worktree.path).join(IGNORED_REMOVED_FILE),
        IGNORED_INITIAL_CONTENT,
    )
    .unwrap();
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let classified = entry(&report, LINKED_BRANCH);
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: true,
    };
    let mut churn_applied = false;
    let result = git_engine::cleanup_branch_with_recovery_move(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, staging| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryMoved {
                let recovery = staging.join("recovery");
                std::fs::write(recovery.join(IGNORED_FINDER_FILE), IGNORED_CHANGED_CONTENT)?;
                std::fs::write(recovery.join(IGNORED_GATE_FILE), IGNORED_CHANGED_CONTENT)?;
                std::fs::remove_file(recovery.join(IGNORED_REMOVED_FILE))?;
                let ignored_directory = recovery.join(IGNORED_DIRECTORY);
                std::fs::create_dir(&ignored_directory)?;
                std::fs::write(
                    ignored_directory.join(IGNORED_DIRECTORY_FILE),
                    IGNORED_CHANGED_CONTENT,
                )?;
                churn_applied = true;
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(churn_applied);
    assert!(result.branch_deleted);
    assert_eq!(result.worktree_removed.as_deref(), Some(linked.worktree.path.as_str()));
    assert!(!std::path::Path::new(&linked.worktree.path).exists());
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_err());
}

#[cfg(unix)]
#[test]
fn cleanup_including_ignored_removes_unreadable_ignored_file_without_reading_contents() {
    use std::os::unix::fs::PermissionsExt;

    const UNREADABLE_MODE: u32 = 0o000;

    let scratch = init_repo("hygiene-cleanup-unreadable-ignored");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    std::fs::write(scratch.repo.path().join("info/exclude"), IGNORED_EXCLUSIONS).unwrap();
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let unreadable = std::path::Path::new(&linked.worktree.path).join(IGNORED_GATE_FILE);
    std::fs::write(&unreadable, IGNORED_INITIAL_CONTENT).unwrap();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(UNREADABLE_MODE))
        .unwrap();
    assert!(std::fs::File::open(&unreadable).is_err());
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let classified = entry(&report, LINKED_BRANCH);
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: true,
    };
    let result = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert_eq!(result.worktree_removed.as_deref(), Some(linked.worktree.path.as_str()));
    assert!(!std::path::Path::new(&linked.worktree.path).exists());
}

#[test]
fn cleanup_does_not_rehash_tracked_files_after_linking_the_recovery_checkout() {
    const ATTRIBUTES_FILE: &str = ".gitattributes";
    const ATTRIBUTES_CONTENT: &str = "* filter=probe\n";
    const FILTER_CLEAN_KEY: &str = "filter.probe.clean";
    const FILTER_LOG_NAME: &str = "hygiene-cleanup-rehash-log";
    const STAT_SETTLE: std::time::Duration = std::time::Duration::from_millis(1_200);

    fn filter_runs(log: &std::path::Path) -> usize {
        std::fs::read_to_string(log).map_or(0, |content| content.lines().count())
    }

    fn status_output(checkout: &str) -> Vec<u8> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["status", "--porcelain=v1", "--untracked-files=all"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    }

    fn status_pass(worktree: &str) {
        assert!(status_output(worktree).is_empty());
    }

    let scratch = init_repo("hygiene-cleanup-rehash");
    let log = scratch_repo_path(FILTER_LOG_NAME);
    let root = root_commit(&scratch.repo);
    let branch_tip = commit_with_files(
        &scratch.repo,
        root,
        FEATURE_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT), (ATTRIBUTES_FILE, ATTRIBUTES_CONTENT)],
    );
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    scratch
        .repo
        .config()
        .unwrap()
        .set_str(
            FILTER_CLEAN_KEY,
            &format!("cat; echo \"$PWD $GIT_INDEX_FILE\" >> '{}'", log.display()),
        )
        .unwrap();
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let worktree = linked.worktree.path.as_str();
    let tracked = std::path::Path::new(worktree).join(FEATURE_FILE);
    std::thread::sleep(STAT_SETTLE);
    let permissions = std::fs::metadata(&tracked).unwrap().permissions();
    std::fs::set_permissions(&tracked, permissions).unwrap();
    status_pass(worktree);
    status_output(scratch.path());
    assert!(filter_runs(&log) > 0, "the clean filter never ran, the probe is not wired");
    std::fs::remove_file(&log).unwrap();
    status_pass(worktree);
    status_output(scratch.path());
    assert_eq!(filter_runs(&log), 0, "the baseline status still rehashes tracked files");
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let classified = entry(&report, LINKED_BRANCH);
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: false,
    };
    let result = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert!(!std::path::Path::new(worktree).exists());
    assert_eq!(
        filter_runs(&log),
        0,
        "cleanup rehashed tracked files after linking: {}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );
}

fn assert_cleanup_including_ignored_refuses_nonignored_snapshot_change(changed_path: &str) {
    let scratch = init_repo("hygiene-cleanup-nonignored-snapshot-churn");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(entry(&report, LINKED_BRANCH).verdict.clone()),
        include_ignored: true,
    };
    let result = git_engine::cleanup_branch_with_recovery_move(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, staging| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryMoved {
                std::fs::write(staging.join("recovery").join(changed_path), DIRTY_CONTENT)?;
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::WorktreeRemoveDirty { .. })));
    assert!(std::path::Path::new(&linked.worktree.path).exists());
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
}

#[test]
fn cleanup_including_ignored_still_refuses_tracked_snapshot_change() {
    assert_cleanup_including_ignored_refuses_nonignored_snapshot_change(FEATURE_FILE);
}

#[test]
fn cleanup_including_ignored_still_refuses_untracked_snapshot_change() {
    assert_cleanup_including_ignored_refuses_nonignored_snapshot_change(LATE_UNTRACKED_FILE);
}

#[cfg(unix)]
#[test]
fn cleanup_recovery_move_failure_removes_recorded_backup_before_journal() {
    let scratch = init_repo("hygiene-cleanup-recovery-move-failure");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let mut staging = None;
    let result = git_engine::cleanup_branch_with_recovery_move(
        scratch.path(),
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, path| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryRecorded {
                staging = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::Git { .. })));
    let staging = staging.expect("recorded recovery move");
    let journal = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let linked_path = std::path::Path::new(linked.worktree.path.as_str());
    assert!(linked_path.join(FEATURE_FILE).is_file());
    let restored = Repository::open(linked_path).expect("restored linked worktree");
    assert_eq!(restored.head().expect("branch HEAD").name(), Ok("refs/heads/wip/linked"));
    assert!(!staging.parent().expect("staging root").exists());
    assert!(!journal.exists());
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
    git_engine::prune_worktrees(scratch.path()).expect("replay after rollback");
}

#[cfg(unix)]
#[test]
fn cleanup_recovery_validation_failure_removes_backup_before_journal() {
    let scratch = init_repo("hygiene-cleanup-recovery-validation-failure");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let mut staging = None;
    let result = git_engine::cleanup_branch_with_recovery_move(
        scratch.path(),
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, path| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryMoved {
                staging = Some(path.to_path_buf());
                std::fs::write(path.join("recovery").join("late-file"), b"late")?;
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::WorktreeRemoveDirty { .. })));
    let staging = staging.expect("moved recovery checkout");
    let journal = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let linked_path = std::path::Path::new(linked.worktree.path.as_str());
    assert_eq!(std::fs::read(linked_path.join("late-file")).expect("late file"), b"late");
    let restored = Repository::open(linked_path).expect("restored linked worktree");
    assert_eq!(restored.head().expect("branch HEAD").name(), Ok("refs/heads/wip/linked"));
    assert!(!staging.parent().expect("staging root").exists());
    assert!(!journal.exists());
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
    git_engine::prune_worktrees(scratch.path()).expect("replay after rollback");
}

#[cfg(unix)]
#[test]
fn failed_branch_deletion_restores_registered_worktree_and_keeps_full_cause() {
    let scratch = init_repo("hygiene-cleanup-branch-delete-lock");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let lock = scratch.repo.path().join(DELETE_LOCK_FILE);
    let result = git_engine::cleanup_branch_with_recovery_move(
        scratch.path(),
        &git_engine::MergeCleanupCandidate {
            branch_name: LINKED_BRANCH.to_owned(),
            tip_oid: branch_tip.to_string(),
        },
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, _| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryMoved {
                std::fs::write(&lock, IGNORED_INITIAL_CONTENT)?;
            }
            Ok(())
        },
    );
    let error = result.expect_err("branch deletion is locked");
    assert!(error.to_string().contains(DELETE_LOCK_FILE), "{error}");
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
    assert!(std::path::Path::new(&linked.worktree.path).is_dir());
    let worktrees = git_engine::list_worktrees(scratch.path()).unwrap();
    assert!(worktrees.len() >= 2);
    assert!(worktrees.iter().any(|worktree| worktree.path == linked.worktree.path));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn cleanup_protects_a_branch_configured_as_another_worktrees_base() {
    for worktree_config in [false, true] {
        assert_cleanup_protects_configured_worktree_base(worktree_config);
    }
}

fn assert_cleanup_protects_configured_worktree_base(worktree_config: bool) {
    let scratch = init_repo("hygiene-cleanup-dependent-base");
    let root = root_commit(&scratch.repo);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(&scratch.repo, branch_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base_tip);
    set_branch(&scratch.repo, LINKED_BRANCH, branch_tip);
    set_branch(&scratch.repo, DEPENDENT_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let dependent = git_engine::add_worktree(
        scratch.path(),
        DEPENDENT_WORKTREE_NAME,
        DEPENDENT_WORKTREE_NAME,
        DEPENDENT_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let merge_ref = format!("refs/heads/{LINKED_BRANCH}");
    let mut config = scratch.repo.config().unwrap();
    config
        .set_str(DEPENDENT_MERGE_KEY, if worktree_config { BASE_REF_NAME } else { &merge_ref })
        .unwrap();
    if worktree_config {
        config.set_bool("extensions.worktreeConfig", true).unwrap();
        let dependent_repo = Repository::open(&dependent.worktree.path).unwrap();
        let config_path = dependent_repo.path().join("config.worktree");
        std::fs::write(&config_path, "").unwrap();
        git2::Config::open(&config_path).unwrap().set_str(DEPENDENT_MERGE_KEY, &merge_ref).unwrap();
    }
    let protected = git_engine::protected_worktree_base_branches(scratch.path()).unwrap();
    assert!(!protected.is_empty());
    assert!(protected.contains(LINKED_BRANCH));
    assert!(!protected.contains(BASE_BRANCH));
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LINKED_BRANCH.to_owned(),
        tip_oid: branch_tip.to_string(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(entry(&report, LINKED_BRANCH).verdict.clone()),
        include_ignored: false,
    };
    let refused = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::BranchMutationRefused { .. })));
    assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
    assert!(std::path::Path::new(&dependent.worktree.path).is_dir());
    #[cfg(unix)]
    {
        std::fs::remove_dir_all(&dependent.worktree.path).unwrap();
        let registered = git_engine::list_worktrees(scratch.path()).unwrap();
        assert!(registered.len() >= 2);
        assert!(registered.iter().any(|worktree| {
            worktree.branch_name.as_deref() == Some(DEPENDENT_BRANCH)
                && worktree.unavailable_reason
                    == Some(shared_types::WorktreeUnavailableReason::Missing)
        }));
        let protected = git_engine::protected_worktree_base_branches(scratch.path()).unwrap();
        assert!(!protected.is_empty());
        assert!(protected.contains(LINKED_BRANCH));
        let metadata = git_engine::repository_metadata(scratch.path()).unwrap();
        let bound_protected = git_engine::with_repository_binding(
            std::path::Path::new(scratch.path()),
            &metadata,
            || git_engine::protected_worktree_base_branches(scratch.path()),
        )
        .unwrap();
        assert!(!bound_protected.is_empty());
        assert!(bound_protected.contains(LINKED_BRANCH));
        let refused = git_engine::cleanup_branch(
            scratch.path(),
            &candidate,
            &condition,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        assert!(matches!(refused, Err(Error::BranchMutationRefused { .. })));
        assert!(scratch.repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_ok());
    }
}

#[test]
fn diverged_branch_names_its_unique_commits_and_paths() {
    let scratch = init_repo("hygiene-diverged");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Diverged { evidence } = &entry.verdict else {
        panic!("expected diverged, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.fork_oid, Some(root.to_string()));
    assert_eq!(evidence.branch_commits_since_fork.len(), 1);
    assert_eq!(evidence.branch_commits_since_fork[0].commit_oid, branch_tip.to_string());
    assert_eq!(evidence.branch_commits_since_fork[0].subject, FEATURE_MESSAGE);
    assert_eq!(evidence.branch_paths_since_fork, vec![FEATURE_FILE.to_string()]);
    assert_eq!(evidence.unmerged_paths, vec![FEATURE_FILE.to_string()]);
    assert!(evidence.conflicting_paths.is_empty());
}

#[test]
fn conflicting_branch_names_the_paths_that_cannot_merge() {
    let scratch = init_repo("hygiene-conflicted");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let forked = commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, forked, SECOND_FEATURE_MESSAGE, &[(FEATURE_FILE, RIVAL_CONTENT)]);
    let base_tip = commit_with_files(repo, forked, RIVAL_MESSAGE, &[(FEATURE_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Diverged { evidence } = &entry.verdict else {
        panic!("expected diverged, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.fork_oid, Some(forked.to_string()));
    assert_eq!(evidence.conflicting_paths, vec![FEATURE_FILE.to_string()]);
    assert_eq!(evidence.branch_paths_since_fork, vec![FEATURE_FILE.to_string()]);
    assert_eq!(evidence.unmerged_paths, vec![FEATURE_FILE.to_string()]);
    assert_eq!(evidence.branch_commits_since_fork.len(), 1);
    assert_eq!(evidence.branch_commits_since_fork[0].commit_oid, branch_tip.to_string());
}

#[test]
fn branch_with_no_common_ancestor_reports_no_fork() {
    let scratch = init_repo("hygiene-unrelated");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip = unrelated_root_commit(repo, UNIQUE_FILE, UNIQUE_CONTENT);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);

    assert!(repo.merge_base(branch_tip, base_tip).is_err());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    let BranchHygieneVerdict::Diverged { evidence } = &entry.verdict else {
        panic!("expected diverged, got {:?}", entry.verdict);
    };
    assert_eq!(evidence.fork_oid, None);
    assert_eq!(evidence.branch_commits_since_fork.len(), 1);
    assert_eq!(evidence.branch_commits_since_fork[0].commit_oid, branch_tip.to_string());
    assert_eq!(evidence.branch_paths_since_fork, vec![UNIQUE_FILE.to_string()]);
    assert_eq!(evidence.unmerged_paths, vec![UNIQUE_FILE.to_string()]);
    assert!(evidence.conflicting_paths.is_empty());
}

#[test]
fn gone_upstream_keeps_the_content_verdict_it_wraps() {
    let scratch = init_repo("hygiene-gone");
    let repo = &scratch.repo;
    repo.remote(REMOTE_NAME, REMOTE_URL).unwrap();
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);
    let mut config = repo.config().unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.remote"), REMOTE_NAME).unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.merge"), GONE_MERGE_REF).unwrap();
    assert!(repo.find_reference(GONE_UPSTREAM_REF).is_err());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    assert_eq!(entry.upstream_ref, Some(GONE_UPSTREAM_REF.to_string()));
    let BranchHygieneVerdict::Gone { upstream_ref, content, unique_content } = &entry.verdict
    else {
        panic!("expected gone, got {:?}", entry.verdict);
    };
    assert_eq!(upstream_ref, GONE_UPSTREAM_REF);
    let BranchContentVerdict::Diverged { evidence } = content else {
        panic!("gone verdict masked the content verdict: {content:?}");
    };
    assert_eq!(evidence.branch_commits_since_fork.len(), 1);
    assert_eq!(evidence.branch_commits_since_fork[0].commit_oid, branch_tip.to_string());
    let Some(unique) = unique_content else {
        panic!("branch tip {branch_tip} is reachable from no other ref and must be unique");
    };
    assert_eq!(unique.unreachable_commit_oid, branch_tip.to_string());
}

#[test]
fn checked_out_branch_reports_its_worktree_binding_and_dirt() {
    let scratch = init_repo("hygiene-worktree");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);
    check_out(&scratch, WIP_BRANCH);
    std::fs::write(scratch.path.join(BASE_FILE), DIRTY_CONTENT).unwrap();

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    assert!(entry.is_head);
    assert_eq!(
        entry.last_activity_unix_seconds,
        Some(repo.find_commit(branch_tip).unwrap().time().seconds())
    );
    let binding = entry.worktree.as_ref().unwrap();
    assert_eq!(
        std::fs::canonicalize(&binding.path).unwrap(),
        std::fs::canonicalize(&scratch.path).unwrap()
    );
    assert!(binding.is_current);
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Dirty);
    assert!(!binding.locked);
    assert!(!binding.prunable);
}

#[test]
fn clean_linked_worktree_is_bound_to_its_branch_without_dirt() {
    let scratch = init_repo("hygiene-linked-clean");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let binding = entry(&report, LINKED_BRANCH).worktree.as_ref().unwrap();
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Clean);
    assert!(!binding.is_current);
    assert!(!binding.prunable);
    assert!(!binding.locked);
}

#[test]
fn linked_worktree_at_base_is_fresh_in_report_and_single_branch_classification() {
    let scratch = init_repo("hygiene-linked-fresh");
    let root = root_commit(&scratch.repo);
    set_branch(&scratch.repo, BASE_BRANCH, root);
    set_branch(&scratch.repo, LINKED_BRANCH, root);
    check_out(&scratch, BASE_BRANCH);
    let linked_worktree = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(
        git_engine::linked_worktree_admin_is_fresh(&linked_worktree.worktree.path, FRESH_GRACE,)
            .unwrap()
    );

    let report = classify(&scratch);
    let linked = entry(&report, LINKED_BRANCH);
    assert_eq!(linked.worktrees.len(), 1);
    assert!(matches!(linked.verdict, BranchHygieneVerdict::Fresh));
    assert!(matches!(
        git_engine::classify_local_branch(
            scratch.path(),
            BASE_BRANCH,
            LINKED_BRANCH,
            BranchHygieneLimits::standard(),
        )
        .unwrap(),
        BranchHygieneVerdict::Fresh
    ));
}

#[test]
fn missing_linked_worktree_keeps_its_branch_and_reports_unavailable_cleanliness() {
    let scratch = init_repo("hygiene-linked-prunable");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();

    let records = git_engine::list_worktrees(scratch.path()).unwrap();
    assert!(records.iter().any(|record| record.prunable
        && record.branch_name.as_deref() == Some(LINKED_BRANCH)
        && record.head_oid.as_deref() == Some(branch_tip.to_string().as_str())));

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let binding = entry(&report, LINKED_BRANCH).worktree.as_ref().unwrap();
    assert!(binding.prunable);
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Unavailable);
    assert!(!binding.is_current);
}

#[test]
fn base_ref_input_is_validated_before_any_walk() {
    let scratch = init_repo("hygiene-base-ref");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    set_branch(repo, BASE_BRANCH, root);

    let malformed = classify_local_branches(scratch.path(), EMPTY_BASE_REF, limits());
    assert!(matches!(
        malformed,
        Err(Error::BranchHygiene { reason: BranchHygieneRejection::BaseRefMalformed })
    ));

    let unresolved = classify_local_branches(scratch.path(), MISSING_BASE_REF, limits());
    let Err(Error::BranchHygiene {
        reason: BranchHygieneRejection::BaseRefUnresolved { base_ref },
    }) = unresolved
    else {
        panic!("expected BaseRefUnresolved");
    };
    assert_eq!(base_ref, MISSING_BASE_REF);
}

#[test]
fn scan_bounds_are_validated_and_branch_counts_are_exact() {
    let scratch = init_repo("hygiene-bounds");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);
    set_branch(repo, DIVERGED_BRANCH, branch_tip);

    let out_of_range = BranchHygieneLimits::bounded(ZERO_BOUND, MAX_WORKTREES, MAX_WALK_COMMITS);
    let Err(Error::BranchHygiene {
        reason: BranchHygieneRejection::ScanBoundOutOfRange { bound, min, max },
    }) = out_of_range
    else {
        panic!("expected ScanBoundOutOfRange");
    };
    assert_eq!(bound, ZERO_BOUND);
    assert!(min <= max);

    let branch_bound =
        BranchHygieneLimits::bounded(SINGLE_BRANCH_BOUND, MAX_WORKTREES, MAX_WALK_COMMITS).unwrap();
    let Err(Error::BranchHygiene {
        reason: BranchHygieneRejection::TooManyLocalBranches { count, max },
    }) = classify_local_branches(scratch.path(), BASE_BRANCH, branch_bound)
    else {
        panic!("expected TooManyLocalBranches");
    };
    assert_eq!(max, SINGLE_BRANCH_BOUND);
    assert_eq!(count, repo.branches(Some(git2::BranchType::Local)).unwrap().count());
    assert!(count > max);
}

#[test]
fn a_branch_over_the_walk_bound_is_unclassified_and_the_others_are_not() {
    let scratch = init_repo("hygiene-walk-bound");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let first = commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let bounded_tip = commit_with_files(
        repo,
        first,
        SECOND_FEATURE_MESSAGE,
        &[(SECOND_FEATURE_FILE, SECOND_FEATURE_CONTENT)],
    );
    let diverged_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, BOUNDED_BRANCH, bounded_tip);
    set_branch(repo, DIVERGED_BRANCH, diverged_tip);

    let walk_bound =
        BranchHygieneLimits::bounded(MAX_BRANCHES, MAX_WORKTREES, SINGLE_COMMIT_WALK_BOUND)
            .unwrap();
    let report = classify_local_branches(scratch.path(), BASE_BRANCH, walk_bound).unwrap();
    assert_eq!(report.entries.len(), EXPECTED_BOUNDED_BRANCHES);

    let bounded = entry(&report, BOUNDED_BRANCH);
    let BranchHygieneVerdict::Unclassified { reason } = &bounded.verdict else {
        panic!("expected unclassified, got {:?}", bounded.verdict);
    };
    let BranchUnclassifiedReason::ScanLimitExceeded { evidence } = reason else {
        panic!("expected a scan limit reason, got {reason:?}");
    };
    assert_eq!(evidence.walked_from_oid, bounded_tip.to_string());
    assert_eq!(evidence.max_commits, SINGLE_COMMIT_WALK_BOUND);
    assert!(matches!(
        entry(&report, DIVERGED_BRANCH).verdict,
        BranchHygieneVerdict::Diverged { .. }
    ));
}

#[test]
fn every_verdict_variant_is_produced_by_the_classifier() {
    let scratch = init_repo("hygiene-all-verdicts");
    let repo = &scratch.repo;
    repo.remote(REMOTE_NAME, REMOTE_URL).unwrap();
    let root = root_commit(repo);
    let landed_tip = commit_with_files(
        repo,
        root,
        AMENDED_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT), (FOLLOWUP_FILE, FOLLOWUP_CONTENT)],
    );
    let base_tip =
        commit_with_files(repo, landed_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let superseded_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let diverged_tip =
        commit_with_files(repo, root, SECOND_FEATURE_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    let mut unclassified_tip = root;
    for index in 0..UNCLASSIFIED_COMMIT_COUNT {
        let step_path = format!("{UNCLASSIFIED_PATH_PREFIX}{index}.txt");
        unclassified_tip = commit_with_files(
            repo,
            unclassified_tip,
            SECOND_FEATURE_MESSAGE,
            &[(step_path.as_str(), UNIQUE_CONTENT)],
        );
    }
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LANDED_BRANCH, landed_tip);
    set_branch(repo, SUPERSEDED_BRANCH, superseded_tip);
    set_branch(repo, DIVERGED_BRANCH, diverged_tip);
    set_branch(repo, UNCLASSIFIED_BRANCH, unclassified_tip);
    set_branch(repo, WIP_BRANCH, diverged_tip);
    set_branch(repo, FRESH_BRANCH, base_tip);
    git_engine::add_worktree(
        scratch.path(),
        "fresh",
        "fresh",
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let mut config = repo.config().unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.remote"), REMOTE_NAME).unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.merge"), GONE_MERGE_REF).unwrap();

    let bounded =
        BranchHygieneLimits::bounded(MAX_BRANCHES, MAX_WORKTREES, VERDICT_WALK_BOUND).unwrap();
    let report = classify_local_branches(scratch.path(), BASE_BRANCH, bounded).unwrap();
    assert_eq!(report.entries.len(), EXPECTED_VERDICT_BRANCHES);
    let ordinals: BTreeSet<usize> =
        report.entries.iter().map(|entry| verdict_ordinal(&entry.verdict)).collect();
    assert_eq!(ordinals.len(), report.entries.len(), "{:?}", report.entries);
    assert_eq!(ordinals.len(), branch_hygiene_verdict_variant_count(), "{:?}", report.entries);
    assert!(matches!(entry(&report, LANDED_BRANCH).verdict, BranchHygieneVerdict::Landed { .. }));
    assert!(matches!(entry(&report, FRESH_BRANCH).verdict, BranchHygieneVerdict::Fresh));
    assert!(matches!(
        entry(&report, SUPERSEDED_BRANCH).verdict,
        BranchHygieneVerdict::Superseded { .. }
    ));
    assert!(matches!(
        entry(&report, DIVERGED_BRANCH).verdict,
        BranchHygieneVerdict::Diverged { .. }
    ));
    assert!(matches!(
        entry(&report, UNCLASSIFIED_BRANCH).verdict,
        BranchHygieneVerdict::Unclassified { .. }
    ));
    assert!(matches!(entry(&report, WIP_BRANCH).verdict, BranchHygieneVerdict::Gone { .. }));
}

#[test]
fn a_symbolic_branch_ref_is_unclassified_and_the_others_still_classify() {
    let scratch = init_repo("hygiene-symbolic");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let diverged_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, DIVERGED_BRANCH, diverged_tip);
    repo.reference_symbolic(SYMBOLIC_BRANCH_REF, BASE_REF_NAME, true, "symbolic branch").unwrap();

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), EXPECTED_TWO_BRANCHES);

    let symbolic = entry(&report, SYMBOLIC_BRANCH_NAME);
    assert_eq!(symbolic.tip_oid, None);
    assert_eq!(symbolic.last_activity_unix_seconds, None);
    let BranchHygieneVerdict::Unclassified { reason } = &symbolic.verdict else {
        panic!("expected unclassified, got {:?}", symbolic.verdict);
    };
    let BranchUnclassifiedReason::TipUnresolved { cause } = reason else {
        panic!("expected a tip-unresolved reason, got {reason:?}");
    };
    assert_eq!(cause, &BranchTipUnresolvedCause::Symbolic);

    assert!(matches!(
        entry(&report, DIVERGED_BRANCH).verdict,
        BranchHygieneVerdict::Diverged { .. }
    ));
}

#[test]
fn a_branch_ref_that_is_not_utf8_is_refused() {
    let scratch = init_repo("hygiene-non-utf8");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    set_branch(repo, BASE_BRANCH, root);
    let mut packed = Vec::new();
    packed.extend_from_slice(PACKED_REFS_HEADER.as_bytes());
    packed.extend_from_slice(root.to_string().as_bytes());
    packed.extend_from_slice(b" refs/heads/");
    packed.push(NON_UTF8_REF_BYTE);
    packed.push(b'\n');
    std::fs::write(repo.path().join(PACKED_REFS_FILE), packed).unwrap();

    let refused = classify_local_branches(scratch.path(), BASE_BRANCH, limits());
    assert!(
        matches!(rejection(refused.unwrap_err()), BranchHygieneRejection::RefNameNotUtf8 { .. }),
        "a non-UTF-8 ref must be refused by name, not skipped"
    );
}

#[test]
fn worktrees_beyond_the_bound_are_refused_before_classification() {
    let scratch = init_repo("hygiene-worktree-bound");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, base_tip);
    check_out(&scratch, BASE_BRANCH);
    git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let worktrees = git_engine::list_worktrees(scratch.path()).unwrap();
    assert!(worktrees.len() > SINGLE_WORKTREE_BOUND);

    let bounded =
        BranchHygieneLimits::bounded(MAX_BRANCHES, SINGLE_WORKTREE_BOUND, MAX_WALK_COMMITS)
            .unwrap();
    let BranchHygieneRejection::TooManyWorktrees { count, max } =
        rejection(classify_local_branches(scratch.path(), BASE_BRANCH, bounded).unwrap_err())
    else {
        panic!("expected TooManyWorktrees");
    };
    assert_eq!(max, SINGLE_WORKTREE_BOUND);
    assert_eq!(count, worktrees.len());
}

#[test]
fn every_branch_hygiene_rejection_variant_is_produced_or_named_unreachable() {
    let mut reasons = Vec::new();

    let base = init_repo("hygiene-parity-base");
    let root = root_commit(&base.repo);
    set_branch(&base.repo, BASE_BRANCH, root);
    set_branch(&base.repo, WIP_BRANCH, root);
    reasons.push(rejection(
        classify_local_branches(base.path(), EMPTY_BASE_REF, limits()).unwrap_err(),
    ));
    reasons.push(rejection(
        classify_local_branches(base.path(), MISSING_BASE_REF, limits()).unwrap_err(),
    ));
    reasons.push(rejection(
        BranchHygieneLimits::bounded(ZERO_BOUND, MAX_WORKTREES, MAX_WALK_COMMITS).unwrap_err(),
    ));
    let branch_bound =
        BranchHygieneLimits::bounded(SINGLE_BRANCH_BOUND, MAX_WORKTREES, MAX_WALK_COMMITS).unwrap();
    reasons.push(rejection(
        classify_local_branches(base.path(), BASE_BRANCH, branch_bound).unwrap_err(),
    ));

    let packed_repo = init_repo("hygiene-parity-packed");
    let packed_root = root_commit(&packed_repo.repo);
    set_branch(&packed_repo.repo, BASE_BRANCH, packed_root);
    let mut packed = Vec::new();
    packed.extend_from_slice(PACKED_REFS_HEADER.as_bytes());
    packed.extend_from_slice(packed_root.to_string().as_bytes());
    packed.extend_from_slice(b" refs/heads/");
    packed.push(NON_UTF8_REF_BYTE);
    packed.push(b'\n');
    std::fs::write(packed_repo.repo.path().join(PACKED_REFS_FILE), packed).unwrap();
    reasons.push(rejection(
        classify_local_branches(packed_repo.path(), BASE_BRANCH, limits()).unwrap_err(),
    ));

    let worktree_repo = init_repo("hygiene-parity-worktree");
    let worktree_root = root_commit(&worktree_repo.repo);
    let worktree_base = commit_with_files(
        &worktree_repo.repo,
        worktree_root,
        OTHER_MESSAGE,
        &[(OTHER_FILE, OTHER_CONTENT)],
    );
    set_branch(&worktree_repo.repo, BASE_BRANCH, worktree_base);
    set_branch(&worktree_repo.repo, LINKED_BRANCH, worktree_base);
    check_out(&worktree_repo, BASE_BRANCH);
    git_engine::add_worktree(
        worktree_repo.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let worktree_bound =
        BranchHygieneLimits::bounded(MAX_BRANCHES, SINGLE_WORKTREE_BOUND, MAX_WALK_COMMITS)
            .unwrap();
    reasons.push(rejection(
        classify_local_branches(worktree_repo.path(), BASE_BRANCH, worktree_bound).unwrap_err(),
    ));

    assert!(!reasons.is_empty(), "every fixture must produce a rejection");
    let ordinals: BTreeSet<usize> = reasons.iter().map(rejection_ordinal).collect();
    assert_eq!(ordinals.len(), reasons.len(), "each fixture must reach a distinct variant");
    let unreached: Vec<usize> = (0..branch_hygiene_rejection_variant_count())
        .filter(|ordinal| !ordinals.contains(ordinal))
        .collect();
    assert_eq!(
        unreached,
        vec![rejection_ordinal(&defensive_detection_refusal())],
        "only the defensive detector remap may be unreachable from a fixture"
    );
}

fn defensive_detection_refusal() -> BranchHygieneRejection {
    BranchHygieneRejection::BranchDetectionRefused {
        branch_name: WIP_BRANCH.to_string(),
        tip_oid: DEFENSIVE_BRANCH_TIP.to_string(),
        reason: Box::new(StackRejection::AncestryWalkBoundExceeded {
            descendant_oid: DEFENSIVE_BRANCH_TIP.to_string(),
            max_commits: DEFENSIVE_MAX_COMMITS,
        }),
    }
}

fn rejection_ordinal(reason: &BranchHygieneRejection) -> usize {
    match reason {
        BranchHygieneRejection::BaseRefMalformed => 0,
        BranchHygieneRejection::BaseRefUnresolved { .. } => 1,
        BranchHygieneRejection::TooManyLocalBranches { .. } => 2,
        BranchHygieneRejection::TooManyWorktrees { .. } => 3,
        BranchHygieneRejection::ScanBoundOutOfRange { .. } => 4,
        BranchHygieneRejection::BranchDetectionRefused { .. } => 5,
        BranchHygieneRejection::RefNameNotUtf8 { .. } => 6,
    }
}

#[test]
fn a_branch_tip_that_is_not_a_commit_is_unclassified_without_losing_the_report() {
    let scratch = init_repo("hygiene-tree-tip");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let diverged_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, DIVERGED_BRANCH, diverged_tip);
    let tree_oid = repo.find_commit(base_tip).unwrap().tree().unwrap().id();
    repo.reference(TREE_TIP_BRANCH_REF, tree_oid, true, REFERENCE_LOG_MESSAGE).unwrap();
    assert!(repo.find_commit(tree_oid).is_err());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), EXPECTED_TWO_BRANCHES);
    let broken = entry(&report, TREE_TIP_BRANCH);
    assert_eq!(broken.tip_oid, Some(tree_oid.to_string()));
    assert_eq!(broken.last_activity_unix_seconds, None);
    let BranchHygieneVerdict::Unclassified { reason } = &broken.verdict else {
        panic!("expected unclassified, got {:?}", broken.verdict);
    };
    let BranchUnclassifiedReason::ClassificationRefused { message } = reason else {
        panic!("expected a refusal reason, got {reason:?}");
    };
    assert!(!message.is_empty());
    assert!(matches!(
        entry(&report, DIVERGED_BRANCH).verdict,
        BranchHygieneVerdict::Diverged { .. }
    ));
}

#[test]
fn a_worktree_whose_status_cannot_be_read_reports_unavailable_without_losing_the_report() {
    let scratch = init_repo("hygiene-status-unreadable");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let index_path = scratch
        .path
        .join(GIT_ADMIN_DIR)
        .join(WORKTREE_ADMIN_DIR)
        .join(LINKED_WORKTREE_NAME)
        .join(INDEX_FILE);
    std::fs::write(&index_path, CORRUPT_INDEX_CONTENT).unwrap();
    assert!(Repository::open(&linked.worktree.path).unwrap().statuses(None).is_err());

    let records = git_engine::list_worktrees(scratch.path()).unwrap();
    assert_eq!(records.len(), EXPECTED_TOTAL_WORKTREE_RECORDS);
    assert!(
        records
            .iter()
            .any(|record| !record.prunable && record.branch_name.as_deref() == Some(LINKED_BRANCH))
    );

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let binding = entry(&report, LINKED_BRANCH).worktree.as_ref().unwrap();
    assert!(!binding.prunable);
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Unavailable);
    assert!(binding.unavailable_reason.as_deref().is_some_and(|reason| !reason.is_empty()));
    assert!(matches!(entry(&report, LINKED_BRANCH).verdict, BranchHygieneVerdict::Diverged { .. }));
}

#[test]
fn a_prunable_worktree_does_not_mask_the_live_worktree_for_the_same_branch() {
    let scratch = init_repo("hygiene-worktree-collision");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();
    check_out(&scratch, LINKED_BRANCH);
    std::fs::write(scratch.path.join(BASE_FILE), DIRTY_CONTENT).unwrap();

    let records = git_engine::list_worktrees(scratch.path()).unwrap();
    let bound = records
        .iter()
        .filter(|record| record.branch_name.as_deref() == Some(LINKED_BRANCH))
        .count();
    assert_eq!(bound, EXPECTED_WORKTREE_RECORDS_FOR_BRANCH);

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let branch = entry(&report, LINKED_BRANCH);
    assert!(branch.worktrees.len() >= EXPECTED_WORKTREE_RECORDS_FOR_BRANCH);
    assert_eq!(branch.worktrees.len(), EXPECTED_WORKTREE_RECORDS_FOR_BRANCH);
    assert_eq!(branch.worktree_paths.len(), EXPECTED_WORKTREE_RECORDS_FOR_BRANCH);
    assert_eq!(branch.worktree_dirty, Some(true));
    assert!(branch.worktrees.iter().any(|binding| binding.prunable));
    assert!(
        branch
            .worktrees
            .iter()
            .any(|binding| binding.is_main
                && binding.cleanliness == BranchWorktreeCleanliness::Dirty)
    );
    let binding = branch.worktree.as_ref().unwrap();
    assert!(!binding.prunable);
    assert!(binding.is_current);
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Dirty);
}

#[test]
fn cleanup_rejects_a_branch_advanced_after_classification() {
    let scratch = init_repo("hygiene-cleanup-stale-tip");
    let root = root_commit(&scratch.repo);
    let landed =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base =
        commit_with_files(&scratch.repo, landed, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(&scratch.repo, BASE_BRANCH, base);
    set_branch(&scratch.repo, LANDED_BRANCH, landed);
    check_out(&scratch, BASE_BRANCH);
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let classified = entry(&report, LANDED_BRANCH);
    let advanced =
        commit_with_files(&scratch.repo, landed, RIVAL_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    set_branch(&scratch.repo, LANDED_BRANCH, advanced);
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: LANDED_BRANCH.to_owned(),
        tip_oid: classified.tip_oid.clone().unwrap(),
    };
    let condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(classified.verdict.clone()),
        include_ignored: false,
    };
    let result = git_engine::cleanup_branch(
        scratch.path(),
        &candidate,
        &condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::BranchMutationRefused { .. })));
    assert_eq!(
        scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(advanced)
    );
}

#[test]
fn reachable_landed_branch_reports_commits_since_its_merge_fork() {
    let scratch = init_repo("hygiene-landed-since-fork");
    let root = root_commit(&scratch.repo);
    let main_tip =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let main_commit = scratch.repo.find_commit(main_tip).unwrap();
    let branch_commit = scratch.repo.find_commit(branch_tip).unwrap();
    let feature_blob = scratch.repo.blob(FEATURE_CONTENT.as_bytes()).unwrap();
    let mut builder = scratch.repo.treebuilder(Some(&main_commit.tree().unwrap())).unwrap();
    builder.insert(FEATURE_FILE, feature_blob, FILE_MODE).unwrap();
    let tree = scratch.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let merged = scratch
        .repo
        .commit(
            None,
            &signature,
            &signature,
            "merge feature",
            &tree,
            &[&main_commit, &branch_commit],
        )
        .unwrap();
    drop(builder);
    drop(tree);
    set_branch(&scratch.repo, BASE_BRANCH, merged);
    set_branch(&scratch.repo, LANDED_BRANCH, branch_tip);
    check_out(&scratch, BASE_BRANCH);
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    let branch = entry(&report, LANDED_BRANCH);
    assert!(matches!(branch.verdict, BranchHygieneVerdict::Landed { .. }));
    assert_eq!(branch.commits_since_fork, Some(1));
}

#[test]
fn fast_forward_landed_branch_counts_commits_from_its_reflog_creation() {
    let scratch = init_repo("hygiene-ff-landed-since-fork");
    let root = root_commit(&scratch.repo);
    set_branch(&scratch.repo, BASE_BRANCH, root);
    set_branch(&scratch.repo, LANDED_BRANCH, root);
    let first =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let second = commit_with_files(
        &scratch.repo,
        first,
        SECOND_FEATURE_MESSAGE,
        &[(SECOND_FEATURE_FILE, SECOND_FEATURE_CONTENT)],
    );
    scratch
        .repo
        .find_reference(&format!("refs/heads/{LANDED_BRANCH}"))
        .unwrap()
        .set_target(second, REFERENCE_LOG_MESSAGE)
        .unwrap();
    set_branch(&scratch.repo, WIP_BRANCH, second);
    set_branch(&scratch.repo, BASE_BRANCH, second);
    check_out(&scratch, BASE_BRANCH);

    let report = classify(&scratch);
    assert!(report.entries.len() >= 2);
    let branch = entry(&report, LANDED_BRANCH);
    assert!(matches!(branch.verdict, BranchHygieneVerdict::Landed { .. }));
    assert_eq!(branch.commits_since_fork, Some(2));
    assert_eq!(entry(&report, WIP_BRANCH).commits_since_fork, None);
}

#[test]
fn a_branch_whose_remote_was_never_configured_is_still_gone() {
    let scratch = init_repo("hygiene-gone-remote");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let branch_tip =
        commit_with_files(repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, WIP_BRANCH, branch_tip);
    let mut config = repo.config().unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.remote"), REMOTE_NAME).unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.merge"), GONE_MERGE_REF).unwrap();
    assert!(repo.find_remote(REMOTE_NAME).is_err());
    assert!(repo.find_reference(GONE_UPSTREAM_REF).is_err());

    let report = classify(&scratch);
    assert_eq!(report.entries.len(), 1);
    let entry = entry(&report, WIP_BRANCH);
    assert_eq!(entry.upstream_ref, Some(GONE_UPSTREAM_REF.to_string()));
    let BranchHygieneVerdict::Gone { upstream_ref, content, unique_content } = &entry.verdict
    else {
        panic!("expected gone, got {:?}", entry.verdict);
    };
    assert_eq!(upstream_ref, GONE_UPSTREAM_REF);
    assert!(matches!(content, BranchContentVerdict::Diverged { .. }));
    let Some(unique) = unique_content else {
        panic!("branch tip {branch_tip} is reachable from no other ref and must be unique");
    };
    assert_eq!(unique.unreachable_commit_oid, branch_tip.to_string());
}

fn verdict_ordinal(verdict: &BranchHygieneVerdict) -> usize {
    match verdict {
        BranchHygieneVerdict::Fresh => 5,
        BranchHygieneVerdict::Landed { .. } => 0,
        BranchHygieneVerdict::Superseded { .. } => 1,
        BranchHygieneVerdict::Diverged { .. } => 2,
        BranchHygieneVerdict::Gone { .. } => 3,
        BranchHygieneVerdict::Unclassified { .. } => 4,
    }
}

fn branch_hygiene_rejection_variant_count() -> usize {
    enum_variant_count(
        include_str!("../../shared-errors/src/branch_hygiene.rs"),
        "BranchHygieneRejection",
    )
}

fn branch_hygiene_verdict_variant_count() -> usize {
    enum_variant_count(
        include_str!("../../shared-types/src/branch_hygiene.rs"),
        "BranchHygieneVerdict",
    )
}

fn enum_variant_count(source: &str, name: &str) -> usize {
    let parsed = syn::parse_file(source).expect("valid source");
    let found = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("the enum exists");
    let count = found.variants.len();
    assert!(count > 0, "empty enum {name}");
    count
}

#[test]
fn cleanup_removes_a_landed_branch_while_another_worktree_has_a_paused_merge() {
    let scratch = init_repo("hygiene-cleanup-paused-sibling");
    let repo = &scratch.repo;
    let root = root_commit(repo);
    let landed_linked = commit_with_files(
        repo,
        root,
        SECOND_FEATURE_MESSAGE,
        &[(SECOND_FEATURE_FILE, SECOND_FEATURE_CONTENT)],
    );
    let landed_paused =
        commit_with_files(repo, landed_linked, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let base_tip =
        commit_with_files(repo, landed_paused, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let conflicting =
        commit_with_files(repo, root, RIVAL_MESSAGE, &[(FEATURE_FILE, RIVAL_CONTENT)]);
    set_branch(repo, BASE_BRANCH, base_tip);
    set_branch(repo, LINKED_BRANCH, landed_linked);
    set_branch(repo, PAUSED_BRANCH, landed_paused);
    set_branch(repo, CONFLICTING_BRANCH, conflicting);
    check_out(&scratch, BASE_BRANCH);
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let linked = git_engine::add_worktree(
        scratch.path(),
        LINKED_WORKTREE_NAME,
        LINKED_WORKTREE_NAME,
        LINKED_BRANCH,
        environment,
    )
    .unwrap();
    let paused = git_engine::add_worktree(
        scratch.path(),
        PAUSED_WORKTREE_NAME,
        PAUSED_WORKTREE_NAME,
        PAUSED_BRANCH,
        environment,
    )
    .unwrap();
    let outcome = git_engine::start_merge(
        &paused.worktree.path,
        CONFLICTING_REF,
        false,
        None,
        environment,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, shared_types::MergeStatus::Conflicted));
    assert_eq!(
        Repository::open(&paused.worktree.path).unwrap().state(),
        git2::RepositoryState::Merge
    );
    let report = classify(&scratch);
    assert!(!report.entries.is_empty());
    for (branch_name, tip) in [(LINKED_BRANCH, landed_linked), (PAUSED_BRANCH, landed_paused)] {
        let classified = entry(&report, branch_name);
        assert!(matches!(classified.verdict, BranchHygieneVerdict::Landed { .. }));
        let candidate = git_engine::MergeCleanupCandidate {
            branch_name: branch_name.to_owned(),
            tip_oid: tip.to_string(),
        };
        let condition = git_engine::BranchCleanupCondition::Hygiene {
            base_ref: report.base_ref.clone(),
            base_tip_oid: report.base_tip_oid.clone(),
            verdict: Box::new(classified.verdict.clone()),
            include_ignored: false,
        };
        let result =
            git_engine::cleanup_branch(scratch.path(), &candidate, &condition, environment);
        if branch_name == LINKED_BRANCH {
            let removed = result.unwrap();
            assert!(removed.branch_deleted);
            assert_eq!(removed.worktree_removed, Some(linked.worktree.path.clone()));
        } else {
            let Err(Error::BranchMutationRefused { detail, .. }) = result else {
                panic!("a branch held by a paused merge must be refused");
            };
            assert!(detail.contains(OPERATION_ACTIVE_DETAIL), "{detail}");
        }
    }
    assert!(repo.find_branch(LINKED_BRANCH, git2::BranchType::Local).is_err());
    assert!(repo.find_branch(PAUSED_BRANCH, git2::BranchType::Local).is_ok());
    assert!(std::path::Path::new(&paused.worktree.path).is_dir());
    assert_eq!(
        Repository::open(&paused.worktree.path).unwrap().state(),
        git2::RepositoryState::Merge
    );
}
