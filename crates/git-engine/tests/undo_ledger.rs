use crate::common;

use common::{init_checked_out_repo, set_branch};
use git_engine::history_purge::{finalize_history_purge, purge_history};
use git_engine::{GitEnvironmentPolicy, UndoScope, begin_undo, finish_undo, list_undo_steps};
use git2::Repository;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::{UndoKind, UndoStepStatus};
use std::time::{SystemTime, UNIX_EPOCH};

const MAIN: &str = "main";
const SECOND: &str = "second";
const UNDO_REF_PREFIX: &str = "refs/ngg/undo/";
const UNDO_MARKER_DIR: &str = "gitvane/undo";
const UNDO_TAG_REF_PREFIX: &str = "refs/ngg/undo-tag/";
const UNDO_MAX_STEPS: usize = 200;

fn head_scope(kind: UndoKind, label: &str) -> UndoScope {
    UndoScope {
        kind,
        label: label.to_owned(),
        head: true,
        branches: Vec::new(),
        tags: Vec::new(),
        stash: false,
        continuation: false,
    }
}

fn continuation_scope() -> UndoScope {
    UndoScope {
        kind: UndoKind::Rebase,
        label: "Continue".to_owned(),
        head: false,
        branches: Vec::new(),
        tags: Vec::new(),
        stash: false,
        continuation: true,
    }
}

fn tag_scope(kind: UndoKind, label: &str, name: &str) -> UndoScope {
    UndoScope {
        kind,
        label: label.to_owned(),
        head: false,
        branches: Vec::new(),
        tags: vec![name.to_owned()],
        stash: false,
        continuation: false,
    }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

fn write_merge_head(repo: &Repository, oid: git2::Oid) {
    std::fs::write(repo.path().join("MERGE_HEAD"), format!("{oid}\n")).unwrap();
}

fn remove_merge_head(repo: &Repository) {
    std::fs::remove_file(repo.path().join("MERGE_HEAD")).unwrap();
}

#[test]
fn begin_then_finish_records_an_applied_step() {
    let (scratch, root) = init_checked_out_repo("undo-lifecycle", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    finish_undo(path, pending, environment).unwrap();

    let listing = list_undo_steps(path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(listing.entries[0].kind, UndoKind::Commit);
    assert!(listing.unreadable_entries.is_empty());
}

#[test]
fn an_unchanged_step_is_silently_dropped_on_finish() {
    let (scratch, _root) = init_checked_out_repo("undo-unchanged", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    finish_undo(path, pending, environment).unwrap();

    assert!(list_undo_steps(path).unwrap().entries.is_empty());
    let references = scratch.repo.references_glob(&format!("{UNDO_REF_PREFIX}*")).unwrap().count();
    assert_eq!(references, 0, "an unchanged step must not leave a ledger ref behind");
}

#[test]
fn a_crash_between_begin_and_finish_is_classified_pending_then_interrupted() {
    let (scratch, root) = init_checked_out_repo("undo-crash", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    drop(pending);

    write_merge_head(&scratch.repo, next);
    let pending_listing = list_undo_steps(path).unwrap();
    assert_eq!(pending_listing.entries.len(), 1);
    assert_eq!(pending_listing.entries[0].status, UndoStepStatus::Pending);

    remove_merge_head(&scratch.repo);
    let interrupted_listing = list_undo_steps(path).unwrap();
    assert_eq!(interrupted_listing.entries.len(), 1);
    assert_eq!(interrupted_listing.entries[0].status, UndoStepStatus::Interrupted);
}

#[test]
fn a_continuation_reuses_the_open_pending_entry() {
    let (scratch, root) = init_checked_out_repo("undo-continuation", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let first =
        begin_undo(path, head_scope(UndoKind::Rebase, "Rebase"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    let first_ref = scratch
        .repo
        .references_glob(&format!("{UNDO_REF_PREFIX}*"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .name()
        .unwrap()
        .to_owned();
    drop(first);

    write_merge_head(&scratch.repo, next);
    let second = begin_undo(path, continuation_scope(), environment).unwrap().unwrap();
    let second_ref = scratch
        .repo
        .references_glob(&format!("{UNDO_REF_PREFIX}*"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .name()
        .unwrap()
        .to_owned();
    assert_eq!(
        first_ref, second_ref,
        "a continuation must reuse the open entry, not create a new one"
    );

    remove_merge_head(&scratch.repo);
    finish_undo(path, second, environment).unwrap();
    let listing = list_undo_steps(path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(listing.entries[0].kind, UndoKind::Rebase);
}

#[test]
fn only_named_refs_are_compared_so_another_branchs_commit_is_not_recorded() {
    let (scratch, root) = init_checked_out_repo("undo-other-branch", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    set_branch(&scratch.repo, SECOND, root);

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    test_support::commit_child_tree(
        &scratch.repo,
        Some(&format!("refs/heads/{SECOND}")),
        root,
        &[("a.txt", "elsewhere\n")],
        "elsewhere",
        &test_support::test_signature(),
    );
    finish_undo(path, pending, environment).unwrap();

    assert!(
        list_undo_steps(path).unwrap().entries.is_empty(),
        "a commit that never touches a tracked ref must not be recorded"
    );
}

#[test]
fn finalize_history_purge_removes_every_undo_step() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let repo = Repository::init(path).unwrap();
    common::write_file(path, "safe", "base\n");
    common::write_file(path, ".env", "secret\n");
    test_support::stage(&repo, "safe");
    test_support::stage(&repo, ".env");
    test_support::commit_all(&repo, "root", None);
    let repo_path = path.to_str().unwrap().to_string();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let root = repo.head().unwrap().target().unwrap();
    let head_ref_name = repo.head().unwrap().name().unwrap().to_owned();
    let pending = begin_undo(&repo_path, head_scope(UndoKind::Commit, "Commit"), environment)
        .unwrap()
        .unwrap();
    test_support::commit_child_tree(
        &repo,
        Some(&head_ref_name),
        root,
        &[("safe", "changed\n")],
        "next",
        &test_support::test_signature(),
    );
    finish_undo(&repo_path, pending, environment).unwrap();
    assert_eq!(list_undo_steps(&repo_path).unwrap().entries.len(), 1);
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();

    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report = purge_history(path, &request, environment).unwrap();
    finalize_history_purge(path, &report.purge_id, environment).unwrap();

    assert!(list_undo_steps(&repo_path).unwrap().entries.is_empty());
    let references = repo.references_glob(&format!("{UNDO_REF_PREFIX}*")).unwrap().count();
    assert_eq!(references, 0, "finalize must remove every undo ledger ref");
    let markers = repo.commondir().join(UNDO_MARKER_DIR);
    let remaining = if markers.exists() { std::fs::read_dir(&markers).unwrap().count() } else { 0 };
    assert_eq!(remaining, 0, "finalize must remove every undo marker file");
}

fn craft_undo_entry(
    repo: &Repository,
    parent: git2::Oid,
    created_at_ms: i64,
    status: &str,
    mark: bool,
) -> String {
    let empty = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(empty).unwrap();
    let signature = git2::Signature::now("gitvane", "gitvane@localhost").unwrap();
    let parent_commit = repo.find_commit(parent).unwrap();
    let message = format!(
        "{{\"version\":1,\"kind\":\"deleteBranch\",\"label\":\"Delete branch\",\"worktree\":\"main\",\"createdAtMs\":{created_at_ms},\"status\":\"{status}\",\"refs\":[],\"trackStash\":false,\"stashBefore\":[]}}"
    );
    let commit_oid =
        repo.commit(None, &signature, &signature, &message, &tree, &[&parent_commit]).unwrap();
    repo.reference(&format!("{UNDO_REF_PREFIX}{commit_oid}"), commit_oid, false, "undo entry")
        .unwrap();
    if mark {
        let markers = repo.commondir().join(UNDO_MARKER_DIR);
        std::fs::create_dir_all(&markers).unwrap();
        std::fs::write(markers.join(commit_oid.to_string()), b"").unwrap();
    }
    commit_oid.to_string()
}

fn craft_undo_entry_protecting(repo: &Repository, parent: git2::Oid) -> String {
    craft_undo_entry(repo, parent, 0, "applied", true)
}

#[test]
fn a_branchs_unique_content_still_reported_when_an_undo_ref_protects_its_tip() {
    const BASE_FILE: &str = "base.txt";
    const OTHER_FILE: &str = "other.txt";
    const UNIQUE_FILE: &str = "unique.txt";
    const WIP_BRANCH: &str = "wip/feature";
    const GONE_MERGE_REF: &str = "refs/heads/wip/feature";
    const REMOTE_NAME: &str = "origin";
    const REMOTE_URL: &str = "https://example.test/ngg.git";

    let (scratch, root) =
        common::init_checked_out_repo("undo-branch-hygiene", MAIN, &[(BASE_FILE, "base\n")]);
    let repo = &scratch.repo;
    repo.remote(REMOTE_NAME, REMOTE_URL).unwrap();
    let base_tip = test_support::commit_child_tree(
        repo,
        None,
        root,
        &[(OTHER_FILE, "other\n")],
        "advance base",
        &test_support::test_signature(),
    );
    set_branch(repo, MAIN, base_tip);
    let diverged_tip = test_support::commit_child_tree(
        repo,
        None,
        root,
        &[(UNIQUE_FILE, "unique\n")],
        "add unique work",
        &test_support::test_signature(),
    );
    set_branch(repo, WIP_BRANCH, diverged_tip);
    let mut config = repo.config().unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.remote"), REMOTE_NAME).unwrap();
    config.set_str(&format!("branch.{WIP_BRANCH}.merge"), GONE_MERGE_REF).unwrap();
    drop(config);

    craft_undo_entry_protecting(repo, diverged_tip);

    let limits = git_engine::BranchHygieneLimits::bounded(64, 8, 64).unwrap();
    let verdict =
        git_engine::classify_local_branch(scratch.path(), MAIN, WIP_BRANCH, limits).unwrap();
    match verdict {
        shared_types::BranchHygieneVerdict::Gone { unique_content, .. } => {
            assert!(
                unique_content.is_some(),
                "an undo ledger ref must not hide a branch's unique content"
            );
        }
        other => panic!("expected Gone, got {other:?}"),
    }
}

#[test]
fn a_premature_finish_during_a_pause_leaves_the_entry_untouched_until_continue() {
    let (scratch, root) =
        init_checked_out_repo("undo-pause-then-continue", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;

    let pending =
        begin_undo(path, head_scope(UndoKind::Rebase, "Rebase"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    write_merge_head(&scratch.repo, next);

    finish_undo(path, pending, environment).unwrap();
    let paused_listing = list_undo_steps(path).unwrap();
    assert_eq!(
        paused_listing.entries.len(),
        1,
        "finishing while the operation is still paused must not drop or complete the entry"
    );
    assert_eq!(paused_listing.entries[0].status, UndoStepStatus::Pending);

    let continuation = begin_undo(path, continuation_scope(), environment).unwrap();
    assert!(continuation.is_some(), "the paused entry must still be open for a continuation");

    remove_merge_head(&scratch.repo);
    finish_undo(path, continuation.unwrap(), environment).unwrap();
    let final_listing = list_undo_steps(path).unwrap();
    assert_eq!(final_listing.entries.len(), 1);
    assert_eq!(final_listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(final_listing.entries[0].kind, UndoKind::Rebase);
}

#[test]
fn a_branch_created_while_a_merge_is_paused_keeps_the_merge_entry_open() {
    let (scratch, root) =
        init_checked_out_repo("undo-pause-other-step", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );

    let merge =
        begin_undo(path, head_scope(UndoKind::Merge, "Merge"), environment).unwrap().unwrap();
    write_merge_head(&scratch.repo, next);
    finish_undo(path, merge, environment).unwrap();

    let branch_scope = UndoScope {
        kind: UndoKind::CreateBranch,
        label: "Create branch".to_owned(),
        head: false,
        branches: vec![SECOND.to_owned()],
        tags: Vec::new(),
        stash: false,
        continuation: false,
    };
    let branch = begin_undo(path, branch_scope, environment).unwrap().unwrap();
    set_branch(&scratch.repo, SECOND, root);
    finish_undo(path, branch, environment).unwrap();

    let commit =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    set_branch(&scratch.repo, MAIN, next);
    remove_merge_head(&scratch.repo);
    finish_undo(path, commit, environment).unwrap();

    let listing = list_undo_steps(path).unwrap();
    let recorded: Vec<_> = listing.entries.iter().map(|step| (step.kind, step.status)).collect();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert!(recorded.contains(&(UndoKind::Merge, UndoStepStatus::Applied)), "{recorded:?}");
    assert!(recorded.contains(&(UndoKind::CreateBranch, UndoStepStatus::Applied)), "{recorded:?}");
}

#[test]
fn deleting_an_annotated_tag_protects_the_object_and_an_unchanged_attempt_releases_it() {
    let (scratch, root) = init_checked_out_repo("undo-tag-protect", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let repo = &scratch.repo;
    let signature = test_support::test_signature();
    let commit = repo.find_commit(root).unwrap();

    let kept_tag_oid =
        repo.tag("release", commit.as_object(), &signature, "release notes", false).unwrap();
    let pending =
        begin_undo(path, tag_scope(UndoKind::DeleteTag, "Delete tag", "release"), environment)
            .unwrap()
            .unwrap();
    repo.tag_delete("release").unwrap();
    finish_undo(path, pending, environment).unwrap();

    assert!(repo.find_reference("refs/tags/release").is_err());
    let kept_targets: Vec<_> = repo
        .references_glob(&format!("{UNDO_TAG_REF_PREFIX}*"))
        .unwrap()
        .map(|reference| reference.unwrap().target().unwrap())
        .collect();
    assert_eq!(
        kept_targets,
        vec![kept_tag_oid],
        "a deleted annotated tag's object must stay protected by the applied undo entry"
    );
    assert!(
        repo.find_object(kept_tag_oid, None).is_ok(),
        "the protected tag object must still be reachable"
    );
    let listing = list_undo_steps(path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(listing.entries[0].kind, UndoKind::DeleteTag);

    let unused_tag_oid =
        repo.tag("unused", commit.as_object(), &signature, "never deleted", false).unwrap();
    let unchanged =
        begin_undo(path, tag_scope(UndoKind::DeleteTag, "Delete tag", "unused"), environment)
            .unwrap()
            .unwrap();
    assert!(repo.find_object(unused_tag_oid, None).is_ok());
    finish_undo(path, unchanged, environment).unwrap();

    let remaining_targets: Vec<_> = repo
        .references_glob(&format!("{UNDO_TAG_REF_PREFIX}*"))
        .unwrap()
        .map(|reference| reference.unwrap().target().unwrap())
        .collect();
    assert_eq!(
        remaining_targets,
        vec![kept_tag_oid],
        "an unchanged attempt's tag protection ref must be cleaned up on drop"
    );
}

#[test]
fn tidy_does_not_refuse_the_operation_when_another_process_holds_the_entrys_lock() {
    let (scratch, root) = init_checked_out_repo("undo-contention", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let repo = &scratch.repo;

    let stale_id = craft_undo_entry_protecting(repo, root);
    let stale_ref = format!("{UNDO_REF_PREFIX}{stale_id}");
    let mut lock = repo.transaction().unwrap();
    lock.lock_ref(&stale_ref).unwrap();

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(repo, MAIN, next);
    finish_undo(path, pending, environment).unwrap();
    drop(lock);

    assert!(
        repo.find_reference(&stale_ref).is_ok(),
        "an entry contended by another process must survive tidying, not be lost or cause a refusal"
    );
    let listing = list_undo_steps(path).unwrap();
    assert!(listing.entries.iter().any(|step| step.status == UndoStepStatus::Applied));
}

#[test]
fn a_foreign_undo_entry_without_a_local_marker_is_left_alone() {
    let (scratch, root) = init_checked_out_repo("undo-foreign", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let repo = &scratch.repo;

    let foreign_id = craft_undo_entry(repo, root, now_ms(), "applied", false);
    let foreign_ref = format!("{UNDO_REF_PREFIX}{foreign_id}");

    let listing_before = list_undo_steps(path).unwrap();
    assert!(listing_before.entries.is_empty());
    assert!(
        listing_before.unreadable_entries.is_empty(),
        "a foreign entry is ordinary cross-clone noise, not an unreadable one"
    );

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(repo, MAIN, next);
    finish_undo(path, pending, environment).unwrap();

    assert!(repo.find_reference(&foreign_ref).is_ok(), "a foreign entry must survive tidying");
    let listing_after = list_undo_steps(path).unwrap();
    assert_eq!(listing_after.entries.len(), 1);
    assert!(listing_after.unreadable_entries.is_empty());
}

#[test]
fn prune_evicts_by_count_and_by_age_but_never_past_the_cap() {
    let (scratch, root) = init_checked_out_repo("undo-prune-budget", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let repo = &scratch.repo;

    let fresh_ms = now_ms();
    for _ in 0..UNDO_MAX_STEPS {
        craft_undo_entry(repo, root, fresh_ms, "applied", true);
    }
    let old_id = craft_undo_entry(repo, root, 0, "applied", true);
    let old_ref = format!("{UNDO_REF_PREFIX}{old_id}");
    assert_eq!(
        repo.references_glob(&format!("{UNDO_REF_PREFIX}*")).unwrap().count(),
        UNDO_MAX_STEPS + 1,
        "test setup must land exactly one over budget before the age-expired entry"
    );

    let pending =
        begin_undo(path, head_scope(UndoKind::Commit, "Commit"), environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(repo, MAIN, next);
    finish_undo(path, pending, environment).unwrap();

    assert!(
        repo.find_reference(&old_ref).is_err(),
        "an entry past the retention window must be pruned regardless of count"
    );
    let remaining = repo.references_glob(&format!("{UNDO_REF_PREFIX}*")).unwrap().count();
    assert_eq!(remaining, UNDO_MAX_STEPS, "the ledger must be pruned back to the step budget");
}
