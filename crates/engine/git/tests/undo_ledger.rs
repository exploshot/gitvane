use crate::common;

use common::{init_checked_out_repo, set_branch};
use engine_git::history_purge::{finalize_history_purge, purge_history};
use engine_git::{GitEnvironmentPolicy, UndoScope, begin_undo, finish_undo, list_undo_steps};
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

    set_branch(&scratch.repo, SECOND, root);
    let mut scope = head_scope(UndoKind::Commit, "Commit");
    scope.branches.push(SECOND.to_owned());
    let pending = begin_undo(path, scope, environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    set_branch(&scratch.repo, SECOND, next);
    finish_undo(path, pending, environment).unwrap();

    let listing = list_undo_steps(path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(listing.entries[0].kind, UndoKind::Commit);
    assert!(listing.unreadable_entries.is_empty());
    let effect = listing.entries[0].ref_effect.as_ref().unwrap();
    assert_eq!(effect.name, MAIN);
    assert_eq!(effect.before.as_deref(), Some(&root.to_string()[..7]));
    assert_eq!(effect.after.as_deref(), Some(&next.to_string()[..7]));
    assert_eq!(effect.additional_refs, 1);
    let mut wire = serde_json::to_value(&listing.entries[0]).unwrap();
    assert_eq!(wire["refEffect"]["name"], MAIN);
    assert_eq!(wire["refEffect"]["additionalRefs"], 1);
    assert_eq!(
        serde_json::from_value::<shared_types::UndoStep>(wire.clone()).unwrap(),
        listing.entries[0]
    );
    wire.as_object_mut().unwrap().remove("refEffect");
    assert!(serde_json::from_value::<shared_types::UndoStep>(wire).unwrap().ref_effect.is_none());
    let undone = engine_git::apply_undo(path, &undo_request(), environment).unwrap();
    assert_eq!(undone.step.ref_effect.as_ref(), Some(effect));
    let redone = engine_git::apply_redo(path, &undone.opposite, environment).unwrap();
    assert_eq!(redone.step.ref_effect.as_ref(), Some(effect));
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

    let limits = engine_git::BranchHygieneLimits::bounded(64, 8, 64).unwrap();
    let verdict =
        engine_git::classify_local_branch(scratch.path(), MAIN, WIP_BRANCH, limits).unwrap();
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
    let rebase = scratch.repo.path().join("rebase-merge");
    std::fs::create_dir(&rebase).unwrap();
    std::fs::write(rebase.join("orig-head"), format!("{root}\n")).unwrap();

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

    std::fs::remove_dir_all(&rebase).unwrap();
    finish_undo(path, continuation.unwrap(), environment).unwrap();
    let final_listing = list_undo_steps(path).unwrap();
    assert_eq!(final_listing.entries.len(), 1);
    assert_eq!(final_listing.entries[0].status, UndoStepStatus::Applied);
    assert_eq!(final_listing.entries[0].kind, UndoKind::Rebase);
}

#[test]
fn a_leftover_entry_is_not_continued_by_a_later_pause() {
    let (scratch, root) = init_checked_out_repo("undo-leftover", MAIN, &[("a.txt", "one\n")]);
    let path = scratch.path();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let signature = test_support::test_signature();
    let commit = |parent, text: &str| {
        let files = [("a.txt", text)];
        test_support::commit_child_tree(&scratch.repo, None, parent, &files, text, &signature)
    };
    let second = commit(root, "two\n");
    let third = commit(second, "three\n");

    drop(begin_undo(path, head_scope(UndoKind::CherryPick, "Cherry-pick"), environment).unwrap());
    set_branch(&scratch.repo, MAIN, second);

    write_merge_head(&scratch.repo, third);
    let amend =
        begin_undo(path, head_scope(UndoKind::Amend, "Amend"), environment).unwrap().unwrap();
    set_branch(&scratch.repo, MAIN, third);
    finish_undo(path, amend, environment).unwrap();
    remove_merge_head(&scratch.repo);

    let listing = list_undo_steps(path).unwrap();
    let recorded: Vec<_> = listing.entries.iter().map(|step| (step.kind, step.status)).collect();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert!(recorded.contains(&(UndoKind::Amend, UndoStepStatus::Applied)), "{recorded:?}");
    assert!(
        recorded.contains(&(UndoKind::CherryPick, UndoStepStatus::Interrupted)),
        "{recorded:?}"
    );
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
    for (_, age_ms) in (0..UNDO_MAX_STEPS).zip(0_i64..) {
        craft_undo_entry(repo, root, fresh_ms - age_ms, "applied", true);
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

fn undo_request() -> shared_types::UndoRequest {
    shared_types::UndoRequest { entry_id: None, expected_entry_oid: None, confirm_published: false }
}

fn force_checkout(repo: &Repository) {
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct UndoSnapshot {
    head: Vec<u8>,
    refs: std::collections::BTreeMap<String, git2::Oid>,
    index: git2::Oid,
    files: std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
    stashes: Vec<git2::Oid>,
}

fn undo_snapshot(repo: &Repository) -> UndoSnapshot {
    fn files(
        root: &std::path::Path,
        relative: &std::path::Path,
        output: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
    ) {
        for entry in std::fs::read_dir(root.join(relative)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".git" {
                continue;
            }
            let path = relative.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                files(root, &path, output);
            } else {
                output.insert(path, std::fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut content = std::collections::BTreeMap::new();
    files(repo.workdir().unwrap(), std::path::Path::new(""), &mut content);
    let refs = repo
        .references()
        .unwrap()
        .map(Result::unwrap)
        .filter(|reference| !reference.name().unwrap().starts_with("refs/ngg/"))
        .map(|reference| (reference.name().unwrap().to_owned(), reference.target().unwrap()))
        .collect();
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    UndoSnapshot {
        head: std::fs::read(repo.path().join("HEAD")).unwrap(),
        refs,
        index: index.write_tree().unwrap(),
        files: content,
        stashes: repo.reflog("refs/stash").unwrap().iter().map(|entry| entry.id_new()).collect(),
    }
}

#[test]
fn effects_table_covers_every_kind_with_exact_round_trips_or_typed_refusals() {
    use UndoKind::*;
    let kinds = [
        Commit,
        Amend,
        MergeCommit,
        ResetSoft,
        ResetMixed,
        ResetHard,
        Merge,
        Rebase,
        Checkout,
        CreateBranch,
        RenameBranch,
        DeleteBranch,
        CreateTag,
        DeleteTag,
        StashSave,
        StashApply,
        StashDrop,
        StashPop,
        CherryPick,
        Revert,
        HistoryEdit,
    ];
    let population =
        common::enum_variant_count(include_str!("../../../shared-types/src/undo.rs"), "UndoKind");
    let only_jujutsu = [
        EditCommit,
        MoveBranch,
        TrackBranch,
        ExchangeBranches,
        RemoveWorktree,
        Operation,
        SavedFolder,
    ];
    assert_eq!(kinds.len() + only_jujutsu.len(), population);
    assert!(population > 0);
    for kind in kinds {
        let (mut scratch, root) =
            init_checked_out_repo("undo-effects", MAIN, &[("a.txt", "one\n")]);
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let signature = test_support::test_signature();
        let next = test_support::commit_child_tree(
            &scratch.repo,
            None,
            root,
            &[("a.txt", "two\n")],
            "next",
            &signature,
        );
        let next = if kind == MergeCommit {
            let root_commit = scratch.repo.find_commit(root).unwrap();
            let side = scratch
                .repo
                .commit(
                    None,
                    &signature,
                    &signature,
                    "side",
                    &root_commit.tree().unwrap(),
                    &[&root_commit],
                )
                .unwrap();
            let side_commit = scratch.repo.find_commit(side).unwrap();
            scratch
                .repo
                .commit(
                    None,
                    &signature,
                    &signature,
                    "merge",
                    &scratch.repo.find_commit(next).unwrap().tree().unwrap(),
                    &[&root_commit, &side_commit],
                )
                .unwrap()
        } else {
            next
        };
        let mut scope = head_scope(kind, "operation");
        match kind {
            CreateBranch | RenameBranch | DeleteBranch => {
                scope.head = false;
                scope.branches = vec![SECOND.to_owned()];
                if kind != CreateBranch {
                    set_branch(&scratch.repo, SECOND, root);
                }
                if kind == RenameBranch {
                    scope.branches.push("renamed".to_owned());
                }
            }
            CreateTag | DeleteTag => {
                scope = tag_scope(kind, "tag", "release");
                if kind == DeleteTag {
                    scratch
                        .repo
                        .tag(
                            "release",
                            scratch.repo.find_commit(root).unwrap().as_object(),
                            &signature,
                            "annotated",
                            false,
                        )
                        .unwrap();
                }
            }
            StashSave | StashApply | StashDrop | StashPop => {
                scope.stash = true;
                std::fs::write(scratch.path.join("a.txt"), b"stash\n").unwrap();
                if kind != StashSave {
                    scratch.repo.stash_save2(&signature, Some("saved"), None).unwrap();
                }
            }
            _ => {}
        }
        let before = undo_snapshot(&scratch.repo);
        let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
        match kind {
            CreateBranch => set_branch(&scratch.repo, SECOND, root),
            DeleteBranch => scratch
                .repo
                .find_reference(&format!("refs/heads/{SECOND}"))
                .unwrap()
                .delete()
                .unwrap(),
            RenameBranch => {
                test_support::git(&scratch.path, &["branch", "-m", SECOND, "renamed"]);
            }
            CreateTag => {
                scratch
                    .repo
                    .tag(
                        "release",
                        scratch.repo.find_commit(root).unwrap().as_object(),
                        &signature,
                        "annotated",
                        false,
                    )
                    .unwrap();
            }
            DeleteTag => scratch.repo.tag_delete("release").unwrap(),
            StashSave => {
                scratch.repo.stash_save2(&signature, Some("saved"), None).unwrap();
            }
            StashApply => scratch.repo.stash_apply(0, None).unwrap(),
            StashDrop => scratch.repo.stash_drop(0).unwrap(),
            StashPop => scratch.repo.stash_pop(0, None).unwrap(),
            Checkout => {
                scratch.repo.set_head_detached(next).unwrap();
                force_checkout(&scratch.repo);
            }
            _ => {
                set_branch(&scratch.repo, MAIN, next);
                force_checkout(&scratch.repo);
            }
        }
        finish_undo(scratch.path(), pending, environment).unwrap();
        let after = undo_snapshot(&scratch.repo);
        if kind == StashApply {
            assert_eq!(before.stashes.len(), 1);
            assert!(list_undo_steps(scratch.path()).unwrap().entries.is_empty());
            assert_ne!(before.files, after.files);
            continue;
        }
        let undo = engine_git::apply_undo(scratch.path(), &undo_request(), environment);
        let outcome = undo.unwrap_or_else(|error| panic!("{kind:?}: {error}"));
        let moves_files = matches!(
            kind,
            MergeCommit
                | ResetHard
                | Merge
                | Rebase
                | Checkout
                | StashSave
                | CherryPick
                | Revert
                | HistoryEdit
        );
        assert_eq!(outcome.step.moves_files, moves_files, "{kind:?}");
        let listing = list_undo_steps(scratch.path()).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].moves_files, moves_files, "{kind:?}");
        assert_eq!(outcome.step.status, UndoStepStatus::Undone);
        let mut undone = before;
        if matches!(kind, Commit | Amend | ResetSoft | ResetMixed | StashPop) {
            undone.files = after.files.clone();
        }
        if matches!(kind, Commit | Amend | ResetSoft | StashPop) {
            undone.index = after.index;
        }
        assert_eq!(undo_snapshot(&scratch.repo), undone, "{kind:?}");
        let redo = engine_git::apply_redo(scratch.path(), &outcome.opposite, environment);
        assert_eq!(redo.unwrap().step.status, UndoStepStatus::Applied);
        let mut expected = after;
        if kind == StashSave {
            let renewed = scratch.repo.refname_to_id("refs/stash").unwrap();
            let original = expected.refs.insert("refs/stash".to_owned(), renewed).unwrap();
            assert_ne!(renewed, original);
            assert_eq!(
                scratch.repo.find_commit(renewed).unwrap().tree_id(),
                scratch.repo.find_commit(original).unwrap().tree_id()
            );
            expected.stashes[0] = renewed;
        }
        assert_eq!(undo_snapshot(&scratch.repo), expected, "{kind:?}");
    }
}

fn recorded_keep(scratch: &common::ScratchRepo, root: git2::Oid) -> git2::Oid {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::Merge, "Merge"), environment)
        .unwrap()
        .unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    force_checkout(&scratch.repo);
    finish_undo(scratch.path(), pending, environment).unwrap();
    next
}

#[test]
fn moved_refs_and_local_changes_refuse_without_changing_bytes_or_index() {
    for case in ["ref", "file", "index", "ignored"] {
        let (scratch, root) = init_checked_out_repo("undo-refusals", MAIN, &[("a.txt", "one\n")]);
        recorded_keep(&scratch, root);
        match case {
            "ref" => {
                let update = std::process::Command::new("git")
                    .args(["update-ref", "refs/heads/main", &root.to_string()])
                    .current_dir(&scratch.path)
                    .output()
                    .unwrap();
                assert!(update.status.success(), "{update:?}");
            }
            "file" => std::fs::write(scratch.path.join("a.txt"), b"local\n").unwrap(),
            "index" => {
                std::fs::write(scratch.path.join("a.txt"), b"staged\n").unwrap();
                test_support::stage(&scratch.repo, "a.txt");
                std::fs::write(scratch.path.join("a.txt"), b"two\n").unwrap();
            }
            "ignored" => {
                std::fs::remove_file(scratch.path.join("a.txt")).unwrap();
                std::fs::create_dir(scratch.path.join("a.txt")).unwrap();
                std::fs::write(scratch.path.join("a.txt/local"), b"ignored\n").unwrap();
                std::fs::write(scratch.repo.path().join("info/exclude"), b"a.txt/local\n").unwrap();
            }
            _ => unreachable!(),
        }
        let before = undo_snapshot(&scratch.repo);
        let outcome = engine_git::apply_undo(
            scratch.path(),
            &undo_request(),
            GitEnvironmentPolicy::ScrubInherited,
        );
        match case {
            "ref" => assert!(matches!(
                outcome,
                Err(shared_errors::Error::Undo {
                    reason: shared_errors::UndoRejection::RefMoved { .. }
                })
            )),
            _ => assert!(
                matches!(
                    outcome,
                    Err(shared_errors::Error::Undo {
                        reason: shared_errors::UndoRejection::LocalChanges { .. }
                    })
                ),
                "{case}: {outcome:?}"
            ),
        }
        assert_eq!(undo_snapshot(&scratch.repo), before, "{case}");
    }
}

#[test]
fn unrelated_staging_survives_keep_and_gc_keeps_redo_objects() {
    let (scratch, root) = init_checked_out_repo("undo-keep-gc", MAIN, &[("a.txt", "one\n")]);
    let next = recorded_keep(&scratch, root);
    std::fs::write(scratch.path.join("other"), b"staged elsewhere\n").unwrap();
    test_support::stage(&scratch.repo, "other");
    let original = undo_snapshot(&scratch.repo);
    let outcome = engine_git::apply_undo(
        scratch.path(),
        &undo_request(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read(scratch.path.join("other")).unwrap(), b"staged elsewhere\n");
    assert_eq!(
        scratch.repo.index().unwrap().get_path(std::path::Path::new("other"), 0).unwrap().id,
        scratch.repo.blob(b"staged elsewhere\n").unwrap()
    );
    let gc = std::process::Command::new("git")
        .args(["gc", "--prune=now"])
        .current_dir(&scratch.path)
        .output()
        .unwrap();
    assert!(gc.status.success(), "{gc:?}");
    assert!(scratch.repo.find_commit(next).is_ok());
    engine_git::apply_redo(scratch.path(), &outcome.opposite, GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(undo_snapshot(&scratch.repo), original);
}

#[test]
fn checked_out_elsewhere_and_open_operations_refuse() {
    let (scratch, root) = init_checked_out_repo("undo-worktree", MAIN, &[("a.txt", "one\n")]);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let scope = UndoScope {
        head: false,
        branches: vec![MAIN.to_owned()],
        ..head_scope(UndoKind::Merge, "Fast-forward")
    };
    let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "two\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    force_checkout(&scratch.repo);
    finish_undo(scratch.path(), pending, environment).unwrap();
    scratch.repo.set_head_detached(next).unwrap();
    let other_path = scratch.path.with_extension("other");
    let reference = scratch.repo.find_reference("refs/heads/main").unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    scratch.repo.worktree("other", &other_path, Some(&options)).unwrap();
    let path = scratch.path().to_owned();
    let before = undo_snapshot(&scratch.repo);
    let outcome =
        engine_git::apply_undo(&path, &undo_request(), GitEnvironmentPolicy::ScrubInherited);
    assert!(
        matches!(outcome, Err(shared_errors::Error::Undo { reason: shared_errors::UndoRejection::CheckedOutElsewhere { ref worktree_path, .. } }) if std::path::Path::new(worktree_path) == other_path)
    );
    assert_eq!(undo_snapshot(&scratch.repo), before);
    write_merge_head(&scratch.repo, root);
    assert!(matches!(
        engine_git::apply_undo(&path, &undo_request(), GitEnvironmentPolicy::ScrubInherited),
        Err(shared_errors::Error::Undo {
            reason: shared_errors::UndoRejection::OperationInProgress
        })
    ));
    std::fs::remove_dir_all(other_path).unwrap();
}

#[test]
fn first_commit_undo_leaves_an_unborn_branch_and_staged_content() {
    let scratch = common::init_repo("undo-first");
    scratch.repo.set_head("refs/heads/main").unwrap();
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::Commit, "First"), environment)
        .unwrap()
        .unwrap();
    common::write_file(&scratch.path, "a.txt", "first\n");
    test_support::stage(&scratch.repo, "a.txt");
    test_support::commit_all(&scratch.repo, "first", None);
    finish_undo(scratch.path(), pending, environment).unwrap();
    let before = undo_snapshot(&scratch.repo);
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert!(
        matches!(scratch.repo.head(), Err(error) if error.code() == git2::ErrorCode::UnbornBranch)
    );
    assert_eq!(std::fs::read(scratch.path.join("a.txt")).unwrap(), b"first\n");
    assert_eq!(scratch.repo.index().unwrap().write_tree().unwrap(), before.index);
    engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    assert_eq!(undo_snapshot(&scratch.repo), before);
}

#[test]
fn new_operations_supersede_redo_and_branch_configuration_round_trips() {
    let (scratch, root) = init_checked_out_repo("undo-config", MAIN, &[("a.txt", "one\n")]);
    use std::os::unix::fs::PermissionsExt;

    let environment = GitEnvironmentPolicy::ScrubInherited;
    set_branch(&scratch.repo, SECOND, root);
    scratch.repo.config().unwrap().set_str("branch.second.remote", "origin").unwrap();
    scratch.repo.config().unwrap().set_str("branch.second.merge", "refs/heads/upstream").unwrap();
    let scope = UndoScope {
        branches: vec![SECOND.to_owned()],
        head: false,
        ..head_scope(UndoKind::DeleteBranch, "Delete")
    };
    let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
    engine_git::delete_branch(
        scratch.path(),
        &shared_types::BranchDeleteRequest {
            branch_name: SECOND.to_owned(),
            force: true,
            expected_tip_oid: None,
        },
        environment,
    )
    .unwrap();
    finish_undo(scratch.path(), pending, environment).unwrap();
    let config_path = scratch.repo.commondir().join("config");
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o664)).unwrap();
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert_eq!(std::fs::metadata(&config_path).unwrap().permissions().mode() & 0o777, 0o664);
    let redone = engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    assert_eq!(std::fs::metadata(&config_path).unwrap().permissions().mode() & 0o777, 0o664);
    let undone = engine_git::apply_undo(scratch.path(), &redone.opposite, environment).unwrap();
    assert_eq!(
        scratch.repo.config().unwrap().get_string("branch.second.remote").unwrap(),
        "origin"
    );
    assert_eq!(
        scratch.repo.config().unwrap().get_string("branch.second.merge").unwrap(),
        "refs/heads/upstream"
    );
    let pending =
        begin_undo(scratch.path(), tag_scope(UndoKind::CreateTag, "Tag", "new"), environment)
            .unwrap()
            .unwrap();
    scratch
        .repo
        .tag_lightweight("new", scratch.repo.find_commit(root).unwrap().as_object(), false)
        .unwrap();
    finish_undo(scratch.path(), pending, environment).unwrap();
    let listing = list_undo_steps(scratch.path()).unwrap();
    assert_eq!(listing.entries.len(), 2);
    assert_eq!(
        listing.entries.iter().find(|step| step.entry_id == undone.step.entry_id).unwrap().status,
        UndoStepStatus::Superseded
    );
    assert!(matches!(
        engine_git::apply_redo(scratch.path(), &undone.opposite, environment),
        Err(shared_errors::Error::Undo { reason: shared_errors::UndoRejection::EntryChanged })
    ));
}

#[test]
fn undo_process_worker() {
    let Ok(path) = std::env::var("NGG_UNDO_PROCESS_REPOSITORY") else {
        return;
    };
    let result_file = std::env::var("NGG_UNDO_PROCESS_RESULT").unwrap();
    let result =
        engine_git::apply_undo(&path, &undo_request(), GitEnvironmentPolicy::ScrubInherited);
    std::fs::write(
        result_file,
        if result.is_ok() { b"ok".as_slice() } else { b"refused".as_slice() },
    )
    .unwrap();
}

#[test]
fn exactly_one_of_two_processes_can_undo_an_entry() {
    let (scratch, root) = init_checked_out_repo("undo-processes", MAIN, &[("a.txt", "one\n")]);
    recorded_keep(&scratch, root);
    let mut children = Vec::new();
    let mut results = Vec::new();
    for index in 0..2 {
        let result = scratch.repo.path().join(format!("undo-result-{index}"));
        children.push(
            test_support::test_process(&test_support::sibling_test("undo_process_worker"))
                .arg("--nocapture")
                .env("NGG_UNDO_PROCESS_REPOSITORY", scratch.path())
                .env("NGG_UNDO_PROCESS_RESULT", &result)
                .spawn()
                .unwrap(),
        );
        results.push(result);
    }
    assert_eq!(children.len(), 2);
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let replies: Vec<_> = results.iter().map(|path| std::fs::read(path).unwrap()).collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies.iter().filter(|reply| reply.as_slice() == b"ok").count(), 1);
    assert_eq!(scratch.repo.refname_to_id("refs/heads/main").unwrap(), root);
}

#[test]
fn a_conflicted_merge_continues_then_undoes_to_before_its_start() {
    let (scratch, root) =
        init_checked_out_repo("undo-merge-continue", MAIN, &[("a.txt", "base\n")]);
    let signature = test_support::test_signature();
    let ours = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "ours\n")],
        "ours",
        &signature,
    );
    let theirs = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "theirs\n")],
        "theirs",
        &signature,
    );
    set_branch(&scratch.repo, MAIN, ours);
    set_branch(&scratch.repo, SECOND, theirs);
    force_checkout(&scratch.repo);
    let before = undo_snapshot(&scratch.repo);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::Merge, "Merge"), environment)
        .unwrap()
        .unwrap();
    scratch
        .repo
        .merge(&[&scratch.repo.find_annotated_commit(theirs).unwrap()], None, None)
        .unwrap();
    assert!(scratch.repo.index().unwrap().has_conflicts());
    finish_undo(scratch.path(), pending, environment).unwrap();
    assert!(list_undo_steps(scratch.path()).unwrap().entries.is_empty());
    let continuation =
        begin_undo(scratch.path(), continuation_scope(), environment).unwrap().unwrap();
    std::fs::write(scratch.path.join("a.txt"), b"resolved\n").unwrap();
    test_support::stage(&scratch.repo, "a.txt");
    test_support::commit_staged_to(
        &scratch.repo,
        Some("HEAD"),
        &[ours, theirs],
        "resolve",
        &signature,
    );
    scratch.repo.cleanup_state().unwrap();
    finish_undo(scratch.path(), continuation, environment).unwrap();
    engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert_eq!(undo_snapshot(&scratch.repo), before);
}

#[cfg(unix)]
#[test]
fn a_failed_ref_publication_restores_files_and_the_exact_index() {
    let (scratch, root) =
        init_checked_out_repo("undo-publication-failure", MAIN, &[("a.txt", "one\n")]);
    recorded_keep(&scratch, root);
    std::fs::write(scratch.path.join("unrelated"), b"staged\n").unwrap();
    test_support::stage(&scratch.repo, "unrelated");
    let before = undo_snapshot(&scratch.repo);
    let hook = scratch.repo.path().join("hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    common::script_fixture::write_executable(
        &hook,
        r#"#!/bin/sh
if [ "$1" = prepared ]; then rm -- .git/refs/heads/main.lock; fi
"#,
    );
    let outcome = engine_git::apply_undo(
        scratch.path(),
        &undo_request(),
        GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(outcome.is_err(), "{outcome:?}");
    assert_eq!(undo_snapshot(&scratch.repo), before);
}

#[test]
fn redo_pop_refuses_edits_after_the_stash_was_restored() {
    let (mut scratch, _) = init_checked_out_repo("undo-pop-edits", MAIN, &[("a.txt", "base\n")]);
    let signature = test_support::test_signature();
    std::fs::write(scratch.path.join("a.txt"), b"saved\n").unwrap();
    scratch.repo.stash_save2(&signature, Some("saved"), None).unwrap();
    let scope = UndoScope { stash: true, ..head_scope(UndoKind::StashPop, "Pop") };
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
    scratch.repo.stash_pop(0, None).unwrap();
    finish_undo(scratch.path(), pending, environment).unwrap();
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    std::fs::write(scratch.path.join("a.txt"), b"later changes\n").unwrap();
    let before = undo_snapshot(&scratch.repo);
    let result = engine_git::apply_redo(scratch.path(), &undone.opposite, environment);
    assert!(
        matches!(
            result,
            Err(shared_errors::Error::Undo {
                reason: shared_errors::UndoRejection::LocalChanges { .. }
            })
        ),
        "{result:?}"
    );
    assert_eq!(undo_snapshot(&scratch.repo), before);
}

#[test]
fn native_rebase_moves_every_recorded_branch_back_together() {
    let (scratch, root) =
        init_checked_out_repo("undo-rebase-branches", MAIN, &[("a.txt", "base\n")]);
    let signature = test_support::test_signature();
    test_support::configure_identity(&scratch.repo, "Undo fixture", "undo@example.invalid");
    let middle = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("middle", "middle\n")],
        "middle",
        &signature,
    );
    let tip = test_support::commit_child_tree(
        &scratch.repo,
        None,
        middle,
        &[("a.txt", "tip\n")],
        "tip",
        &signature,
    );
    let base = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("new-base", "base\n")],
        "base",
        &signature,
    );
    set_branch(&scratch.repo, MAIN, tip);
    set_branch(&scratch.repo, SECOND, middle);
    force_checkout(&scratch.repo);
    let branches =
        engine_git::undo_rebase_branches(scratch.path(), Some(&root.to_string())).unwrap();
    assert_eq!(branches.len(), 2);
    assert!(branches.contains(&MAIN.to_owned()));
    assert!(branches.contains(&SECOND.to_owned()));
    let before = undo_snapshot(&scratch.repo);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let scope = UndoScope { branches, ..head_scope(UndoKind::Rebase, "Rebase") };
    let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
    let rebase = std::process::Command::new("git")
        .args([
            "-c",
            "rebase.updateRefs=true",
            "-c",
            "commit.gpgsign=false",
            "rebase",
            "--onto",
            &base.to_string(),
            &root.to_string(),
        ])
        .current_dir(&scratch.path)
        .output()
        .unwrap();
    assert!(rebase.status.success(), "{rebase:?}");
    assert_ne!(scratch.repo.refname_to_id("refs/heads/second").unwrap(), middle);
    finish_undo(scratch.path(), pending, environment).unwrap();
    let after = undo_snapshot(&scratch.repo);
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert_eq!(undo_snapshot(&scratch.repo), before);
    engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    assert_eq!(undo_snapshot(&scratch.repo), after);
}

#[test]
fn stash_save_restores_partial_staging_and_untracked_files_then_refuses_new_edits() {
    for flags in [git2::StashFlags::INCLUDE_UNTRACKED, git2::StashFlags::INCLUDE_IGNORED] {
        let (mut scratch, _) =
            init_checked_out_repo("undo-stash-index", MAIN, &[("a.txt", "base\n")]);
        std::fs::write(scratch.path.join("a.txt"), b"staged\n").unwrap();
        test_support::stage(&scratch.repo, "a.txt");
        std::fs::write(scratch.path.join("a.txt"), b"unstaged\n").unwrap();
        std::fs::write(scratch.path.join("untracked"), b"untracked\n").unwrap();
        std::fs::write(scratch.repo.path().join("info/exclude"), b"build/\n").unwrap();
        std::fs::create_dir(scratch.path.join("build")).unwrap();
        std::fs::write(scratch.path.join("build/cache"), b"ignored\n").unwrap();
        let before = undo_snapshot(&scratch.repo);
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let scope = UndoScope { stash: true, ..head_scope(UndoKind::StashSave, "Save") };
        let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
        scratch
            .repo
            .stash_save2(&test_support::test_signature(), Some("saved"), Some(flags))
            .unwrap();
        finish_undo(scratch.path(), pending, environment).unwrap();
        let mut after = undo_snapshot(&scratch.repo);
        let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
        assert_eq!(undo_snapshot(&scratch.repo), before);
        std::fs::write(scratch.path.join("a.txt"), b"later changes\n").unwrap();
        let edited = undo_snapshot(&scratch.repo);
        assert!(matches!(
            engine_git::apply_redo(scratch.path(), &undone.opposite, environment),
            Err(shared_errors::Error::Undo {
                reason: shared_errors::UndoRejection::LocalChanges { .. }
            })
        ));
        assert_eq!(undo_snapshot(&scratch.repo), edited);
        std::fs::write(scratch.path.join("a.txt"), b"unstaged\n").unwrap();
        engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
        let renewed = scratch.repo.refname_to_id("refs/stash").unwrap();
        after.refs.insert("refs/stash".to_owned(), renewed);
        after.stashes[0] = renewed;
        assert_eq!(undo_snapshot(&scratch.repo), after);
    }
}

fn stash_names(repo: &Repository) -> Vec<(Option<String>, String, String, i64, i32)> {
    repo.reflog("refs/stash")
        .unwrap()
        .iter()
        .map(|entry| {
            let signature = entry.committer();
            (
                entry.message().unwrap().map(str::to_owned),
                signature.name().unwrap().to_owned(),
                signature.email().unwrap().to_owned(),
                signature.when().seconds(),
                signature.when().offset_minutes(),
            )
        })
        .collect()
}

#[test]
fn stash_round_trips_preserve_each_name_committer_and_time() {
    for kind in [UndoKind::StashSave, UndoKind::StashDrop, UndoKind::StashPop] {
        let (mut scratch, _) =
            init_checked_out_repo("undo-stash-names", MAIN, &[("a.txt", "base\n")]);
        for index in 0..3 {
            let signature = git2::Signature::new(
                &format!("User {index}"),
                "stash@example.invalid",
                &git2::Time::new(1_700_000_000 + index * 60, 60),
            )
            .unwrap();
            std::fs::write(scratch.path.join("a.txt"), format!("stash {index}\n")).unwrap();
            scratch.repo.stash_save2(&signature, Some(&format!("name {index}")), None).unwrap();
        }
        let before = stash_names(&scratch.repo);
        assert_eq!(before.len(), 3);
        if kind == UndoKind::StashSave {
            std::fs::write(scratch.path.join("a.txt"), b"new save\n").unwrap();
        }
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let scope = UndoScope { stash: true, ..head_scope(kind, "Stash") };
        let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
        match kind {
            UndoKind::StashSave => {
                scratch
                    .repo
                    .stash_save2(&test_support::test_signature(), Some("new name"), None)
                    .unwrap();
            }
            UndoKind::StashDrop => scratch.repo.stash_drop(1).unwrap(),
            UndoKind::StashPop => scratch.repo.stash_pop(1, None).unwrap(),
            _ => unreachable!(),
        }
        finish_undo(scratch.path(), pending, environment).unwrap();
        let after = stash_names(&scratch.repo);
        let expected = if kind == UndoKind::StashSave {
            before
        } else {
            vec![before[1].clone(), before[0].clone(), before[2].clone()]
        };
        let mut request = undo_request();
        for _ in 0..2 {
            let undone = engine_git::apply_undo(scratch.path(), &request, environment).unwrap();
            assert_eq!(stash_names(&scratch.repo), expected, "{kind:?}");
            let redone =
                engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
            assert_eq!(stash_names(&scratch.repo), after, "{kind:?}");
            request = redone.opposite;
        }
    }
}

#[test]
fn branches_that_keep_commits_reachable_need_no_confirmation() {
    for kind in [UndoKind::CreateBranch, UndoKind::RenameBranch, UndoKind::DeleteBranch] {
        let (scratch, root) =
            init_checked_out_repo("undo-reachable-branch", MAIN, &[("a.txt", "base\n")]);
        scratch.repo.reference("refs/remotes/origin/main", root, false, "published").unwrap();
        if kind != UndoKind::CreateBranch {
            set_branch(&scratch.repo, SECOND, root);
        }
        let scope = UndoScope {
            branches: vec![SECOND.to_owned(), "renamed".to_owned()],
            ..head_scope(kind, "Branch")
        };
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
        match kind {
            UndoKind::CreateBranch => set_branch(&scratch.repo, SECOND, root),
            UndoKind::RenameBranch => {
                test_support::git(&scratch.path, &["branch", "-m", SECOND, "renamed"]);
            }
            UndoKind::DeleteBranch => scratch
                .repo
                .find_reference(&format!("refs/heads/{SECOND}"))
                .unwrap()
                .delete()
                .unwrap(),
            _ => unreachable!(),
        }
        finish_undo(scratch.path(), pending, environment).unwrap();
        let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
        assert!(!undone.step.moves_files);
        engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    }
}

#[test]
fn mixed_round_trips_preserve_marked_index_entries() {
    for (flags, extended) in [
        (git2::IndexEntryFlag::EXTENDED.bits(), git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()),
        (git2::IndexEntryFlag::VALID.bits(), 0),
        (git2::IndexEntryFlag::EXTENDED.bits(), git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits()),
    ] {
        let (scratch, root) = init_checked_out_repo(
            "undo-mixed-flags",
            MAIN,
            &[("a.txt", "base\n"), ("marked", "marked\n")],
        );
        let intent = extended == git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
        let marked_path = if intent { "intent" } else { "marked" };
        let mut index = scratch.repo.index().unwrap();
        let mut entry = index.get_path(std::path::Path::new("marked"), 0).unwrap();
        entry.flags |= flags;
        entry.flags_extended = extended;
        if intent {
            entry.path = marked_path.as_bytes().to_vec();
            entry.id = scratch.repo.blob(b"").unwrap();
            std::fs::write(scratch.path.join(marked_path), b"intent\n").unwrap();
        }
        index.add(&entry).unwrap();
        index.write().unwrap();
        if !intent && flags != git2::IndexEntryFlag::VALID.bits() {
            std::fs::remove_file(scratch.path.join(marked_path)).unwrap();
        }
        let next = test_support::commit_child_tree(
            &scratch.repo,
            None,
            root,
            &[("a.txt", "next\n"), ("marked", "marked\n")],
            "next",
            &test_support::test_signature(),
        );
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let pending =
            begin_undo(scratch.path(), head_scope(UndoKind::ResetMixed, "Mixed"), environment)
                .unwrap()
                .unwrap();
        set_branch(&scratch.repo, MAIN, next);
        let next_tree = scratch.repo.find_commit(next).unwrap().tree().unwrap();
        index.read_tree(&next_tree).unwrap();
        index.add(&entry).unwrap();
        index.write().unwrap();
        finish_undo(scratch.path(), pending, environment).unwrap();
        let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
        for request in [None, Some(undone.opposite)] {
            if let Some(request) = request {
                engine_git::apply_redo(scratch.path(), &request, environment).unwrap();
            }
            let mut actual = scratch.repo.index().unwrap();
            actual.read(true).unwrap();
            let actual = actual.get_path(std::path::Path::new(marked_path), 0).unwrap();
            assert_eq!(actual.flags & flags, flags);
            assert_eq!(actual.flags_extended, extended);
            assert_eq!(actual.id, entry.id);
        }
    }
}

#[test]
fn unrelated_ignored_directories_do_not_block_hard_reset_redo() {
    let (scratch, root) =
        init_checked_out_repo("undo-ignored-elsewhere", MAIN, &[("a.txt", "base\n")]);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::ResetHard, "Hard"), environment)
        .unwrap()
        .unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "next\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    force_checkout(&scratch.repo);
    finish_undo(scratch.path(), pending, environment).unwrap();
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    std::fs::write(scratch.repo.path().join("info/exclude"), b"build/\n").unwrap();
    std::fs::create_dir(scratch.path.join("build")).unwrap();
    std::fs::write(scratch.path.join("build/cache"), b"cache\n").unwrap();
    engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    assert_eq!(std::fs::read(scratch.path.join("build/cache")).unwrap(), b"cache\n");
    assert_eq!(std::fs::read(scratch.path.join("a.txt")).unwrap(), b"next\n");
}

#[test]
fn an_untracked_file_whose_name_differs_only_in_case_blocks_the_step() {
    let (scratch, root) = init_checked_out_repo("undo-case-clash", MAIN, &[("a.txt", "base\n")]);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::ResetHard, "Hard"), environment)
        .unwrap()
        .unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "base\n"), ("Foo.txt", "next\n")],
        "next",
        &test_support::test_signature(),
    );
    set_branch(&scratch.repo, MAIN, next);
    force_checkout(&scratch.repo);
    finish_undo(scratch.path(), pending, environment).unwrap();
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    std::fs::write(scratch.path.join("foo.txt"), b"mine\n").unwrap();
    let refused = engine_git::apply_redo(scratch.path(), &undone.opposite, environment);
    assert!(matches!(
        refused,
        Err(shared_errors::Error::Undo {
            reason: shared_errors::UndoRejection::LocalChanges { .. }
        })
    ));
    assert_eq!(std::fs::read(scratch.path.join("foo.txt")).unwrap(), b"mine\n");
}

#[test]
fn newer_entries_do_not_block_recording_superseding_or_other_undo() {
    let (scratch, root) = init_checked_out_repo("undo-newer-entry", MAIN, &[("a.txt", "base\n")]);
    recorded_keep(&scratch, root);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    let source = scratch
        .repo
        .find_commit(git2::Oid::from_str(&undone.step.expected_entry_oid).unwrap())
        .unwrap();
    let mut message: serde_json::Value = serde_json::from_str(source.message().unwrap()).unwrap();
    message["version"] = serde_json::json!(3);
    let signature = test_support::test_signature();
    let newer = scratch
        .repo
        .commit(
            None,
            &signature,
            &signature,
            &message.to_string(),
            &source.tree().unwrap(),
            &[&source],
        )
        .unwrap();
    scratch.repo.reference(&format!("{UNDO_REF_PREFIX}{newer}"), newer, false, "newer").unwrap();
    std::fs::write(scratch.repo.commondir().join(UNDO_MARKER_DIR).join(newer.to_string()), b"")
        .unwrap();
    let pending = begin_undo(scratch.path(), head_scope(UndoKind::Commit, "Commit"), environment)
        .unwrap()
        .unwrap();
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "base\n")],
        "next",
        &signature,
    );
    set_branch(&scratch.repo, MAIN, next);
    finish_undo(scratch.path(), pending, environment).unwrap();
    let listing = list_undo_steps(scratch.path()).unwrap();
    assert_eq!(listing.entries.len(), 2);
    assert_eq!(listing.unreadable_entries, vec![newer.to_string()]);
    assert!(listing.entries.iter().any(|entry| entry.status == UndoStepStatus::Superseded));
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert_eq!(scratch.repo.refname_to_id("refs/heads/main").unwrap(), root);
    engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    let request = shared_types::UndoRequest { entry_id: Some(newer.to_string()), ..undo_request() };
    assert!(matches!(
        engine_git::apply_undo(scratch.path(), &request, environment),
        Err(shared_errors::Error::Undo {
            reason: shared_errors::UndoRejection::UnsupportedFormat { version: 3 }
        })
    ));
}

#[test]
fn published_checks_skip_noncommit_remotes_and_share_stale_history() {
    for published in [false, true] {
        let (scratch, root) =
            init_checked_out_repo("undo-remote-walk", MAIN, &[("a.txt", "base\n")]);
        let next = recorded_keep(&scratch, root);
        set_branch(&scratch.repo, SECOND, next);
        let blob = scratch.repo.blob(b"not a commit").unwrap();
        scratch.repo.reference("refs/remotes/origin/blob", blob, false, "blob").unwrap();
        for index in 0..32 {
            scratch
                .repo
                .reference(&format!("refs/remotes/origin/stale-{index}"), root, false, "stale")
                .unwrap();
        }
        if published {
            scratch
                .repo
                .reference("refs/remotes/origin/published", next, false, "published")
                .unwrap();
        }
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let reset = engine_git::reset_branch(
            scratch.path(),
            &shared_types::ResetRequest {
                branch_name: MAIN.to_owned(),
                target_oid: root.to_string(),
                target_expression: None,
                mode: shared_types::ResetMode::Soft,
                expected_oid: None,
                confirm_without_backup: false,
                confirmed_unsaved_paths: Vec::new(),
            },
            environment,
        );
        assert_eq!(reset.is_err(), published, "{reset:?}");
        set_branch(&scratch.repo, MAIN, next);
        let outcome = engine_git::apply_undo(scratch.path(), &undo_request(), environment);
        if published {
            match outcome {
                Err(shared_errors::Error::Undo {
                    reason: shared_errors::UndoRejection::NeedsConfirmation { remotes },
                }) => {
                    assert_eq!(remotes, vec!["refs/remotes/origin/published (1)".to_owned()]);
                }
                other => panic!("{other:?}"),
            }
            engine_git::apply_undo(
                scratch.path(),
                &shared_types::UndoRequest { confirm_published: true, ..undo_request() },
                environment,
            )
            .unwrap();
        } else {
            outcome.unwrap();
        }
        assert_eq!(scratch.repo.refname_to_id("refs/heads/main").unwrap(), root);
    }
}

#[test]
fn checked_out_fast_forward_round_trips_files_and_index() {
    let (scratch, root) = init_checked_out_repo("undo-fast-forward", MAIN, &[("a.txt", "base\n")]);
    let next = test_support::commit_child_tree(
        &scratch.repo,
        None,
        root,
        &[("a.txt", "next\n"), ("added", "new\n")],
        "next",
        &test_support::test_signature(),
    );
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let before = undo_snapshot(&scratch.repo);
    let scope = UndoScope {
        head: false,
        branches: vec![MAIN.to_owned()],
        ..head_scope(UndoKind::Merge, "Fast-forward")
    };
    let pending = begin_undo(scratch.path(), scope, environment).unwrap().unwrap();
    engine_git::fast_forward_branch(
        scratch.path(),
        &shared_types::BranchFastForwardRequest {
            branch_name: MAIN.to_owned(),
            target: Some(next.to_string()),
            expected_tip_oid: Some(root.to_string()),
        },
    )
    .unwrap();
    finish_undo(scratch.path(), pending, environment).unwrap();
    let after = undo_snapshot(&scratch.repo);
    assert_ne!(before.index, after.index);
    assert_ne!(before.files, after.files);
    let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
    assert!(undone.step.moves_files);
    assert_eq!(undo_snapshot(&scratch.repo), before);
    assert!(test_support::git(&scratch.path, &["status", "--porcelain"]).is_empty());
    let redone = engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
    assert!(redone.step.moves_files);
    assert_eq!(undo_snapshot(&scratch.repo), after);
    assert!(test_support::git(&scratch.path, &["status", "--porcelain"]).is_empty());
}

#[test]
fn steps_with_identical_head_trees_do_not_report_file_moves() {
    for kind in [UndoKind::ResetHard, UndoKind::Checkout, UndoKind::Merge] {
        let (scratch, root) = init_checked_out_repo("undo-same-tree", MAIN, &[("a.txt", "base\n")]);
        let next = test_support::commit_child_tree(
            &scratch.repo,
            None,
            root,
            &[],
            "same tree",
            &test_support::test_signature(),
        );
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let pending = begin_undo(scratch.path(), head_scope(kind, "Same tree"), environment)
            .unwrap()
            .unwrap();
        if kind == UndoKind::Checkout {
            scratch.repo.set_head_detached(next).unwrap();
        } else {
            set_branch(&scratch.repo, MAIN, next);
        }
        finish_undo(scratch.path(), pending, environment).unwrap();
        let listing = list_undo_steps(scratch.path()).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert!(!listing.entries[0].moves_files);
        let undone = engine_git::apply_undo(scratch.path(), &undo_request(), environment).unwrap();
        assert!(!undone.step.moves_files);
        let redone = engine_git::apply_redo(scratch.path(), &undone.opposite, environment).unwrap();
        assert!(!redone.step.moves_files);
    }
}

#[test]
fn an_undo_runs_the_filter_program_and_a_failing_one_keeps_everything() {
    for fails in [false, true] {
        let (scratch, root) = init_checked_out_repo("undo-filtered", MAIN, &[("a.txt", "one\n")]);
        let path = scratch.path();
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let pending = begin_undo(path, head_scope(UndoKind::ResetHard, "Hard"), environment)
            .unwrap()
            .unwrap();
        let next = test_support::commit_child_tree(
            &scratch.repo,
            None,
            root,
            &[("a.txt", "two\n")],
            "next",
            &test_support::test_signature(),
        );
        set_branch(&scratch.repo, MAIN, next);
        force_checkout(&scratch.repo);
        finish_undo(path, pending, environment).unwrap();
        test_support::configure_upper_filter(&scratch.repo, "*.txt");
        if fails {
            test_support::break_upper_filter(&scratch.repo);
        }

        let undone = engine_git::apply_undo(path, &undo_request(), environment);

        let tip = scratch.repo.refname_to_id(&format!("refs/heads/{MAIN}")).unwrap();
        let content = std::fs::read_to_string(scratch.path.join("a.txt")).unwrap();
        if fails {
            let failed = undone.unwrap_err();
            assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
            assert_eq!((tip, content.as_str()), (next, "two\n"));
        } else {
            assert!(undone.unwrap().step.moves_files);
            assert_eq!((tip, content.as_str()), (root, "ONE\n"));
        }
    }
}
