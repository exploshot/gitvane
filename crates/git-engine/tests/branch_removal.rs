use crate::common;

use std::path::Path;

use common::{
    ScratchRepo, commit_with_files, enum_variant_count, init_repo, set_branch, test_signature,
};
use git_engine::{
    UndoScope, apply_redo, apply_undo, begin_undo, finish_undo, list_undo_steps,
    remove_branch_and_worktree,
};
use git2::{Oid, Repository};
use shared_errors::{BranchRemovalRejection, Error};
use shared_types::{
    BranchContentEquivalence, BranchContentVerdict, BranchDivergedEvidence,
    BranchGoneUniqueContentEvidence, BranchHygieneVerdict, BranchLandedEvidence,
    BranchRemovalRequest, BranchUnclassifiedReason, UndoKind, UndoRequest, WorktreeLockRequest,
};
use test_support::commit_blob_tree;

const BRANCH_REMOVAL_BACKUP_REF_PREFIX: &str = "refs/ngg/branch-removal/";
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
const MISMATCH_BRANCH: &str = "wip/mismatch";
const CLEAN_WORKTREE_BRANCH: &str = "wip/clean-worktree";
const FRESH_BRANCH: &str = "wip/fresh-worktree";
const MISSING_BRANCH: &str = "wip/missing";
const MISSING_BASE_REF: &str = "no-such-base";
const EMPTY_BASE_REF: &str = "";
const STALE_TIP_OID: &str = "0000000000000000000000000000000000000000";
const WORKTREE_NAME: &str = "removal-worktree";
const DIRTY_FILE: &str = "dirty.txt";
const DIRTY_CONTENT: &str = "uncommitted\n";
const LOCK_REASON: &str = "held for a branch removal fixture";
const NO_DELAY_BRANCH: &str = "wip/no-delay";
const MALFORMED_BACKUP_BRANCH: &str = "wip/malformed-backup";
const MALFORMED_BACKUP_SUFFIX: &str = "not-a-sequence";
const FIRST_BACKUP_SEQUENCE: u128 = 0;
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

fn root_repo(name: &str) -> (ScratchRepo, Oid) {
    common::init_checked_out_repo(name, BASE_BRANCH, &[(BASE_FILE, BASE_CONTENT)])
}

fn root_commit(repo: &Repository) -> Oid {
    commit_blob_tree(repo, None, &[], &[(BASE_FILE, BASE_CONTENT)], "root", &test_signature())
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

fn remove(
    scratch: &ScratchRepo,
    branch: &str,
    tip: Oid,
    verdict: BranchHygieneVerdict,
) -> Result<shared_types::BranchRemovalOutcome, Error> {
    journalled_remove(scratch.path(), &removal_request(branch, tip, verdict))
}

fn removal_scope(branch: &str) -> UndoScope {
    UndoScope {
        kind: UndoKind::DeleteBranch,
        label: branch.to_owned(),
        head: false,
        branches: vec![branch.to_owned()],
        tags: Vec::new(),
        stash: false,
        continuation: false,
    }
}

fn journalled_remove(
    path: &str,
    request: &BranchRemovalRequest,
) -> Result<shared_types::BranchRemovalOutcome, Error> {
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(path, removal_scope(&request.branch_name), environment)?.unwrap();
    let result = remove_branch_and_worktree(path, BASE_BRANCH, request, environment);
    finish_undo(path, pending, environment)?;
    result
}

fn undo_request(step: &shared_types::UndoStep) -> UndoRequest {
    UndoRequest {
        entry_id: Some(step.entry_id.clone()),
        expected_entry_oid: Some(step.expected_entry_oid.clone()),
        confirm_published: false,
    }
}

fn undo_latest(path: &str) -> shared_types::UndoOutcome {
    let listing = list_undo_steps(path).unwrap();
    let step = listing.entries.first().unwrap();
    apply_undo(path, &undo_request(step), git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap()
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
fn every_branch_removal_rejection_variant_is_reachable_from_a_fixture() {
    let mut reasons = Vec::new();

    for (name, base, branch, expected) in [
        ("removal-malformed-base", EMPTY_BASE_REF, LANDED_BRANCH, 0),
        ("removal-unresolved-base", MISSING_BASE_REF, LANDED_BRANCH, 1),
        ("removal-branch-not-found", BASE_BRANCH, MISSING_BRANCH, 2),
        ("removal-branch-is-base", BASE_BRANCH, BASE_BRANCH, 3),
    ] {
        let (scratch, root) = root_repo(name);
        let reason =
            refusal(scratch.path(), base, &removal_request(branch, root, landed_verdict(root)));
        assert_eq!(rejection_ordinal(&reason), expected, "{name}");
        reasons.push(reason);
    }

    let (stale, stale_root) = root_repo("removal-stale-classification");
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

    let (checked_out, checked_out_root) = root_repo("removal-branch-checked-out");
    let checked_out_state = common::add_worktree(checked_out.path(), WORKTREE_NAME, CURRENT_BRANCH);
    let checked_out_worktree_path = checked_out_state.worktree.path;
    let checked_out_tip = checked_out_root;
    reasons.push(refusal(
        &checked_out_worktree_path,
        BASE_BRANCH,
        &removal_request(CURRENT_BRANCH, checked_out_tip, landed_verdict(checked_out_tip)),
    ));

    let (dirty, dirty_root) = root_repo("removal-worktree-dirty");
    let dirty_state = common::add_worktree(dirty.path(), WORKTREE_NAME, DIRTY_BRANCH);
    std::fs::write(Path::new(&dirty_state.worktree.path).join(DIRTY_FILE), DIRTY_CONTENT).unwrap();
    reasons.push(refusal(
        dirty.path(),
        BASE_BRANCH,
        &removal_request(DIRTY_BRANCH, dirty_root, landed_verdict(dirty_root)),
    ));

    let (locked, locked_root) = root_repo("removal-worktree-locked");
    let locked_state = common::add_worktree(locked.path(), WORKTREE_NAME, LOCKED_BRANCH);
    git_engine::set_worktree_lock(locked.path(), &lock_request(&locked_state.worktree.path))
        .unwrap();
    reasons.push(refusal(
        locked.path(),
        BASE_BRANCH,
        &removal_request(LOCKED_BRANCH, locked_root, landed_verdict(locked_root)),
    ));

    let (diverged, diverged_root) = root_repo("removal-verdict-diverged");
    set_branch(&diverged.repo, DIVERGED_BRANCH, diverged_root);
    reasons.push(refusal(
        diverged.path(),
        BASE_BRANCH,
        &removal_request(DIVERGED_BRANCH, diverged_root, diverged_verdict()),
    ));

    let (unclassified, unclassified_root) = root_repo("removal-verdict-unclassified");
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

    assert!(branch_removal_rejection_variant_count() > 0);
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
    let (scratch, root) = root_repo("removal-landed-no-worktree");
    set_branch(&scratch.repo, LANDED_BRANCH, root);

    let mut config = scratch.repo.config().unwrap();
    config.set_str("remote.origin.url", "https://example.test/repository.git").unwrap();
    config.set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*").unwrap();
    configure_gone_upstream(&scratch.repo, LANDED_BRANCH);
    let upstream = gone_upstream_ref(LANDED_BRANCH);
    scratch.repo.reference(&upstream, root, true, SEEDED_BACKUP_MESSAGE).unwrap();
    let config_key = format!("branch.{LANDED_BRANCH}.remote");
    let outcome = remove(&scratch, LANDED_BRANCH, root, landed_verdict(root)).unwrap();
    assert_eq!(outcome.branch_name, LANDED_BRANCH);
    assert_eq!(outcome.removed_worktree_path, None);
    assert!(scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).is_err());
    assert!(scratch.repo.config().unwrap().get_string(&config_key).is_err());
    let listing = list_undo_steps(scratch.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(!listing.entries[0].moves_files);
    let undone = undo_latest(scratch.path());
    assert_eq!(undone.step.kind, UndoKind::DeleteBranch);
    let restored = scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).unwrap();
    assert_eq!(restored.get().target(), Some(root));
    assert_eq!(scratch.repo.config().unwrap().get_string(&config_key).unwrap(), REMOTE_NAME);
    apply_redo(scratch.path(), &undone.opposite, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert!(scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).is_err());
    assert!(scratch.repo.config().unwrap().get_string(&config_key).is_err());
}

#[test]
fn branch_advanced_after_backup_survives_conditional_delete() {
    let (scratch, backed_up_tip) = root_repo("removal-advanced-after-backup");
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

    let error = remove(&scratch, ADVANCED_BRANCH, backed_up_tip, landed_verdict(backed_up_tip))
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
    let (scratch, root) = root_repo("removal-landed-with-worktree");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, CLEAN_WORKTREE_BRANCH);
    let base_tip =
        commit_with_files(&scratch.repo, root, OTHER_MESSAGE, &[(OTHER_FILE, OTHER_CONTENT)]);
    checkout_main(&scratch, base_tip);

    let outcome = remove(&scratch, CLEAN_WORKTREE_BRANCH, root, landed_verdict(root)).unwrap();
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(CLEAN_WORKTREE_BRANCH, git2::BranchType::Local).is_err());
    undo_latest(scratch.path());
    assert_eq!(
        scratch.repo.refname_to_id(&format!("refs/heads/{CLEAN_WORKTREE_BRANCH}")).unwrap(),
        root
    );
    assert!(!Path::new(&state.worktree.path).exists());
}

#[test]
fn a_repository_operation_refuses_fresh_removal_before_worktree_or_backup_changes() {
    let (scratch, root) = root_repo("removal-fresh-repository-operation");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    std::fs::write(scratch.repo.path().join(MERGE_HEAD_FILE), root.to_string()).unwrap();
    assert_eq!(scratch.repo.state(), git2::RepositoryState::Merge);

    let error = remove(&scratch, FRESH_BRANCH, root, BranchHygieneVerdict::Fresh).unwrap_err();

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
fn two_removals_of_the_same_branch_have_distinct_journal_entries() {
    let (scratch, root) = root_repo("removal-distinct-entries");
    set_branch(&scratch.repo, NO_DELAY_BRANCH, root);
    remove(&scratch, NO_DELAY_BRANCH, root, landed_verdict(root)).unwrap();
    let first = list_undo_steps(scratch.path()).unwrap().entries.remove(0);
    let tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    checkout_main(&scratch, tip);
    set_branch(&scratch.repo, NO_DELAY_BRANCH, tip);
    remove(&scratch, NO_DELAY_BRANCH, tip, landed_verdict(tip)).unwrap();
    let entries = list_undo_steps(scratch.path()).unwrap().entries;
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0].entry_id, first.entry_id);
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let undone = apply_undo(scratch.path(), &undo_request(&entries[0]), environment).unwrap();
    assert_eq!(scratch.repo.refname_to_id(&format!("refs/heads/{NO_DELAY_BRANCH}")).unwrap(), tip);
    apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    apply_undo(scratch.path(), &undo_request(&first), environment).unwrap();
    assert_eq!(scratch.repo.refname_to_id(&format!("refs/heads/{NO_DELAY_BRANCH}")).unwrap(), root);
}

#[test]
fn old_backups_convert_once_and_restore_while_unsafe_backups_stay() {
    let (scratch, root) = root_repo("removal-backup-conversion");
    let tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
    let older = seed_backup_ref(&scratch.repo, LANDED_BRANCH, 0, root);
    let newest = seed_backup_ref(&scratch.repo, LANDED_BRANCH, 1, tip);
    let malformed = seed_malformed_backup_ref(&scratch.repo, MALFORMED_BACKUP_BRANCH, root);
    let blob = scratch.repo.blob(b"not a commit").unwrap();
    let malformed_target = seed_backup_ref(&scratch.repo, MALFORMED_BACKUP_BRANCH, 0, blob);
    set_branch(&scratch.repo, ADVANCED_BRANCH, root);
    let recreated = seed_backup_ref(&scratch.repo, ADVANCED_BRANCH, 0, tip);
    configure_gone_upstream(&scratch.repo, LANDED_BRANCH);
    assert_eq!(
        scratch
            .repo
            .references_glob(&format!("{BRANCH_REMOVAL_BACKUP_REF_PREFIX}*"))
            .unwrap()
            .count(),
        5
    );
    assert_eq!(list_undo_steps(scratch.path()).unwrap().entries.len(), 0);
    for _ in 0..2 {
        let pending = begin_undo(
            scratch.path(),
            removal_scope(MISSING_BRANCH),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap()
        .unwrap();
        finish_undo(scratch.path(), pending, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .unwrap();
    }
    let listing = list_undo_steps(scratch.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.unreadable_entries.is_empty());
    assert!(scratch.repo.find_reference(&older).is_err());
    assert!(scratch.repo.find_reference(&newest).is_err());
    for name in [&malformed, &malformed_target, &recreated] {
        assert!(scratch.repo.find_reference(name).is_ok());
    }
    assert_eq!(scratch.repo.find_reference(&malformed).unwrap().target(), Some(root));
    assert_eq!(scratch.repo.find_reference(&malformed_target).unwrap().target(), Some(blob));
    assert_eq!(scratch.repo.find_reference(&recreated).unwrap().target(), Some(tip));
    undo_latest(scratch.path());
    assert_eq!(scratch.repo.refname_to_id(&format!("refs/heads/{LANDED_BRANCH}")).unwrap(), tip);
    assert_eq!(scratch.repo.refname_to_id(&format!("refs/heads/{ADVANCED_BRANCH}")).unwrap(), root);
    assert_eq!(
        scratch
            .repo
            .config()
            .unwrap()
            .get_string(&format!("branch.{LANDED_BRANCH}.remote"))
            .unwrap(),
        REMOTE_NAME
    );
}

#[test]
fn a_locked_worktree_with_a_deleted_directory_still_refuses_branch_removal() {
    let (locked, locked_root) = root_repo("removal-worktree-locked-missing");
    let locked_state = common::add_worktree(locked.path(), WORKTREE_NAME, LOCKED_BRANCH);
    git_engine::set_worktree_lock(locked.path(), &lock_request(&locked_state.worktree.path))
        .unwrap();
    std::fs::remove_dir_all(&locked_state.worktree.path).unwrap();

    let reason = rejection(
        remove(&locked, LOCKED_BRANCH, locked_root, landed_verdict(locked_root)).unwrap_err(),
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

    let (scratch, root) = root_repo("removal-fresh-concurrent-tip");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    let advanced_tip =
        commit_with_files(&scratch.repo, root, FEATURE_MESSAGE, &[(FEATURE_FILE, FEATURE_CONTENT)]);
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
    prepared:*refs/heads/wip/fresh-worktree*)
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
        journalled_remove(
            &repo_path,
            &removal_request(FRESH_BRANCH, root, BranchHygieneVerdict::Fresh),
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
    assert!(!worktree_present);
    assert_eq!(advance_result, Err(git2::ErrorCode::Locked));
    assert_eq!(outcome.removed_worktree_path, Some(state.worktree.path.clone()));
    assert!(!Path::new(&state.worktree.path).exists());
    assert!(scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).is_err());
    assert_eq!(list_undo_steps(scratch.path()).unwrap().entries.len(), 1);
}

#[test]
fn removal_succeeds_despite_a_stray_file_under_the_worktrees_admin_directory() {
    let (scratch, root) = root_repo("removal-stray-worktrees-entry");
    common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    std::fs::write(scratch.repo.path().join("worktrees").join(".DS_Store"), b"").unwrap();
    set_branch(&scratch.repo, LANDED_BRANCH, root);

    remove(&scratch, LANDED_BRANCH, root, landed_verdict(root)).unwrap();

    assert!(scratch.repo.find_branch(LANDED_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn a_claim_in_another_worktree_refuses_removal_before_the_bound_worktree_is_deleted() {
    const CLAIM_WORKTREE_NAME: &str = "removal-claim-worktree";
    const CLAIM_BRANCH: &str = "wip/claim-holder";

    let (scratch, root) = root_repo("removal-fresh-claim-elsewhere");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    common::add_worktree(scratch.path(), CLAIM_WORKTREE_NAME, CLAIM_BRANCH);
    let rebase_merge =
        scratch.repo.path().join("worktrees").join(CLAIM_WORKTREE_NAME).join("rebase-merge");
    std::fs::create_dir_all(&rebase_merge).unwrap();
    std::fs::write(rebase_merge.join("head-name"), format!("refs/heads/{FRESH_BRANCH}\n")).unwrap();

    let reason =
        rejection(remove(&scratch, FRESH_BRANCH, root, BranchHygieneVerdict::Fresh).unwrap_err());

    assert!(matches!(reason, BranchRemovalRejection::BranchCheckedOut { .. }), "{reason:?}");
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}

#[test]
fn the_head_branch_of_a_bare_repository_refuses_removal_before_its_worktree_is_deleted() {
    let (scratch, root) = root_repo("removal-fresh-bare-head");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    let head = scratch.repo.path().join("HEAD");
    std::fs::write(head, format!("ref: refs/heads/{FRESH_BRANCH}\n")).unwrap();
    scratch.repo.config().unwrap().set_bool("core.bare", true).unwrap();

    let reason =
        rejection(remove(&scratch, FRESH_BRANCH, root, BranchHygieneVerdict::Fresh).unwrap_err());

    assert!(matches!(reason, BranchRemovalRejection::BranchCheckedOut { .. }), "{reason:?}");
    assert!(Path::new(&state.worktree.path).exists());
}

#[test]
fn an_oversized_operation_claim_line_refuses_removal_before_the_bound_worktree_is_deleted() {
    const CLAIM_WORKTREE_NAME: &str = "removal-oversized-claim-worktree";
    const CLAIM_BRANCH: &str = "wip/oversized-claim-holder";
    const OVERSIZED_CLAIM_LINE_BYTES: usize = 8_192;

    let (scratch, root) = root_repo("removal-fresh-oversized-claim");
    let state = common::add_worktree(scratch.path(), WORKTREE_NAME, FRESH_BRANCH);
    common::add_worktree(scratch.path(), CLAIM_WORKTREE_NAME, CLAIM_BRANCH);
    let rebase_merge =
        scratch.repo.path().join("worktrees").join(CLAIM_WORKTREE_NAME).join("rebase-merge");
    std::fs::create_dir_all(&rebase_merge).unwrap();
    std::fs::write(rebase_merge.join("head-name"), vec![b'r'; OVERSIZED_CLAIM_LINE_BYTES]).unwrap();

    let error = remove(&scratch, FRESH_BRANCH, root, BranchHygieneVerdict::Fresh).unwrap_err();

    assert!(matches!(error, Error::BranchMutationRefused { .. }), "{error:?}");
    assert!(Path::new(&state.worktree.path).exists());
    assert_eq!(
        scratch.repo.find_branch(FRESH_BRANCH, git2::BranchType::Local).unwrap().get().target(),
        Some(root)
    );
}

#[test]
fn backup_conversion_process_worker() {
    let Ok(path) = std::env::var("NGG_REMOVAL_CONVERSION_REPOSITORY") else {
        return;
    };
    let branch = std::env::var("NGG_REMOVAL_CONVERSION_BRANCH").unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(&path, removal_scope(&branch), environment).unwrap().unwrap();
    finish_undo(&path, pending, environment).unwrap();
}

#[test]
fn two_processes_convert_a_backup_only_once() {
    let (scratch, root) = root_repo("removal-conversion-processes");
    let backup = seed_backup_ref(&scratch.repo, LANDED_BRANCH, FIRST_BACKUP_SEQUENCE, root);
    let mut children = Vec::new();
    for branch in ["conversion-one", "conversion-two"] {
        children.push(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "branch_removal::backup_conversion_process_worker",
                    "--nocapture",
                ])
                .env("NGG_REMOVAL_CONVERSION_REPOSITORY", scratch.path())
                .env("NGG_REMOVAL_CONVERSION_BRANCH", branch)
                .spawn()
                .unwrap(),
        );
    }
    assert_eq!(children.len(), 2);
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert!(scratch.repo.find_reference(&backup).is_err());
    let listing = list_undo_steps(scratch.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.unreadable_entries.is_empty());
    undo_latest(scratch.path());
    assert_eq!(scratch.repo.refname_to_id(&format!("refs/heads/{LANDED_BRANCH}")).unwrap(), root);
}
