use crate::common;

use std::path::Path;

use common::{ScratchRepo, commit_with_files, enum_variant_count, init_repo, test_signature};
use git_engine::{
    BRANCH_REMOVAL_BACKUP_REF_PREFIX, BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH,
    delete_branch_if_tip, remove_branch_and_worktree, undo_branch_removal,
};
use git2::{Oid, Repository};
use shared_errors::{BranchRemovalRejection, Error};
use shared_types::{
    BranchContentEquivalence, BranchContentVerdict, BranchDivergedEvidence,
    BranchGoneUniqueContentEvidence, BranchHygieneVerdict, BranchLandedEvidence,
    BranchRemovalRequest, BranchUnclassifiedReason, WorktreeLockRequest,
};

const FILE_MODE: i32 = 0o100_644;
const BASE_BRANCH: &str = "main";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const BASE_FILE: &str = "base.txt";
const BASE_CONTENT: &str = "base\n";
const LANDED_BRANCH: &str = "wip/landed";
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
const MALFORMED_BACKUP_BRANCH: &str = "wip/malformed-backup";
const MALFORMED_BACKUP_SUFFIX: &str = "not-a-sequence";
const MAX_BACKUP_SEQUENCE: u128 = u128::MAX;
const FIRST_BACKUP_SEQUENCE: u128 = 0;
const SEEDED_BACKUP_REFS: usize = 1;
const SEEDED_BACKUP_MESSAGE: &str = "gitvane fixture: seeded branch removal backup";
const BASE_BRANCH_MESSAGE: &str = "gitvane fixture: advance the base branch";
const FEATURE_FILE: &str = "feature.txt";
const FEATURE_CONTENT: &str = "feature\n";
const OTHER_FILE: &str = "other.txt";
const OTHER_CONTENT: &str = "other\n";
const UNIQUE_FILE: &str = "unique.txt";
const UNIQUE_CONTENT: &str = "unique\n";
const FEATURE_MESSAGE: &str = "add feature";
const OTHER_MESSAGE: &str = "add other";
const NO_BACKUP_REFS: usize = 0;
const REMOTE_NAME: &str = "origin";
const GONE_UNIQUE_BRANCH: &str = "wip/gone-unique";
const GONE_REACHABLE_BRANCH: &str = "wip/gone-reachable";
const GONE_REACHABLE_MIRROR_BRANCH: &str = "wip/gone-reachable-mirror";
const ADVANCED_BRANCH: &str = "wip/advanced-after-backup";

fn root_commit(repo: &Repository) -> Oid {
    let blob = repo.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(BASE_FILE, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, "root", &tree, &[]).unwrap()
}

struct History {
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
    History { base_tip, branch_tip }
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

fn refusal(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
) -> BranchRemovalRejection {
    rejection(
        remove_branch_and_worktree(
            repo_path,
            base_ref,
            request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    )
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
    reasons.push(refusal(
        malformed.path(),
        EMPTY_BASE_REF,
        &removal_request(LANDED_BRANCH, malformed_root, landed_verdict(malformed_root)),
    ));

    let unresolved = init_repo("removal-unresolved-base");
    let unresolved_root = root_commit(&unresolved.repo);
    checkout_main(&unresolved, unresolved_root);
    reasons.push(refusal(
        unresolved.path(),
        MISSING_BASE_REF,
        &removal_request(LANDED_BRANCH, unresolved_root, landed_verdict(unresolved_root)),
    ));

    let not_found = init_repo("removal-branch-not-found");
    let not_found_root = root_commit(&not_found.repo);
    checkout_main(&not_found, not_found_root);
    reasons.push(refusal(
        not_found.path(),
        BASE_BRANCH,
        &removal_request(MISSING_BRANCH, not_found_root, landed_verdict(not_found_root)),
    ));

    let is_base = init_repo("removal-branch-is-base");
    let is_base_root = root_commit(&is_base.repo);
    checkout_main(&is_base, is_base_root);
    reasons.push(refusal(
        is_base.path(),
        BASE_BRANCH,
        &removal_request(BASE_BRANCH, is_base_root, landed_verdict(is_base_root)),
    ));

    let stale = init_repo("removal-stale-classification");
    let stale_root = root_commit(&stale.repo);
    checkout_main(&stale, stale_root);
    set_branch(&stale.repo, LANDED_BRANCH, stale_root);
    reasons.push(refusal(
        stale.path(),
        BASE_BRANCH,
        &BranchRemovalRequest {
            branch_name: LANDED_BRANCH.to_string(),
            observed_tip_oid: STALE_TIP_OID.to_string(),
            observed_verdict: landed_verdict(stale_root),
        },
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
    reasons.push(refusal(
        &checked_out_worktree_path,
        BASE_BRANCH,
        &removal_request(CURRENT_BRANCH, checked_out_tip, landed_verdict(checked_out_tip)),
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
    reasons.push(refusal(
        dirty.path(),
        BASE_BRANCH,
        &removal_request(DIRTY_BRANCH, dirty_root, landed_verdict(dirty_root)),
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
    reasons.push(refusal(
        locked.path(),
        BASE_BRANCH,
        &removal_request(LOCKED_BRANCH, locked_root, landed_verdict(locked_root)),
    ));

    let diverged = init_repo("removal-verdict-diverged");
    let diverged_root = root_commit(&diverged.repo);
    checkout_main(&diverged, diverged_root);
    set_branch(&diverged.repo, DIVERGED_BRANCH, diverged_root);
    reasons.push(refusal(
        diverged.path(),
        BASE_BRANCH,
        &removal_request(DIVERGED_BRANCH, diverged_root, diverged_verdict()),
    ));

    let unclassified = init_repo("removal-verdict-unclassified");
    let unclassified_root = root_commit(&unclassified.repo);
    checkout_main(&unclassified, unclassified_root);
    set_branch(&unclassified.repo, UNCLASSIFIED_BRANCH, unclassified_root);
    reasons.push(refusal(
        unclassified.path(),
        BASE_BRANCH,
        &removal_request(UNCLASSIFIED_BRANCH, unclassified_root, unclassified_verdict()),
    ));

    let gone_unique = init_repo("removal-verdict-gone-unique-content");
    let gone_unique_history = diverged_history(&gone_unique, GONE_UNIQUE_BRANCH);
    configure_gone_upstream(&gone_unique.repo, GONE_UNIQUE_BRANCH);
    reasons.push(refusal(
        gone_unique.path(),
        BASE_BRANCH,
        &removal_request(
            GONE_UNIQUE_BRANCH,
            gone_unique_history.branch_tip,
            gone_verdict(&gone_upstream_ref(GONE_UNIQUE_BRANCH), None),
        ),
    ));

    let mismatch = init_repo("removal-verdict-mismatch");
    let mismatch_history = diverged_history(&mismatch, MISMATCH_BRANCH);
    reasons.push(refusal(
        mismatch.path(),
        BASE_BRANCH,
        &removal_request(
            MISMATCH_BRANCH,
            mismatch_history.branch_tip,
            landed_verdict(mismatch_history.base_tip),
        ),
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

#[cfg(unix)]
#[test]
fn a_fresh_branch_cannot_advance_during_its_worktree_removal() {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;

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
    for sequence in 0..BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH {
        seed_backup_ref(&scratch.repo, FRESH_BRANCH, sequence as u128, root);
    }
    let hooks = scratch.repo.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    scratch.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let ready = hooks.join("removal-ready");
    let release = hooks.join("removal-release");
    for path in [&ready, &release] {
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    common::script_fixture::write_executable(
        &hooks.join("reference-transaction"),
        r#"#!/bin/sh
input=$(cat)
case "$1:$input" in
    prepared:*refs/ngg/branch-removal/*)
        hooks=${0%/*}
        printf ready > "$hooks/removal-ready"
        read release < "$hooks/removal-release"
        ;;
esac
exit 0
"#,
    );
    let repo_path = scratch.path().to_owned();
    let worker = std::thread::spawn(move || {
        remove_branch_and_worktree(
            &repo_path,
            BASE_BRANCH,
            &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    });
    let event = std::fs::read_to_string(&ready).unwrap();
    let worktree_present = Path::new(&state.worktree.path).is_dir();
    let branch_ref = format!("refs/heads/{FRESH_BRANCH}");
    let advance_result = scratch
        .repo
        .find_reference(&branch_ref)
        .unwrap()
        .set_target(advanced_tip, BASE_BRANCH_MESSAGE)
        .map(|_| ())
        .map_err(|error| error.code());
    std::fs::OpenOptions::new()
        .write(true)
        .open(&release)
        .unwrap()
        .write_all(b"release\n")
        .unwrap();
    let outcome = worker.join().unwrap().unwrap();

    assert_eq!(event, "ready");
    assert!(worktree_present);
    assert_eq!(advance_result, Err(git2::ErrorCode::Locked));
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).is_err());
    assert_eq!(scratch.repo.find_reference(&outcome.backup_ref).unwrap().target(), Some(root));
}

#[test]
fn delete_branch_if_tip_succeeds_despite_a_stray_file_under_the_worktrees_admin_directory() {
    let scratch = init_repo("removal-stray-worktrees-entry");
    let root = root_commit(&scratch.repo);
    checkout_main(&scratch, root);
    git_engine::add_worktree(
        scratch.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        FRESH_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(scratch.repo.path().join("worktrees").join(".DS_Store"), b"").unwrap();
    set_branch(&scratch.repo, LANDED_BRANCH, root);

    delete_branch_if_tip(
        scratch.path(),
        LANDED_BRANCH,
        root,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn delete_branch_if_tip_refuses_the_bare_repository_head_branch() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(directory.path()).unwrap();
    let symbolic_head = repo.find_reference("HEAD").unwrap();
    let head_branch = symbolic_head
        .symbolic_target()
        .unwrap()
        .unwrap()
        .strip_prefix("refs/heads/")
        .unwrap()
        .to_owned();
    let tip = root_commit(&repo);
    repo.reference(&format!("refs/heads/{head_branch}"), tip, true, "seed head branch").unwrap();

    let error = delete_branch_if_tip(
        directory.path().to_str().unwrap(),
        &head_branch,
        tip,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::BranchRemoval { .. }), "{error:?}");
    assert_eq!(repo.refname_to_id(&format!("refs/heads/{head_branch}")).unwrap(), tip);
}

#[test]
fn a_claim_in_another_worktree_refuses_removal_before_the_bound_worktree_is_deleted() {
    const CLAIM_WORKTREE_NAME: &str = "removal-claim-worktree";
    const CLAIM_BRANCH: &str = "wip/claim-holder";

    let scratch = init_repo("removal-fresh-claim-elsewhere");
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
    git_engine::add_worktree(
        scratch.path(),
        CLAIM_WORKTREE_NAME,
        CLAIM_WORKTREE_NAME,
        CLAIM_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let rebase_merge =
        scratch.repo.path().join("worktrees").join(CLAIM_WORKTREE_NAME).join("rebase-merge");
    std::fs::create_dir_all(&rebase_merge).unwrap();
    std::fs::write(rebase_merge.join("head-name"), format!("refs/heads/{FRESH_BRANCH}\n")).unwrap();

    let reason = rejection(
        remove_branch_and_worktree(
            scratch.path(),
            BASE_BRANCH,
            &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    );

    assert!(matches!(reason, BranchRemovalRejection::BranchCheckedOut { .. }), "{reason:?}");
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}

#[test]
fn the_head_branch_of_a_bare_repository_refuses_removal_before_its_worktree_is_deleted() {
    let scratch = init_repo("removal-fresh-bare-head");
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
    let head = scratch.repo.path().join("HEAD");
    std::fs::write(head, format!("ref: refs/heads/{FRESH_BRANCH}\n")).unwrap();
    scratch.repo.config().unwrap().set_bool("core.bare", true).unwrap();

    let reason = rejection(
        remove_branch_and_worktree(
            scratch.path(),
            BASE_BRANCH,
            &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err(),
    );

    assert!(matches!(reason, BranchRemovalRejection::BranchCheckedOut { .. }), "{reason:?}");
    assert!(Path::new(&state.worktree.path).exists());
}

#[test]
fn an_oversized_operation_claim_line_refuses_removal_before_the_bound_worktree_is_deleted() {
    const CLAIM_WORKTREE_NAME: &str = "removal-oversized-claim-worktree";
    const CLAIM_BRANCH: &str = "wip/oversized-claim-holder";
    const OVERSIZED_CLAIM_LINE_BYTES: usize = 8_192;

    let scratch = init_repo("removal-fresh-oversized-claim");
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
    git_engine::add_worktree(
        scratch.path(),
        CLAIM_WORKTREE_NAME,
        CLAIM_WORKTREE_NAME,
        CLAIM_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let rebase_merge =
        scratch.repo.path().join("worktrees").join(CLAIM_WORKTREE_NAME).join("rebase-merge");
    std::fs::create_dir_all(&rebase_merge).unwrap();
    std::fs::write(rebase_merge.join("head-name"), vec![b'r'; OVERSIZED_CLAIM_LINE_BYTES]).unwrap();

    let error = remove_branch_and_worktree(
        scratch.path(),
        BASE_BRANCH,
        &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::BranchMutationRefused { .. }), "{error:?}");
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}
