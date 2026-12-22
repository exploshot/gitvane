use crate::checkout_filters::PROCESS_FILTER;
use crate::common;

use std::collections::BTreeSet;

use common::{ScratchRepo, commit_with_files, init_repo, test_signature};
use git_engine::BranchHygieneLimits;
use git2::{Oid, Repository, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{
    BranchContentEquivalence, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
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
const LINKED_BRANCH: &str = "wip/linked";
const FRESH_BRANCH: &str = "wip/fresh";
const LINKED_WORKTREE_NAME: &str = "linked";
const EXPECTED_VERDICT_BRANCHES: usize = 6;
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
const GONE_MERGE_REF: &str = "refs/heads/wip/feature";
const GIT_ADMIN_DIR: &str = ".git";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const INDEX_FILE: &str = "index";
const CORRUPT_INDEX_CONTENT: &[u8] = b"not a git index";
const EXPECTED_TOTAL_WORKTREE_RECORDS: usize = 2;
const EXPECTED_WORKTREE_RECORDS_FOR_BRANCH: usize = 2;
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

fn root_commit(repo: &Repository) -> Oid {
    let blob = repo.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(BASE_FILE, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, "root", &tree, &[]).unwrap()
}

fn commit_removing_file(repo: &Repository, parent: Oid, message: &str, path: &str) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let mut builder = repo.treebuilder(Some(&parent_commit.tree().unwrap())).unwrap();
    builder.remove(path).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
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

fn entry<'a>(report: &'a BranchHygieneReport, branch_name: &str) -> &'a BranchHygieneEntry {
    assert!(!report.entries.is_empty(), "report classified no branches");
    report.entries.iter().find(|entry| entry.branch_name == branch_name).unwrap()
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

#[test]
fn worktree_cleanliness_matches_stock_git_status() {
    const FILTERED_FILE: &str = "text.up";
    const PROCESSED_FILE: &str = "text.low";
    const PROCESS_SCRIPT: &str = "filter.py";
    const SETUP: &str = r#"set -e
common=$(git rev-parse --git-common-dir)
mkdir -p "$common/info"
config() { git config "filter.lower.$1" "$2"; }
commit() { git -c user.name=t -c user.email=t@example.test "$@" commit -q --allow-empty -m m; }
nest() { git init -q sub; commit -C sub; git add sub; commit; }
wide() { python3 -c "import sys
text = open('feature.txt', encoding=sys.argv[1]).read().replace(*sys.argv[2:])
open('feature.txt', 'w', encoding='utf-16').write(text)" "$@"; }
"#;
    let scenarios = [
        "true",
        "printf 'feature\\n' > text.up",
        "printf 'another\\n' > text.up",
        "printf 'FEATURE\\n' > feature.txt",
        "touch -t 200001010000 feature.txt",
        "chmod +x feature.txt",
        "rm feature.txt && ln -s base.txt feature.txt",
        "echo more >> feature.txt && git add feature.txt",
        "echo new > new.txt && git add -N new.txt",
        "git init -q nested",
        "git update-index --assume-unchanged feature.txt && rm feature.txt",
        "git update-index --skip-worktree feature.txt && rm feature.txt",
        "mkdir foo && git init -q foo/nested",
        "printf '*\\n' > \"$common/rules\" && ln -s \"$common/rules\" .gitignore",
        "config process \"python3 '$common/filter.py'\" && printf 'FEATURE\\n' > text.low",
        "config process \"python3 '$common/filter.py'\" && printf 'another\\n' > text.low",
        "config process false && config required true && touch -t 200001010000 text.low",
        "config clean 'echo broken >&2; exit 1' && touch -t 200001010000 text.low",
        "config clean 'exit 1' && config required true && touch -t 200001010000 text.low",
        "nest",
        "nest; echo new > sub/new.txt",
        "nest; commit -C sub",
        "nest; rm -rf sub",
        "nest; git update-index --skip-worktree sub && rm -rf sub",
        "git config core.sparseCheckout true && git update-index --skip-worktree feature.txt \
         && echo more >> feature.txt",
        "echo 'feature.txt working-tree-encoding=UTF-16LE-BOM' > \"$common/info/attributes\" \
         && wide utf-8 a a && git add feature.txt && touch -t 200001010000 feature.txt",
        "echo 'feature.txt working-tree-encoding=UTF-16LE-BOM' > \"$common/info/attributes\" \
         && wide utf-8 a a && git add feature.txt && wide utf-16 e x",
    ];
    let mut dirty = 0;
    let mut unavailable = 0;
    for (index, scenario) in scenarios.iter().enumerate() {
        let scratch = init_repo(&format!("hygiene-stock-status-{index}"));
        let repo = &scratch.repo;
        repo.config().unwrap().set_str("filter.upper.clean", "tr a-z A-Z").unwrap();
        let root = root_commit(repo);
        let base_tip = commit_with_files(repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
        let files = [
            (".gitattributes", "*.up filter=upper\n*.low filter=lower\n"),
            (FILTERED_FILE, "FEATURE\n"),
            (PROCESSED_FILE, "feature\n"),
            (FEATURE_FILE, FEATURE_CONTENT),
        ];
        let branch_tip = commit_with_files(repo, root, FEATURE_MESSAGE, &files);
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
        std::fs::write(repo.path().join(PROCESS_SCRIPT), PROCESS_FILTER).unwrap();
        let run = |program: &str, arguments: &[&str]| {
            std::process::Command::new(program)
                .args(arguments)
                .current_dir(&linked.worktree.path)
                .output()
                .unwrap()
        };
        let prepared = run("sh", &["-c", &format!("{SETUP}{scenario}")]);
        assert!(prepared.status.success(), "{scenario}: {prepared:?}");
        let report = classify(&scratch);
        let cleanliness = entry(&report, LINKED_BRANCH).worktree.as_ref().unwrap().cleanliness;
        let stock = run("git", &["status", "--porcelain", "--untracked-files=all"]);
        let expected = if !stock.status.success() {
            unavailable += 1;
            BranchWorktreeCleanliness::Unavailable
        } else if stock.stdout.is_empty() {
            BranchWorktreeCleanliness::Clean
        } else {
            dirty += 1;
            BranchWorktreeCleanliness::Dirty
        };
        assert_eq!(cleanliness, expected, "{scenario}");
    }
    assert!(unavailable > 0 && dirty > 0 && dirty + unavailable < scenarios.len());
}
