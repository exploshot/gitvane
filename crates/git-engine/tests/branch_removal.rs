use crate::common;

use std::path::Path;

use common::{enum_variant_count, scratch_repo_path, test_signature};
use git_engine::{
    BRANCH_REMOVAL_BACKUP_REF_PREFIX, BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH,
    delete_branch_if_tip, remove_branch_and_worktree, remove_branch_and_worktree_with,
    undo_branch_removal,
};
use git2::{Oid, Repository};
use shared_errors::{BranchRemovalRejection, BranchVerdictKind, Error};
use shared_types::{
    BranchContentEquivalence, BranchContentVerdict, BranchDivergedEvidence,
    BranchGoneUniqueContentEvidence, BranchHygieneVerdict, BranchLandedEvidence,
    BranchRemovalRequest, BranchSupersededEvidence, BranchUnclassifiedReason, WorktreeLockRequest,
};

const FILE_MODE: i32 = 0o100_644;
const BASE_BRANCH: &str = "main";
const HEAD_BASE_REF: &str = "HEAD";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const BASE_FILE: &str = "base.txt";
const BASE_CONTENT: &str = "base\n";
const LANDED_BRANCH: &str = "wip/landed";
const SUPERSEDED_BRANCH: &str = "wip/superseded";
const DIRTY_BRANCH: &str = "wip/dirty";
const LOCKED_BRANCH: &str = "wip/locked";
const CURRENT_BRANCH: &str = "wip/current";
const DIVERGED_BRANCH: &str = "wip/diverged";
const UNCLASSIFIED_BRANCH: &str = "wip/unclassified";
const RETENTION_BRANCH: &str = "wip/retention";
const MISMATCH_BRANCH: &str = "wip/mismatch";
const CLEAN_WORKTREE_BRANCH: &str = "wip/clean-worktree";
const FRESH_BRANCH: &str = "wip/fresh-worktree";
const MISSING_BRANCH: &str = "wip/missing";
const MISSING_BASE_REF: &str = "no-such-base";
const EMPTY_BASE_REF: &str = "";
const STALE_TIP_OID: &str = "0000000000000000000000000000000000000000";
const WORKTREE_NAME: &str = "removal-worktree";
const WORKTREE_PATH: &str = "removal-worktree";
const DIRTY_FILE: &str = "dirty.txt";
const DIRTY_CONTENT: &str = "uncommitted\n";
const LOCK_REASON: &str = "held for a branch removal fixture";
const RETENTION_ROUNDS: usize = BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH + 1;
const NO_DELAY_BRANCH: &str = "wip/no-delay";
const BACKUP_COLLISION_BRANCH: &str = "wip/backup-collision";
const BACKUP_LOCK_BRANCH: &str = "wip/backup-lock";
const MALFORMED_BACKUP_BRANCH: &str = "wip/malformed-backup";
const MALFORMED_BACKUP_SUFFIX: &str = "not-a-sequence";
const MAX_BACKUP_SEQUENCE: u128 = u128::MAX;
const FIRST_BACKUP_SEQUENCE: u128 = 0;
const PROBE_BACKUP_SEQUENCE: u128 = 1;
const SEEDED_BACKUP_REFS: usize = 1;
const BACKUP_REF_LOCK_SUFFIX: &str = ".lock";
const BACKUP_LOCK_CONTENT: &str = "held by a concurrent branch removal fixture\n";
const SEEDED_BACKUP_MESSAGE: &str = "gitvane fixture: seeded branch removal backup";
const BASE_BRANCH_MESSAGE: &str = "gitvane fixture: advance the base branch";
const FEATURE_FILE: &str = "feature.txt";
const FEATURE_CONTENT: &str = "feature\n";
const FOLLOWUP_FILE: &str = "feature_fix.txt";
const FOLLOWUP_CONTENT: &str = "fix\n";
const OTHER_FILE: &str = "other.txt";
const OTHER_CONTENT: &str = "other\n";
const UNIQUE_FILE: &str = "unique.txt";
const UNIQUE_CONTENT: &str = "unique\n";
const FEATURE_MESSAGE: &str = "add feature";
const AMENDED_MESSAGE: &str = "add feature and follow-up fix";
const OTHER_MESSAGE: &str = "add other";
const NO_BACKUP_REFS: usize = 0;
const REMOTE_NAME: &str = "origin";
const GONE_UNIQUE_BRANCH: &str = "wip/gone-unique";
const GONE_REACHABLE_BRANCH: &str = "wip/gone-reachable";
const GONE_REACHABLE_MIRROR_BRANCH: &str = "wip/gone-reachable-mirror";
const ADVANCED_BRANCH: &str = "wip/advanced-after-backup";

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

struct History {
    fork: Oid,
    base_tip: Oid,
    branch_tip: Oid,
}

fn diverged_history(scratch: &ScratchRepo, branch_name: &str) -> History {
    let repo = &scratch.repo;
    let fork = root_commit(repo);
    let base_tip = commit_with_files(repo, fork, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, fork, FEATURE_MESSAGE, &[(UNIQUE_FILE, UNIQUE_CONTENT)]);
    checkout_main(scratch, base_tip);
    set_branch(repo, branch_name, branch_tip);
    History { fork, base_tip, branch_tip }
}

fn superseded_history(scratch: &ScratchRepo, branch_name: &str) -> History {
    let repo = &scratch.repo;
    let fork = root_commit(repo);
    let replayed = commit_with_files(
        repo,
        fork,
        AMENDED_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT), (FOLLOWUP_FILE, FOLLOWUP_CONTENT)],
    );
    let base_tip = commit_with_files(repo, replayed, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let branch_tip =
        commit_with_files(repo, fork, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    checkout_main(scratch, base_tip);
    set_branch(repo, branch_name, branch_tip);
    History { fork, base_tip, branch_tip }
}

fn set_branch(repo: &Repository, name: &str, tip: Oid) {
    let commit = repo.find_commit(tip).unwrap();
    repo.branch(name, &commit, true).unwrap();
}

fn checkout_main(scratch: &ScratchRepo, tip: Oid) {
    let base_ref = format!("refs/heads/{BASE_BRANCH}");
    scratch.repo.reference(&base_ref, tip, true, BASE_BRANCH_MESSAGE).unwrap();
    scratch.repo.set_head(&base_ref).unwrap();
    scratch.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
}

fn configure_gone_upstream(repo: &Repository, branch_name: &str) {
    let mut config = repo.config().unwrap();
    config.set_str(&format!("branch.{branch_name}.remote"), REMOTE_NAME).unwrap();
    config
        .set_str(&format!("branch.{branch_name}.merge"), &format!("refs/heads/{branch_name}"))
        .unwrap();
}

fn gone_upstream_ref(branch_name: &str) -> String {
    format!("refs/remotes/{REMOTE_NAME}/{branch_name}")
}

fn landed_verdict(base_tip: Oid) -> BranchHygieneVerdict {
    BranchHygieneVerdict::Landed {
        evidence: BranchLandedEvidence {
            equivalence: BranchContentEquivalence::Reachable,
            base_tip_oid: base_tip.to_string(),
            matched: Vec::new(),
        },
    }
}

fn superseded_verdict(base_tip: Oid, fork: Oid) -> BranchHygieneVerdict {
    BranchHygieneVerdict::Superseded {
        evidence: BranchSupersededEvidence {
            base_tip_oid: base_tip.to_string(),
            fork_oid: fork.to_string(),
            matched: Vec::new(),
            unmatched_branch_commits: Vec::new(),
            superseded_paths: Vec::new(),
            superseding_base_commits: Vec::new(),
        },
    }
}

fn diverged_verdict() -> BranchHygieneVerdict {
    BranchHygieneVerdict::Diverged {
        evidence: BranchDivergedEvidence {
            fork_oid: None,
            branch_commits_since_fork: Vec::new(),
            branch_paths_since_fork: Vec::new(),
            unmerged_paths: Vec::new(),
            conflicting_paths: Vec::new(),
        },
    }
}

fn gone_verdict(upstream_ref: &str, unique_content: Option<Oid>) -> BranchHygieneVerdict {
    BranchHygieneVerdict::Gone {
        upstream_ref: upstream_ref.to_string(),
        content: BranchContentVerdict::Diverged {
            evidence: BranchDivergedEvidence {
                fork_oid: None,
                branch_commits_since_fork: Vec::new(),
                branch_paths_since_fork: Vec::new(),
                unmerged_paths: Vec::new(),
                conflicting_paths: Vec::new(),
            },
        },
        unique_content: unique_content
            .map(|tip| BranchGoneUniqueContentEvidence { unreachable_commit_oid: tip.to_string() }),
    }
}

fn unclassified_verdict() -> BranchHygieneVerdict {
    BranchHygieneVerdict::Unclassified {
        reason: BranchUnclassifiedReason::ClassificationRefused {
            message: "fixture-only unclassified verdict".to_string(),
        },
    }
}

fn removal_request(
    branch_name: &str,
    tip: Oid,
    verdict: BranchHygieneVerdict,
) -> BranchRemovalRequest {
    BranchRemovalRequest {
        branch_name: branch_name.to_string(),
        observed_tip_oid: tip.to_string(),
        observed_verdict: verdict,
    }
}

fn lock_request(worktree_path: &str) -> WorktreeLockRequest {
    WorktreeLockRequest {
        worktree_path: worktree_path.to_string(),
        locked: true,
        reason: Some(LOCK_REASON.to_string()),
    }
}

fn rejection(error: Error) -> BranchRemovalRejection {
    match error {
        Error::BranchRemoval { reason } => *reason,
        other => panic!("expected a branch removal rejection, got {other:?}"),
    }
}

fn rejection_ordinal(reason: &BranchRemovalRejection) -> usize {
    match reason {
        BranchRemovalRejection::BaseRefMalformed => 0,
        BranchRemovalRejection::BaseRefUnresolved { .. } => 1,
        BranchRemovalRejection::BranchNotFound { .. } => 2,
        BranchRemovalRejection::BranchIsBaseRef { .. } => 3,
        BranchRemovalRejection::ClassificationStale { .. } => 4,
        BranchRemovalRejection::BranchCheckedOut { .. } => 5,
        BranchRemovalRejection::WorktreeDirty { .. } => 6,
        BranchRemovalRejection::WorktreeLocked { .. } => 7,
        BranchRemovalRejection::VerdictDiverged { .. } => 8,
        BranchRemovalRejection::VerdictUnclassified { .. } => 9,
        BranchRemovalRejection::GoneBranchHasUniqueContent { .. } => 10,
        BranchRemovalRejection::VerdictMismatch { .. } => 11,
        BranchRemovalRejection::BackupNotFound { .. } => 12,
        BranchRemovalRejection::BranchAlreadyExists { .. } => 13,
        BranchRemovalRejection::BackupRefCollision { .. } => 14,
    }
}

fn verdict_mismatch(error: Error) -> (String, String, BranchVerdictKind, BranchVerdictKind) {
    match rejection(error) {
        BranchRemovalRejection::VerdictMismatch {
            branch_name,
            tip_oid,
            observed_verdict,
            recomputed_verdict,
        } => (branch_name, tip_oid, observed_verdict, recomputed_verdict),
        other => panic!("expected a verdict mismatch rejection, got {other:?}"),
    }
}

fn branch_removal_rejection_variant_count() -> usize {
    enum_variant_count(
        include_str!("../../shared-errors/src/branch_removal.rs"),
        "BranchRemovalRejection",
    )
}

fn backup_ref_count(repo: &Repository, branch_name: &str) -> usize {
    let glob = format!("{BRANCH_REMOVAL_BACKUP_REF_PREFIX}{branch_name}/*");
    repo.references_glob(&glob).unwrap().count()
}

fn backup_ref_name_for(branch_name: &str, sequence: u128) -> String {
    format!("{BRANCH_REMOVAL_BACKUP_REF_PREFIX}{branch_name}/{sequence}")
}

fn seed_backup_ref(repo: &Repository, branch_name: &str, sequence: u128, tip: Oid) -> String {
    let ref_name = backup_ref_name_for(branch_name, sequence);
    repo.reference(&ref_name, tip, false, SEEDED_BACKUP_MESSAGE).unwrap();
    ref_name
}

fn seed_malformed_backup_ref(repo: &Repository, branch_name: &str, tip: Oid) -> String {
    let ref_name =
        format!("{BRANCH_REMOVAL_BACKUP_REF_PREFIX}{branch_name}/{MALFORMED_BACKUP_SUFFIX}");
    repo.reference(&ref_name, tip, false, SEEDED_BACKUP_MESSAGE).unwrap();
    ref_name
}

#[test]
fn undo_refuses_a_malformed_backup_ref() {
    let scratch = init_repo("removal-malformed-backup-undo");
    let tip = root_commit(&scratch.repo);
    checkout_main(&scratch, tip);
    let ref_name = seed_malformed_backup_ref(&scratch.repo, MALFORMED_BACKUP_BRANCH, tip);

    let error = undo_branch_removal(scratch.path(), MALFORMED_BACKUP_BRANCH).unwrap_err();
    assert_eq!(error.code(), "branch_removal_backup_ref_malformed");
    assert!(error.to_string().contains(&ref_name));
}

#[test]
fn removal_refuses_a_malformed_backup_ref_before_deleting_the_branch() {
    let scratch = init_repo("removal-malformed-backup-removal");
    let tip = root_commit(&scratch.repo);
    checkout_main(&scratch, tip);
    set_branch(&scratch.repo, MALFORMED_BACKUP_BRANCH, tip);
    let ref_name = seed_malformed_backup_ref(&scratch.repo, MALFORMED_BACKUP_BRANCH, tip);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(MALFORMED_BACKUP_BRANCH, tip, landed_verdict(tip)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert_eq!(error.code(), "branch_removal_backup_ref_malformed");
    assert!(error.to_string().contains(&ref_name));
    assert!(scratch.repo.find_branch(MALFORMED_BACKUP_BRANCH, git2::BranchType::Local).is_ok());
}

fn assert_backup_glob_populates(repo: &Repository, branch_name: &str, tip: Oid) {
    seed_backup_ref(repo, branch_name, PROBE_BACKUP_SEQUENCE, tip);
    assert_eq!(backup_ref_count(repo, branch_name), SEEDED_BACKUP_REFS);
}

fn backup_ref_lock_path(
    repo: &Repository,
    branch_name: &str,
    sequence: u128,
) -> std::path::PathBuf {
    let ref_name = backup_ref_name_for(branch_name, sequence);
    repo.path().join(format!("{ref_name}{BACKUP_REF_LOCK_SUFFIX}"))
}

fn exhausted_sequence_backup_collision() -> (BranchRemovalRejection, String) {
    let scratch = init_repo("removal-backup-ref-collision");
    let root = root_commit(&scratch.repo);
    let tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    checkout_main(&scratch, tip);
    set_branch(&scratch.repo, BACKUP_COLLISION_BRANCH, tip);
    let seeded = seed_backup_ref(&scratch.repo, BACKUP_COLLISION_BRANCH, MAX_BACKUP_SEQUENCE, root);
    assert_eq!(backup_ref_count(&scratch.repo, BACKUP_COLLISION_BRANCH), SEEDED_BACKUP_REFS);

    let reason = rejection(
        remove_branch_and_worktree(
            scratch.path(),
            BASE_BRANCH,
            &removal_request(BACKUP_COLLISION_BRANCH, tip, landed_verdict(tip)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    );

    let survivor =
        scratch.repo.find_branch(BACKUP_COLLISION_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(survivor.get().target(), Some(tip));
    let preserved = scratch.repo.find_reference(&seeded).unwrap();
    assert_eq!(preserved.target(), Some(root));
    assert_eq!(backup_ref_count(&scratch.repo, BACKUP_COLLISION_BRANCH), SEEDED_BACKUP_REFS);
    (reason, seeded)
}

#[test]
fn every_branch_removal_rejection_variant_is_reachable_from_a_fixture() {
    let mut reasons = Vec::new();

    let malformed = init_repo("removal-malformed-base");
    let malformed_root = root_commit(&malformed.repo);
    checkout_main(&malformed, malformed_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            malformed.path(),
            EMPTY_BASE_REF,
            &removal_request(LANDED_BRANCH, malformed_root, landed_verdict(malformed_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let unresolved = init_repo("removal-unresolved-base");
    let unresolved_root = root_commit(&unresolved.repo);
    checkout_main(&unresolved, unresolved_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            unresolved.path(),
            MISSING_BASE_REF,
            &removal_request(LANDED_BRANCH, unresolved_root, landed_verdict(unresolved_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let not_found = init_repo("removal-branch-not-found");
    let not_found_root = root_commit(&not_found.repo);
    checkout_main(&not_found, not_found_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            not_found.path(),
            BASE_BRANCH,
            &removal_request(MISSING_BRANCH, not_found_root, landed_verdict(not_found_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let is_base = init_repo("removal-branch-is-base");
    let is_base_root = root_commit(&is_base.repo);
    checkout_main(&is_base, is_base_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            is_base.path(),
            BASE_BRANCH,
            &removal_request(BASE_BRANCH, is_base_root, landed_verdict(is_base_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let stale = init_repo("removal-stale-classification");
    let stale_root = root_commit(&stale.repo);
    checkout_main(&stale, stale_root);
    set_branch(&stale.repo, LANDED_BRANCH, stale_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            stale.path(),
            BASE_BRANCH,
            &BranchRemovalRequest {
                branch_name: LANDED_BRANCH.to_string(),
                observed_tip_oid: STALE_TIP_OID.to_string(),
                observed_verdict: landed_verdict(stale_root),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let checked_out = init_repo("removal-branch-checked-out");
    let checked_out_root = root_commit(&checked_out.repo);
    checkout_main(&checked_out, checked_out_root);
    let checked_out_state = git_engine::add_worktree(
        checked_out.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        CURRENT_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checked_out_worktree_path = checked_out_state.worktree.path;
    let checked_out_tip = checked_out_root;
    reasons.push(rejection(
        remove_branch_and_worktree(
            &checked_out_worktree_path,
            BASE_BRANCH,
            &removal_request(CURRENT_BRANCH, checked_out_tip, landed_verdict(checked_out_tip)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let dirty = init_repo("removal-worktree-dirty");
    let dirty_root = root_commit(&dirty.repo);
    checkout_main(&dirty, dirty_root);
    let dirty_state = git_engine::add_worktree(
        dirty.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        DIRTY_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(Path::new(&dirty_state.worktree.path).join(DIRTY_FILE), DIRTY_CONTENT).unwrap();
    reasons.push(rejection(
        remove_branch_and_worktree(
            dirty.path(),
            BASE_BRANCH,
            &removal_request(DIRTY_BRANCH, dirty_root, landed_verdict(dirty_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let locked = init_repo("removal-worktree-locked");
    let locked_root = root_commit(&locked.repo);
    checkout_main(&locked, locked_root);
    let locked_state = git_engine::add_worktree(
        locked.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        LOCKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    git_engine::set_worktree_lock(locked.path(), &lock_request(&locked_state.worktree.path))
        .unwrap();
    reasons.push(rejection(
        remove_branch_and_worktree(
            locked.path(),
            BASE_BRANCH,
            &removal_request(LOCKED_BRANCH, locked_root, landed_verdict(locked_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let diverged = init_repo("removal-verdict-diverged");
    let diverged_root = root_commit(&diverged.repo);
    checkout_main(&diverged, diverged_root);
    set_branch(&diverged.repo, DIVERGED_BRANCH, diverged_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            diverged.path(),
            BASE_BRANCH,
            &removal_request(DIVERGED_BRANCH, diverged_root, diverged_verdict()),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let unclassified = init_repo("removal-verdict-unclassified");
    let unclassified_root = root_commit(&unclassified.repo);
    checkout_main(&unclassified, unclassified_root);
    set_branch(&unclassified.repo, UNCLASSIFIED_BRANCH, unclassified_root);
    reasons.push(rejection(
        remove_branch_and_worktree(
            unclassified.path(),
            BASE_BRANCH,
            &removal_request(UNCLASSIFIED_BRANCH, unclassified_root, unclassified_verdict()),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let gone_unique = init_repo("removal-verdict-gone-unique-content");
    let gone_unique_history = diverged_history(&gone_unique, GONE_UNIQUE_BRANCH);
    configure_gone_upstream(&gone_unique.repo, GONE_UNIQUE_BRANCH);
    reasons.push(rejection(
        remove_branch_and_worktree(
            gone_unique.path(),
            BASE_BRANCH,
            &removal_request(
                GONE_UNIQUE_BRANCH,
                gone_unique_history.branch_tip,
                gone_verdict(&gone_upstream_ref(GONE_UNIQUE_BRANCH), None),
            ),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let mismatch = init_repo("removal-verdict-mismatch");
    let mismatch_history = diverged_history(&mismatch, MISMATCH_BRANCH);
    reasons.push(rejection(
        remove_branch_and_worktree(
            mismatch.path(),
            BASE_BRANCH,
            &removal_request(
                MISMATCH_BRANCH,
                mismatch_history.branch_tip,
                landed_verdict(mismatch_history.base_tip),
            ),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    ));

    let no_backup = init_repo("removal-undo-no-backup");
    let no_backup_root = root_commit(&no_backup.repo);
    checkout_main(&no_backup, no_backup_root);
    reasons.push(rejection(undo_branch_removal(no_backup.path(), MISSING_BRANCH).unwrap_err()));

    let already_exists = init_repo("removal-undo-already-exists");
    let already_exists_root = root_commit(&already_exists.repo);
    checkout_main(&already_exists, already_exists_root);
    set_branch(&already_exists.repo, LANDED_BRANCH, already_exists_root);
    remove_branch_and_worktree(
        already_exists.path(),
        BASE_BRANCH,
        &removal_request(LANDED_BRANCH, already_exists_root, landed_verdict(already_exists_root)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    set_branch(&already_exists.repo, LANDED_BRANCH, already_exists_root);
    reasons.push(rejection(undo_branch_removal(already_exists.path(), LANDED_BRANCH).unwrap_err()));

    reasons.push(exhausted_sequence_backup_collision().0);

    assert_eq!(
        reasons.len(),
        branch_removal_rejection_variant_count(),
        "one fixture per rejection variant"
    );
    let ordinals: std::collections::BTreeSet<usize> =
        reasons.iter().map(rejection_ordinal).collect();
    assert_eq!(ordinals.len(), reasons.len(), "each fixture must reach a distinct variant");
    assert_eq!(
        ordinals.len(),
        branch_removal_rejection_variant_count(),
        "every rejection variant must be reachable from a fixture"
    );
}

#[test]
fn a_landed_branch_with_no_worktree_is_removed_and_can_be_undone() {
    let scratch = init_repo("removal-landed-no-worktree");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    set_branch(&scratch.repo, LANDED_BRANCH, root);

    let outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(LANDED_BRANCH, root, landed_verdict(root)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.branch_name, LANDED_BRANCH);
    assert_eq!(outcome.removed_worktree_path, None);
    assert!(scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).is_err());
    assert_eq!(backup_ref_count(&scratch.repo, LANDED_BRANCH), 1);

    let undone = undo_branch_removal(scratch.path(), LANDED_BRANCH).unwrap();
    assert_eq!(undone.branch_name, LANDED_BRANCH);
    assert_eq!(undone.restored_tip_oid, root.to_string());
    let restored = scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(restored.get().target(), Some(root));
}

#[test]
fn branch_advanced_after_backup_survives_conditional_delete() {
    let scratch = init_repo("removal-advanced-after-backup");
    let backed_up_tip = root_commit(&scratch.repo);
    checkout_main(&scratch, backed_up_tip);
    set_branch(&scratch.repo, ADVANCED_BRANCH, backed_up_tip);
    let backup_ref =
        seed_backup_ref(&scratch.repo, ADVANCED_BRANCH, FIRST_BACKUP_SEQUENCE, backed_up_tip);
    let advanced_tip = commit_with_files(
        &scratch.repo,
        backed_up_tip,
        FEATURE_MESSAGE,
        &[(FEATURE_FILE, FEATURE_CONTENT)],
    );
    set_branch(&scratch.repo, ADVANCED_BRANCH, advanced_tip);

    let error = delete_branch_if_tip(
        scratch.path(),
        ADVANCED_BRANCH,
        backed_up_tip,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(
        rejection(error),
        BranchRemovalRejection::ClassificationStale {
            branch_name,
            observed_tip_oid,
            current_tip_oid,
        } if branch_name == ADVANCED_BRANCH
            && observed_tip_oid == backed_up_tip.to_string()
            && current_tip_oid == advanced_tip.to_string()
    ));
    assert_eq!(
        scratch.repo.find_branch(ADVANCED_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(advanced_tip)
    );
    assert_eq!(scratch.repo.find_reference(&backup_ref).unwrap().target(), Some(backed_up_tip));
}

#[test]
fn a_landed_branch_with_a_clean_worktree_removes_both_together() {
    let scratch = init_repo("removal-landed-with-worktree");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        CLEAN_WORKTREE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let base_tip =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    checkout_main(&scratch, base_tip);

    let outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(CLEAN_WORKTREE_BRANCH, root, landed_verdict(root)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(CLEAN_WORKTREE_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn a_fresh_branch_cannot_advance_during_its_worktree_removal() {
    let scratch = init_repo("removal-fresh-concurrent-tip");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let advanced_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let branch_ref = format!("refs/heads/{FRESH_BRANCH}");
    let mut advance_result = None;

    let outcome = remove_branch_and_worktree_with(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        || {
            let mut reference = scratch.repo.find_reference(&branch_ref).unwrap();
            advance_result = Some(
                reference
                    .set_target(advanced_tip, BASE_BRANCH_MESSAGE)
                    .map(|_| ())
                    .map_err(|error| error.code()),
            );
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(advance_result, Some(Err(git2::ErrorCode::Locked)));
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).is_err());
    assert_eq!(scratch.repo.find_reference(&outcome.backup_ref).unwrap().target(), Some(root));
}

#[test]
fn a_fresh_branch_cannot_lose_base_tip_equality_during_worktree_removal() {
    let scratch = init_repo("removal-fresh-concurrent-base-tip");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let advanced_base =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    let base_ref = format!("refs/heads/{BASE_BRANCH}");
    let mut advance_result = None;

    let outcome = remove_branch_and_worktree_with(
        scratch.path(),
        HEAD_BASE_REF,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        || {
            let mut reference = scratch.repo.find_reference(&base_ref).unwrap();
            advance_result = Some(
                reference
                    .set_target(advanced_base, BASE_BRANCH_MESSAGE)
                    .map(|_| ())
                    .map_err(|error| error.code()),
            );
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(advance_result, Some(Err(git2::ErrorCode::Locked)));
    assert_eq!(scratch.repo.find_reference(&base_ref).unwrap().target(), Some(root));
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).is_err());
    assert_eq!(scratch.repo.find_reference(&outcome.backup_ref).unwrap().target(), Some(root));
}

#[test]
fn a_repository_operation_refuses_fresh_removal_before_worktree_or_backup_changes() {
    let scratch = init_repo("removal-fresh-repository-operation");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(scratch.repo.path().join(MERGE_HEAD_FILE), root.to_string()).unwrap();
    assert_eq!(scratch.repo.state(), git2::RepositoryState::Merge);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
    assert_eq!(backup_ref_count(&scratch.repo, FRESH_BRANCH), NO_BACKUP_REFS);
}

#[test]
fn a_post_removal_branch_refusal_reports_the_removed_worktree() {
    let scratch = init_repo("removal-fresh-partial-refusal");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let branch_ref = format!("refs/heads/{FRESH_BRANCH}");

    let error = remove_branch_and_worktree_with(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        || {
            let linked_repo = Repository::open(&state.worktree.path).unwrap();
            linked_repo.set_head_detached(root).unwrap();
            scratch.repo.set_head(&branch_ref).unwrap();
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::WorktreeRemovalPartiallySucceeded {
            worktree_path,
            branch_name,
            ..
        } if worktree_path == state.worktree.path
            && branch_name == FRESH_BRANCH
    ));
    assert!(!Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}

#[test]
fn a_fresh_verdict_is_refused_when_the_base_tip_moves() {
    let scratch = init_repo("removal-fresh-base-moved");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let base_tip =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    checkout_main(&scratch, base_tip);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    let (branch_name, tip_oid, observed, recomputed) = verdict_mismatch(error);
    assert_eq!(branch_name, FRESH_BRANCH);
    assert_eq!(tip_oid, root.to_string());
    assert_eq!(observed, BranchVerdictKind::Fresh);
    assert_eq!(recomputed, BranchVerdictKind::Landed);
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}

#[test]
fn a_landed_branch_with_an_ignored_only_worktree_is_removed() {
    let scratch = init_repo("removal-landed-ignored-worktree");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    std::fs::write(scratch.repo.path().join("info/exclude"), "build-output/\n").unwrap();
    let state = git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        CLEAN_WORKTREE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let base_tip =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    checkout_main(&scratch, base_tip);
    let ignored = Path::new(&state.worktree.path).join("build-output");
    std::fs::create_dir(&ignored).unwrap();
    std::fs::write(ignored.join("artifact"), b"build output").unwrap();

    let outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(CLEAN_WORKTREE_BRANCH, root, landed_verdict(root)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(CLEAN_WORKTREE_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn a_branch_that_recomputes_as_superseded_is_removed() {
    let scratch = init_repo("removal-superseded-classified");
    let history = superseded_history(&scratch, SUPERSEDED_BRANCH);

    let outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(
            SUPERSEDED_BRANCH,
            history.branch_tip,
            superseded_verdict(history.base_tip, history.fork),
        ),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.branch_name, SUPERSEDED_BRANCH);
    assert_eq!(outcome.removed_worktree_path, None);
    assert!(scratch.repo.find_branch(SUPERSEDED_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn supplying_landed_for_a_diverged_branch_with_an_unmoved_tip_is_refused() {
    let scratch = init_repo("removal-mismatch-landed-for-diverged");
    let history = diverged_history(&scratch, DIVERGED_BRANCH);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(DIVERGED_BRANCH, history.branch_tip, landed_verdict(history.base_tip)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    let (branch_name, tip_oid, observed, recomputed) = verdict_mismatch(error);
    assert_eq!(branch_name, DIVERGED_BRANCH);
    assert_eq!(tip_oid, history.branch_tip.to_string());
    assert_eq!(observed, BranchVerdictKind::Landed);
    assert_eq!(recomputed, BranchVerdictKind::Diverged);
    let survivor = scratch.repo.find_branch(DIVERGED_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(survivor.get().target(), Some(history.branch_tip));
    assert_eq!(backup_ref_count(&scratch.repo, DIVERGED_BRANCH), NO_BACKUP_REFS);
    assert_backup_glob_populates(&scratch.repo, DIVERGED_BRANCH, history.branch_tip);
}

#[test]
fn supplying_superseded_for_a_landed_branch_is_refused() {
    let scratch = init_repo("removal-mismatch-superseded-for-landed");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    set_branch(&scratch.repo, LANDED_BRANCH, root);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(LANDED_BRANCH, root, superseded_verdict(root, root)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    let (branch_name, tip_oid, observed, recomputed) = verdict_mismatch(error);
    assert_eq!(branch_name, LANDED_BRANCH);
    assert_eq!(tip_oid, root.to_string());
    assert_eq!(observed, BranchVerdictKind::Superseded);
    assert_eq!(recomputed, BranchVerdictKind::Landed);
    let survivor = scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(survivor.get().target(), Some(root));
    assert_eq!(backup_ref_count(&scratch.repo, LANDED_BRANCH), NO_BACKUP_REFS);
    assert_backup_glob_populates(&scratch.repo, LANDED_BRANCH, root);
}

#[test]
fn a_gone_branch_with_a_commit_reachable_from_no_other_ref_is_refused() {
    let scratch = init_repo("removal-gone-unique-content");
    let history = diverged_history(&scratch, GONE_UNIQUE_BRANCH);
    configure_gone_upstream(&scratch.repo, GONE_UNIQUE_BRANCH);

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(
            GONE_UNIQUE_BRANCH,
            history.branch_tip,
            gone_verdict(&gone_upstream_ref(GONE_UNIQUE_BRANCH), None),
        ),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    match rejection(error) {
        BranchRemovalRejection::GoneBranchHasUniqueContent { branch_name, commit_oid } => {
            assert_eq!(branch_name, GONE_UNIQUE_BRANCH);
            assert_eq!(commit_oid, history.branch_tip.to_string());
        }
        other => panic!("expected GoneBranchHasUniqueContent, got {other:?}"),
    }
    let survivor = scratch.repo.find_branch(GONE_UNIQUE_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(survivor.get().target(), Some(history.branch_tip));
    assert_eq!(backup_ref_count(&scratch.repo, GONE_UNIQUE_BRANCH), NO_BACKUP_REFS);
    assert_backup_glob_populates(&scratch.repo, GONE_UNIQUE_BRANCH, history.branch_tip);
}

#[test]
fn a_gone_branch_whose_commit_is_reachable_from_another_ref_is_removed() {
    let scratch = init_repo("removal-gone-reachable-elsewhere");
    let history = diverged_history(&scratch, GONE_REACHABLE_BRANCH);
    configure_gone_upstream(&scratch.repo, GONE_REACHABLE_BRANCH);
    set_branch(&scratch.repo, GONE_REACHABLE_MIRROR_BRANCH, history.branch_tip);

    let outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(
            GONE_REACHABLE_BRANCH,
            history.branch_tip,
            gone_verdict(&gone_upstream_ref(GONE_REACHABLE_BRANCH), None),
        ),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(outcome.branch_name, GONE_REACHABLE_BRANCH);
    assert!(scratch.repo.find_branch(GONE_REACHABLE_BRANCH, git2::BranchType::Local).is_err());
    let mirror =
        scratch.repo.find_branch(GONE_REACHABLE_MIRROR_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(mirror.get().target(), Some(history.branch_tip));
}

#[test]
fn backup_retention_prunes_to_the_configured_count_per_branch() {
    let scratch = init_repo("removal-backup-retention");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);

    for _ in 0..RETENTION_ROUNDS {
        set_branch(&scratch.repo, RETENTION_BRANCH, root);
        remove_branch_and_worktree(
            scratch.path(),
            BASE_BRANCH,
            &removal_request(RETENTION_BRANCH, root, landed_verdict(root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    }

    assert_eq!(
        backup_ref_count(&scratch.repo, RETENTION_BRANCH),
        BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH
    );
}

#[test]
fn a_backup_ref_that_would_overwrite_an_existing_backup_is_refused() {
    let (reason, seeded) = exhausted_sequence_backup_collision();

    match reason {
        BranchRemovalRejection::BackupRefCollision { branch_name, ref_name } => {
            assert_eq!(branch_name, BACKUP_COLLISION_BRANCH);
            assert_eq!(ref_name, seeded);
        }
        other => panic!("expected a backup ref collision, got {other:?}"),
    }
}

#[test]
fn a_backup_ref_whose_lock_is_held_is_refused_as_a_collision() {
    let scratch = init_repo("removal-backup-ref-locked");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    set_branch(&scratch.repo, BACKUP_LOCK_BRANCH, root);
    let lock_path = backup_ref_lock_path(&scratch.repo, BACKUP_LOCK_BRANCH, FIRST_BACKUP_SEQUENCE);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, BACKUP_LOCK_CONTENT).unwrap();

    let reason = rejection(
        remove_branch_and_worktree(
            scratch.path(),
            BASE_BRANCH,
            &removal_request(BACKUP_LOCK_BRANCH, root, landed_verdict(root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    );

    match reason {
        BranchRemovalRejection::BackupRefCollision { branch_name, ref_name } => {
            assert_eq!(branch_name, BACKUP_LOCK_BRANCH);
            assert_eq!(ref_name, backup_ref_name_for(BACKUP_LOCK_BRANCH, FIRST_BACKUP_SEQUENCE));
        }
        other => panic!("expected a backup ref collision, got {other:?}"),
    }
    let survivor = scratch.repo.find_branch(BACKUP_LOCK_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(survivor.get().target(), Some(root));
    assert_eq!(backup_ref_count(&scratch.repo, BACKUP_LOCK_BRANCH), NO_BACKUP_REFS);
    assert_backup_glob_populates(&scratch.repo, BACKUP_LOCK_BRANCH, root);
}

#[test]
fn two_removals_of_the_same_branch_with_no_delay_produce_distinct_restorable_backups() {
    let scratch = init_repo("removal-no-delay-distinct-backups");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);

    let first_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    checkout_main(&scratch, first_tip);
    set_branch(&scratch.repo, NO_DELAY_BRANCH, first_tip);
    let first_outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(NO_DELAY_BRANCH, first_tip, landed_verdict(first_tip)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let second_tip =
        commit_with_files(&scratch.repo, first_tip, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    checkout_main(&scratch, second_tip);
    set_branch(&scratch.repo, NO_DELAY_BRANCH, second_tip);
    let second_outcome = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(NO_DELAY_BRANCH, second_tip, landed_verdict(second_tip)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_ne!(first_outcome.backup_ref, second_outcome.backup_ref);
    assert_eq!(backup_ref_count(&scratch.repo, NO_DELAY_BRANCH), 2);

    let first_backup = scratch.repo.find_reference(&first_outcome.backup_ref).unwrap();
    assert_eq!(first_backup.target(), Some(first_tip));
    let second_backup = scratch.repo.find_reference(&second_outcome.backup_ref).unwrap();
    assert_eq!(second_backup.target(), Some(second_tip));

    let undone_latest = undo_branch_removal(scratch.path(), NO_DELAY_BRANCH).unwrap();
    assert_eq!(undone_latest.restored_tip_oid, second_tip.to_string());

    scratch.repo.find_branch(NO_DELAY_BRANCH, git2::BranchType::Local).unwrap().delete().unwrap();
    let mut latest_backup = scratch.repo.find_reference(&second_outcome.backup_ref).unwrap();
    latest_backup.delete().unwrap();

    let undone_first = undo_branch_removal(scratch.path(), NO_DELAY_BRANCH).unwrap();
    assert_eq!(undone_first.restored_tip_oid, first_tip.to_string());
    let recreated = scratch.repo.find_branch(NO_DELAY_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(recreated.get().target(), Some(first_tip));
}

#[test]
fn a_locked_worktree_with_a_deleted_directory_still_refuses_branch_removal() {
    let locked = init_repo("removal-worktree-locked-missing");
    let locked_root = root_commit(&locked.repo);
    checkout_main(&locked, locked_root);
    let locked_state = git_engine::add_worktree(
        locked.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        LOCKED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    git_engine::set_worktree_lock(locked.path(), &lock_request(&locked_state.worktree.path))
        .unwrap();
    std::fs::remove_dir_all(&locked_state.worktree.path).unwrap();

    let reason = rejection(
        remove_branch_and_worktree(
            locked.path(),
            BASE_BRANCH,
            &removal_request(LOCKED_BRANCH, locked_root, landed_verdict(locked_root)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    );

    assert!(
        matches!(
            &reason,
            BranchRemovalRejection::WorktreeLocked { branch_name, .. }
                if branch_name == LOCKED_BRANCH
        ),
        "unexpected rejection: {reason:?}"
    );
    assert!(locked.repo.find_branch(LOCKED_BRANCH, git2::BranchType::Local).is_ok());
}
