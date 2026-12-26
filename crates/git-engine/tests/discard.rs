use crate::common;
use test_support::commit_child_tree;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, INITIAL_CONTENT, MAIN_BRANCH, TRACKED_FILE,
};
use common::write_file;
use git_engine::history_purge::{finalize_history_purge, purge_history};
use git2::{FileMode, Repository, WorktreeAddOptions};
use shared_errors::{DiscardRejection, Error};
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::{
    DiscardNotSavedReason, DiscardRestoreOutcome, DiscardRestoreStatus, ResetMode, ResetRequest,
};
use std::os::unix::fs::PermissionsExt;

const STAGED_FILE: &str = "staged-addition.txt";
const STAGED_CONTENT: &str = "new staged content\n";
const CHANGED_AFTER_DISCARD: &str = "changed again after the discard\n";
const RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn empty_tree(repo: &Repository) -> git2::Oid {
    repo.treebuilder(None).unwrap().write().unwrap()
}

fn conflicted(outcome: &DiscardRestoreOutcome) -> Vec<String> {
    outcome.conflicted_paths.iter().map(|conflict| conflict.path.clone()).collect()
}

fn try_reset_hard(repo_path: &str, target: git2::Oid) -> Result<Option<String>, Error> {
    git_engine::reset_branch(
        repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: target.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .map(|outcome| outcome.discard.discard_id)
}

fn reset_hard(repo_path: &str, target: git2::Oid) -> String {
    try_reset_hard(repo_path, target).unwrap().unwrap()
}

fn craft_discard_entry(
    repo: &Repository,
    before: git2::Oid,
    after: git2::Oid,
    created_at: i64,
) -> String {
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("before", before, i32::from(FileMode::Tree)).unwrap();
    builder.insert("after", after, i32::from(FileMode::Tree)).unwrap();
    for name in ["index-before", "index-after"] {
        builder.insert(name, empty_tree(repo), i32::from(FileMode::Tree)).unwrap();
    }
    let tree_oid = builder.write().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("gitvane", "gitvane@localhost").unwrap();
    let message = format!(
        "{{\"version\":1,\"operation\":\"paths\",\"createdAt\":{created_at},\"worktree\":\"main\",\"unsavedPaths\":[]}}"
    );
    let commit_oid = repo.commit(None, &signature, &signature, &message, &tree, &[]).unwrap();
    repo.reference(
        &format!("{DISCARD_REF_PREFIX}{commit_oid}"),
        commit_oid,
        false,
        "discard entry",
    )
    .unwrap();
    let markers = repo.commondir().join("gitvane/discards");
    std::fs::create_dir_all(&markers).unwrap();
    std::fs::write(markers.join(commit_oid.to_string()), b"").unwrap();
    commit_oid.to_string()
}

fn craft_aged_discard_entry(repo: &Repository, age_seconds: i64) -> String {
    let empty = empty_tree(repo);
    craft_discard_entry(repo, empty, empty, unix_now() - age_seconds)
}

fn assert_save_required_for(error: &Error, path: &str) {
    let Error::Discard { reason: DiscardRejection::SaveRequired { paths, reason } } = error else {
        panic!("expected a refusal before the discard, got {error}");
    };
    assert_eq!(paths, &[path.to_string()]);
    assert!(!reason.is_empty());
}

#[test]
fn standalone_cleanup_removes_expired_and_keeps_fresh_discards() {
    let fixture = BareRemoteFixture::new("discard-standalone-cleanup");
    let expired = craft_aged_discard_entry(&fixture.local, RETENTION_SECONDS + 1);
    let fresh = craft_aged_discard_entry(&fixture.local, 0);
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    assert_eq!(git_engine::list_discards(path).unwrap().entries.len(), 2);

    assert_eq!(
        git_engine::expire_discards(path, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .unwrap(),
        1
    );

    let entries = git_engine::list_discards(path).unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, fresh);
    assert_eq!(
        fixture
            .local
            .find_reference(&format!("{DISCARD_REF_PREFIX}{expired}"))
            .err()
            .map(|error| error.code()),
        Some(git2::ErrorCode::NotFound)
    );
}

#[test]
fn standalone_cleanup_runs_at_most_once_a_day() {
    let fixture = BareRemoteFixture::new("discard-cleanup-daily");
    craft_aged_discard_entry(&fixture.local, 0);
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    assert_eq!(git_engine::list_discards(path).unwrap().entries.len(), 1);
    assert_eq!(
        git_engine::expire_discards(path, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .unwrap(),
        0
    );
    let timestamp = fixture.local.commondir().join("gitvane/discards/last-cleanup");
    let completed = std::fs::metadata(&timestamp).unwrap().modified().unwrap();
    let expired = craft_aged_discard_entry(&fixture.local, RETENTION_SECONDS + 1);
    assert_eq!(git_engine::list_discards(path).unwrap().entries.len(), 2);

    assert_eq!(
        git_engine::expire_discards(path, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .unwrap(),
        0
    );

    assert_eq!(git_engine::list_discards(path).unwrap().entries.len(), 2);
    assert!(fixture.local.find_reference(&format!("{DISCARD_REF_PREFIX}{expired}")).is_ok());
    assert_eq!(std::fs::metadata(timestamp).unwrap().modified().unwrap(), completed);
}

#[test]
fn opening_is_read_only_and_writing_cleans_expired_discards() {
    let fixture = BareRemoteFixture::new("discard-open-cleanup");
    let expired = craft_aged_discard_entry(&fixture.local, RETENTION_SECONDS + 1);
    let fresh = craft_aged_discard_entry(&fixture.local, 0);
    assert_eq!(
        fixture.local.references_glob(&format!("{DISCARD_REF_PREFIX}*")).unwrap().count(),
        2
    );
    git_engine::repository_metadata(fixture.local.workdir().unwrap().to_str().unwrap()).unwrap();
    let expired_ref = format!("{DISCARD_REF_PREFIX}{expired}");
    assert!(fixture.local.find_reference(&expired_ref).is_ok());
    let workdir = fixture.local.workdir().unwrap();
    write_file(workdir, TRACKED_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(workdir.to_str().unwrap(), &[TRACKED_FILE.to_owned()], false, &[])
        .unwrap();
    assert_eq!(
        fixture.local.find_reference(&expired_ref).err().map(|error| error.code()),
        Some(git2::ErrorCode::NotFound)
    );
    assert!(fixture.local.find_reference(&format!("{DISCARD_REF_PREFIX}{fresh}")).is_ok());
}

#[test]
fn restore_paths_discard_can_be_restored_from_the_ledger() {
    let fixture = BareRemoteFixture::new("discard-restore-paths");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1, "restore_paths must leave exactly one ledger entry");
    assert!(listing.unreadable_entries.is_empty());

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(conflicted(&outcome), Vec::<String>::new());
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}

#[test]
fn restore_discard_refuses_to_overwrite_changes_made_after_the_discard() {
    let fixture = BareRemoteFixture::new("discard-restore-conflict");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    write_file(&workdir, TRACKED_FILE, CHANGED_AFTER_DISCARD);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Conflicted);
    assert_eq!(outcome.restored_paths, Vec::<String>::new());
    assert_eq!(conflicted(&outcome), vec![TRACKED_FILE.to_string()]);
    assert_eq!(
        std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(),
        CHANGED_AFTER_DISCARD,
        "a restore must never overwrite content written after the discard"
    );
}

#[test]
fn restore_paths_can_undo_itself_for_a_file_deleted_from_the_worktree() {
    let fixture = BareRemoteFixture::new("discard-deleted-file");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    std::fs::remove_file(workdir.join(TRACKED_FILE)).unwrap();
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert!(
        !workdir.join(TRACKED_FILE).exists(),
        "restoring the discard must bring back the deletion, not the file"
    );
}

#[test]
fn restore_paths_names_a_file_too_large_to_save_as_unsaved() {
    let fixture = BareRemoteFixture::new("discard-oversize");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    let oversized = vec![b'a'; (MAX_FILE_BYTES + 1) as usize];
    write_file(&workdir, TRACKED_FILE, oversized);
    let repo_path = workdir.to_str().unwrap().to_string();

    let error =
        git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap_err();
    assert_save_required_for(&error, TRACKED_FILE);
    assert_eq!(
        std::fs::metadata(workdir.join(TRACKED_FILE)).unwrap().len(),
        MAX_FILE_BYTES + 1,
        "a file without a backup must stay until the person confirms"
    );

    let outcome =
        git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], true, &[]).unwrap();
    assert_eq!(outcome.unsaved_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(
        outcome.discard_id, None,
        "nothing else changed, so an oversized file alone saves no entry"
    );
}

#[test]
fn restore_paths_saves_the_untracked_file_blocking_a_tracked_directory() {
    let scratch = common::init_repo("discard-blocker");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const NESTED_FILE: &str = "d/f.txt";
    const NESTED_INITIAL: &str = "nested initial\n";
    const BLOCKER_CONTENT: &str = "a plain file standing where a directory should be\n";
    std::fs::create_dir(workdir.join("d")).unwrap();
    test_support::write_and_stage(repo, NESTED_FILE, NESTED_INITIAL);
    test_support::commit_all(repo, "seed", None);
    std::fs::remove_dir_all(workdir.join("d")).unwrap();
    write_file(&workdir, "d", BLOCKER_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    let outcome =
        git_engine::restore_paths(&repo_path, &[NESTED_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(NESTED_FILE)).unwrap(), NESTED_INITIAL);
    assert!(
        outcome.discard_id.is_some(),
        "the file restore_paths had to delete to make room must be saved, not lost"
    );

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.entries[0].paths.iter().any(|path| path == "d"));
    assert!(listing.entries[0].paths.iter().any(|path| path == NESTED_FILE));
}

#[test]
fn restore_paths_discard_round_trips_crlf_content_through_git_filters() {
    let scratch = common::init_repo("discard-crlf");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const ATTRIBUTES_FILE: &str = ".gitattributes";
    const CRLF_FILE: &str = "windows.txt";
    const ATTRIBUTES: &str = "*.txt text eol=crlf\n";
    const ORIGINAL: &[u8] = b"line one\r\nline two\r\n";
    const EDITED: &[u8] = b"line one\r\nedited line two\r\n";
    repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
    test_support::write_and_stage(repo, ATTRIBUTES_FILE, ATTRIBUTES);
    test_support::write_and_stage(repo, CRLF_FILE, ORIGINAL);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, CRLF_FILE, EDITED);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[CRLF_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read(workdir.join(CRLF_FILE)).unwrap(), ORIGINAL);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(
        std::fs::read(workdir.join(CRLF_FILE)).unwrap(),
        EDITED,
        "CRLF content must round-trip exactly through the clean and smudge filters"
    );
}

#[test]
fn reset_hard_discard_can_be_restored_from_the_ledger() {
    let fixture = BareRemoteFixture::new("discard-reset-hard");
    let repo = &fixture.local;
    let head = repo.head().unwrap().target().unwrap();
    let workdir = repo.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    write_file(&workdir, STAGED_FILE, STAGED_CONTENT);
    test_support::stage(repo, STAGED_FILE);
    let repo_path = workdir.to_str().unwrap().to_string();

    let reset_outcome = git_engine::reset_branch(
        &repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: head.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    assert!(!workdir.join(STAGED_FILE).exists());

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1, "reset --hard must leave exactly one ledger entry");
    assert_eq!(
        reset_outcome.discard.discard_id.as_deref(),
        Some(listing.entries[0].id.as_str()),
        "a hard reset must return the id of the discard it just saved"
    );

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
    assert_eq!(std::fs::read_to_string(workdir.join(STAGED_FILE)).unwrap(), STAGED_CONTENT);

    let reopened = Repository::open(&repo_path).unwrap();
    let index = reopened.index().unwrap();
    assert!(
        index.get_path(Path::new(STAGED_FILE), 0).is_some(),
        "restoring a staged entry must re-stage it, not just write the worktree file"
    );
}

#[test]
fn restore_discard_refuses_an_entry_from_a_different_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let main_path = directory.path().join("main");
    let worktree_path = directory.path().join("wip");
    let main = Repository::init(&main_path).unwrap();
    write_file(&main_path, TRACKED_FILE, INITIAL_CONTENT);
    test_support::stage(&main, TRACKED_FILE);
    let base = test_support::commit_all(&main, "base", None);
    let base_commit = main.find_commit(base).unwrap();
    let branch = main.branch("wip", &base_commit, false).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    main.worktree("wip", &worktree_path, Some(&options)).unwrap();

    let main_repo_path = main_path.to_str().unwrap().to_string();
    write_file(&main_path, TRACKED_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(&main_repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    let listing = git_engine::list_discards(&main_repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    let worktree_repo_path = worktree_path.to_str().unwrap().to_string();
    let foreign_listing = git_engine::list_discards(&worktree_repo_path).unwrap();
    assert!(
        foreign_listing.entries.is_empty(),
        "a discard made in another worktree must not be listed here"
    );

    let error =
        git_engine::restore_discard(&worktree_repo_path, &listing.entries[0].id).unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::ForeignWorktree { .. } }));
}

#[test]
fn mirror_fetch_with_a_foreign_discard_entry_is_harmless() {
    let fixture = BareRemoteFixture::new("discard-mirror-clone");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    let clone_path = fixture.root().join("mirror-clone");
    let clone_output = std::process::Command::new("git")
        .args(["clone", repo_path.as_str(), clone_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(clone_output.status.success(), "{}", String::from_utf8_lossy(&clone_output.stderr));
    let fetch_output = test_support::git_command(clone_path.to_str().unwrap())
        .args(["fetch", "origin", "+refs/ngg/*:refs/ngg/*"])
        .output()
        .unwrap();
    assert!(fetch_output.status.success(), "{}", String::from_utf8_lossy(&fetch_output.stderr));

    let id = &listing.entries[0].id;
    let clone = clone_path.to_str().unwrap();
    let fetched = git_engine::list_discards(clone).unwrap();
    assert!(fetched.entries.is_empty(), "a fetched entry must not be listed as made here");
    assert_eq!(fetched.unreadable_entries, vec![id.clone()]);
    assert_eq!(fetched.budget_bytes_used, 0);
    let error = git_engine::restore_discard(clone, id).unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::ForeignClone { .. } }));
    assert_eq!(
        std::fs::read_to_string(clone_path.join(TRACKED_FILE)).unwrap(),
        INITIAL_CONTENT,
        "a fetched discard entry must not change the working files on its own"
    );
}

#[test]
fn a_discard_past_the_retention_window_is_evicted_by_the_next_save() {
    let fixture = BareRemoteFixture::new("discard-retention-eviction");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    let repo_path = workdir.to_str().unwrap().to_string();
    let old_id = craft_aged_discard_entry(&fixture.local, RETENTION_SECONDS + 1);
    assert!(fixture.local.find_reference(&format!("{DISCARD_REF_PREFIX}{old_id}")).is_ok());

    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "the aged entry must be evicted by the save that follows it"
    );
    assert_ne!(listing.entries[0].id, old_id);
    assert!(
        fixture.local.find_reference(&format!("{DISCARD_REF_PREFIX}{old_id}")).is_err(),
        "the evicted entry's ref must be gone"
    );
}

#[test]
fn an_unreadable_entry_is_reported_and_never_auto_evicted() {
    let fixture = BareRemoteFixture::new("discard-unreadable");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    let repo_path = workdir.to_str().unwrap().to_string();

    let bogus_blob = repo.blob(b"not a discard entry").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("garbage", bogus_blob, git2::FileMode::Blob.into()).unwrap();
    let tree_oid = builder.write().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("gitvane", "gitvane@localhost").unwrap();
    let commit_oid =
        repo.commit(None, &signature, &signature, "not a discard entry", &tree, &[]).unwrap();
    const CORRUPT_ID: &str = "999999999";
    repo.reference(&format!("refs/ngg/discard/{CORRUPT_ID}"), commit_oid, false, "discard entry")
        .unwrap();

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert!(listing.entries.is_empty());
    assert_eq!(listing.unreadable_entries, vec![CORRUPT_ID.to_string()]);

    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();

    assert!(
        repo.find_reference(&format!("refs/ngg/discard/{CORRUPT_ID}")).is_ok(),
        "an unreadable entry must never be auto-evicted, even when a later save runs cleanup"
    );
    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.unreadable_entries, vec![CORRUPT_ID.to_string()]);

    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    git_engine::delete_discard(&repo_path, CORRUPT_ID, environment).unwrap();
    assert!(git_engine::list_discards(&repo_path).unwrap().unreadable_entries.is_empty());
}

#[test]
fn finalize_history_purge_removes_every_saved_discard() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let repo = Repository::init(path).unwrap();
    write_file(path, "safe", "base\n");
    write_file(path, ".env", "secret\n");
    test_support::stage(&repo, "safe");
    test_support::stage(&repo, ".env");
    test_support::commit_all(&repo, "root", None);

    let repo_path = path.to_str().unwrap().to_string();
    write_file(path, "safe", "uncommitted change\n");
    git_engine::restore_paths(&repo_path, &["safe".to_string()], false, &[]).unwrap();
    let before = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(before.entries.len(), 1, "a discard entry must exist before the purge runs");

    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let after = git_engine::list_discards(&repo_path).unwrap();
    assert!(after.entries.is_empty(), "finalize must remove every saved discard");
}

#[test]
fn discard_hunk_restores_one_hunk_while_a_sibling_hunk_in_the_same_file_stays() {
    let scratch = common::init_repo("discard-hunk-sibling");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const FILE: &str = "two-hunks.txt";
    const BASE: &str =
        "alpha\nctx1\nctx2\nctx3\nctx4\nctx5\nctx6\nctx7\nctx8\nctx9\nctx10\nfoxtrot\n";
    const EDITED: &str =
        "ALPHA\nctx1\nctx2\nctx3\nctx4\nctx5\nctx6\nctx7\nctx8\nctx9\nctx10\nFOXTROT\n";
    test_support::write_and_stage(repo, FILE, BASE);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, FILE, EDITED);
    let repo_path = workdir.to_str().unwrap().to_string();

    let diff =
        git_engine::get_diff_file(&repo_path, &shared_types::DiffTarget::WorkdirToIndex, FILE)
            .unwrap();
    assert_eq!(diff.hunks.len(), 2, "the fixture must produce exactly two separate hunks");
    let first_hunk_selection = diff.hunks[0].selection.clone().unwrap();

    let outcome = git_engine::discard_hunk(&repo_path, &first_hunk_selection, false).unwrap();
    assert!(outcome.discard_id.is_some());
    let content = std::fs::read_to_string(workdir.join(FILE)).unwrap();
    assert!(content.starts_with("alpha\n"), "the discarded hunk must be reverted");
    assert!(content.contains("FOXTROT"), "the sibling hunk must survive the discard");

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let restored = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(restored.status, DiscardRestoreStatus::Applied);
    assert_eq!(
        std::fs::read_to_string(workdir.join(FILE)).unwrap(),
        EDITED,
        "restoring must bring back the discarded hunk exactly"
    );
}

#[test]
fn reset_hard_discard_restores_staged_and_unstaged_changes_to_one_file() {
    let fixture = BareRemoteFixture::new("discard-reset-hard-mixed");
    let repo = &fixture.local;
    let head = repo.head().unwrap().target().unwrap();
    let workdir = repo.workdir().unwrap().to_path_buf();
    const STAGED_MIDDLE: &str = "staged change\n";
    write_file(&workdir, TRACKED_FILE, STAGED_MIDDLE);
    test_support::stage(repo, TRACKED_FILE);
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::reset_branch(
        &repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: head.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
    assert!(outcome.unstaged_paths.is_empty());

    let reopened = Repository::open(&repo_path).unwrap();
    let index = reopened.index().unwrap();
    let entry = index.get_path(Path::new(TRACKED_FILE), 0).unwrap();
    let blob = reopened.find_blob(entry.id).unwrap();
    assert_eq!(
        blob.content(),
        STAGED_MIDDLE.as_bytes(),
        "the staged content must come back exactly, distinct from the workdir content"
    );
}

#[test]
fn reset_hard_discard_saves_an_untracked_file_that_collides_with_the_target() {
    let fixture = BareRemoteFixture::new("discard-reset-hard-untracked-collision");
    let repo = &fixture.local;
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let workdir = repo.workdir().unwrap().to_path_buf();
    const COLLIDE_FILE: &str = "collide.txt";
    const TRACKED_CONTENT: &str = "tracked content\n";
    const SCRATCH_CONTENT: &str = "untracked scratch content\n";
    let target = commit_child_tree(
        repo,
        None,
        head.id(),
        &[(COLLIDE_FILE, TRACKED_CONTENT)],
        "adds collide file",
        &test_support::test_signature(),
    );
    write_file(&workdir, COLLIDE_FILE, SCRATCH_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::reset_branch(
        &repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: target.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(COLLIDE_FILE)).unwrap(), TRACKED_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.entries[0].paths.iter().any(|path| path == COLLIDE_FILE));

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(
        std::fs::read_to_string(workdir.join(COLLIDE_FILE)).unwrap(),
        SCRATCH_CONTENT,
        "the untracked file reset --hard overwrote must come back exactly"
    );
}

#[test]
#[cfg(all(unix, not(target_os = "macos")))]
fn restore_paths_round_trips_a_non_utf8_file_name() {
    use std::os::unix::ffi::OsStrExt;

    let scratch = common::init_repo("discard-non-utf8-name");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    let raw_name: &[u8] = b"na\xffme.txt";
    let encoded_name = format!(
        "git-raw-path:{}",
        raw_name.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    );
    const INITIAL: &[u8] = b"initial\n";
    const EDITED: &[u8] = b"edited\n";
    let target = workdir.join(std::ffi::OsStr::from_bytes(raw_name));
    std::fs::write(&target, INITIAL).unwrap();
    {
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(std::ffi::OsStr::from_bytes(raw_name))).unwrap();
        index.write().unwrap();
    }
    test_support::commit_all(repo, "seed", None);
    std::fs::write(&target, EDITED).unwrap();
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, std::slice::from_ref(&encoded_name), false, &[]).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), INITIAL);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].paths, vec![encoded_name.clone()]);

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read(&target).unwrap(), EDITED);
}

#[test]
fn restore_discard_refuses_a_crafted_entry_naming_a_dot_git_path() {
    let scratch = common::init_repo("discard-crafted-dot-git");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    test_support::write_and_stage(repo, TRACKED_FILE, INITIAL_CONTENT);
    test_support::commit_all(repo, "seed", None);
    let repo_path = workdir.to_str().unwrap().to_string();

    let head_blob = repo.blob(b"owned\n").unwrap();
    let mut git_dir_builder = repo.treebuilder(None).unwrap();
    git_dir_builder.insert("HEAD", head_blob, i32::from(FileMode::Blob)).unwrap();
    let git_dir_tree = git_dir_builder.write().unwrap();
    let mut raw_tree = b"40000 .git\0".to_vec();
    raw_tree.extend_from_slice(git_dir_tree.as_bytes());
    let malicious_tree = repo.odb().unwrap().write(git2::ObjectType::Tree, &raw_tree).unwrap();
    let empty = empty_tree(repo);

    let id = craft_discard_entry(repo, malicious_tree, empty, unix_now());

    let head_before = std::fs::read(workdir.join(".git").join("HEAD")).unwrap();
    let error = git_engine::restore_discard(&repo_path, &id).unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::CorruptEntry { .. } }));
    assert_eq!(
        std::fs::read(workdir.join(".git").join("HEAD")).unwrap(),
        head_before,
        "a crafted entry must never be allowed to touch the real .git directory"
    );
}

#[test]
#[cfg(unix)]
fn restore_discard_refuses_a_crafted_entry_through_a_symlinked_parent() {
    let scratch = common::init_repo("discard-crafted-symlink-escape");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    test_support::write_and_stage(repo, TRACKED_FILE, INITIAL_CONTENT);
    test_support::commit_all(repo, "seed", None);
    let repo_path = workdir.to_str().unwrap().to_string();

    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), workdir.join("escape")).unwrap();

    let stolen_blob = repo.blob(b"stolen\n").unwrap();
    let mut escape_builder = repo.treebuilder(None).unwrap();
    escape_builder.insert("stolen.txt", stolen_blob, i32::from(FileMode::Blob)).unwrap();
    let escape_tree = escape_builder.write().unwrap();
    let mut root_builder = repo.treebuilder(None).unwrap();
    root_builder.insert("escape", escape_tree, i32::from(FileMode::Tree)).unwrap();
    let malicious_tree = root_builder.write().unwrap();
    let empty = empty_tree(repo);

    let id = craft_discard_entry(repo, malicious_tree, empty, unix_now());

    let outcome = git_engine::restore_discard(&repo_path, &id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Conflicted);
    assert_eq!(conflicted(&outcome), vec!["escape/stolen.txt".to_string()]);
    assert!(
        !outside.path().join("stolen.txt").exists(),
        "a crafted entry must never be allowed to write through a symlinked parent"
    );
}

#[test]
fn restore_paths_discards_one_file_while_another_has_an_open_conflict() {
    let scratch = common::init_repo("discard-alongside-conflict");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const CONFLICT_FILE: &str = "conflict.txt";
    const OTHER_FILE: &str = "other.txt";
    const OTHER_BASE: &str = "base other\n";
    test_support::write_and_stage(repo, CONFLICT_FILE, "base\n");
    test_support::write_and_stage(repo, OTHER_FILE, OTHER_BASE);
    test_support::commit_all(repo, "base", None);
    let repo_path = workdir.to_str().unwrap().to_string();

    let ancestor_blob = repo.blob(b"base\n").unwrap();
    let ours_blob = repo.blob(b"mainline\n").unwrap();
    let theirs_blob = repo.blob(b"feature\n").unwrap();
    {
        let mut index = repo.index().unwrap();
        index.remove_path(Path::new(CONFLICT_FILE)).unwrap();
        for (stage, blob) in [(1u16, ancestor_blob), (2u16, ours_blob), (3u16, theirs_blob)] {
            let entry = git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: blob,
                flags: stage << 12,
                flags_extended: 0,
                path: CONFLICT_FILE.as_bytes().to_vec(),
            };
            index.add(&entry).unwrap();
        }
        index.write().unwrap();
    }
    write_file(
        &workdir,
        CONFLICT_FILE,
        "<<<<<<< ours\nmainline\n=======\nfeature\n>>>>>>> theirs\n",
    );
    write_file(&workdir, OTHER_FILE, "dirty unrelated change\n");

    let outcome =
        git_engine::restore_paths(&repo_path, &[OTHER_FILE.to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(OTHER_FILE)).unwrap(), OTHER_BASE);
    assert!(outcome.discard_id.is_some());

    let reopened = Repository::open(&repo_path).unwrap();
    let index = reopened.index().unwrap();
    assert!(index.has_conflicts(), "the unrelated conflict must still be open after the discard");
    let conflict_stage_count =
        index.iter().filter(|entry| entry.path == CONFLICT_FILE.as_bytes()).count();
    assert_eq!(conflict_stage_count, 3, "all three conflict stages for the other file must remain");
}

#[test]
fn restore_discard_leaves_a_directory_standing_at_a_saved_path_untouched() {
    let fixture = BareRemoteFixture::new("discard-restore-directory-blocks");
    let repo = &fixture.local;
    let head = repo.head().unwrap().target().unwrap();
    let workdir = repo.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::reset_branch(
        &repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: head.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    std::fs::remove_file(workdir.join(TRACKED_FILE)).unwrap();
    std::fs::create_dir(workdir.join(TRACKED_FILE)).unwrap();
    write_file(&workdir, &format!("{TRACKED_FILE}/inside.txt"), "untouched\n");

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Conflicted);
    assert!(
        workdir.join(TRACKED_FILE).is_dir(),
        "a directory standing at a saved path must never be removed"
    );
    assert_eq!(
        std::fs::read_to_string(workdir.join(TRACKED_FILE).join("inside.txt")).unwrap(),
        "untouched\n"
    );
    assert_eq!(conflicted(&outcome), vec![TRACKED_FILE.to_string()]);
}

#[test]
fn finalize_history_purge_refusal_keeps_the_saved_discard() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let repo = Repository::init(path).unwrap();
    write_file(path, "safe", "base\n");
    write_file(path, ".env", "secret\n");
    test_support::stage(&repo, "safe");
    test_support::stage(&repo, ".env");
    test_support::commit_all(&repo, "root", None);

    let repo_path = path.to_str().unwrap().to_string();
    write_file(path, "safe", "uncommitted change\n");
    git_engine::restore_paths(&repo_path, &["safe".to_string()], false, &[]).unwrap();
    let before = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(before.entries.len(), 1, "a discard entry must exist before the purge runs");

    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let marker = path.join(".git/gitvane/purges").join(format!("{}.finalizing", report.purge_id));
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "not-the-purge-id").unwrap();

    let error = finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::HistoryPurgeRefused { .. }));

    let after = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(after.entries.len(), 1, "a refused finalize must not remove the saved discard");
    assert_eq!(after.entries[0].id, before.entries[0].id);
}

#[test]
fn restore_paths_dot_saves_only_the_file_that_actually_changed() {
    let scratch = common::init_repo("discard-restore-dot-only-changed");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const UNCHANGED_FILE: &str = "unchanged.txt";
    const UNCHANGED_CONTENT: &str = "never touched\n";
    test_support::write_and_stage(repo, TRACKED_FILE, INITIAL_CONTENT);
    test_support::write_and_stage(repo, UNCHANGED_FILE, UNCHANGED_CONTENT);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[".".to_string()], false, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    assert_eq!(std::fs::read_to_string(workdir.join(UNCHANGED_FILE)).unwrap(), UNCHANGED_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(
        listing.entries[0].paths,
        vec![TRACKED_FILE.to_string()],
        "restoring the whole repository must save only the file that actually changed"
    );
}

#[test]
fn reset_hard_discard_saves_a_staged_file_edited_again_unstaged() {
    let fixture = BareRemoteFixture::new("discard-reset-hard-staged-then-edited");
    let repo = &fixture.local;
    let head = repo.head().unwrap().target().unwrap();
    let workdir = repo.workdir().unwrap().to_path_buf();
    const NEW_FILE: &str = "new.rs";
    const FIRST_STAGED_CONTENT: &str = "first\n";
    const EDITED_CONTENT: &str = "first\nsecond\n";
    write_file(&workdir, NEW_FILE, FIRST_STAGED_CONTENT);
    test_support::stage(repo, NEW_FILE);
    write_file(&workdir, NEW_FILE, EDITED_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::reset_branch(
        &repo_path,
        &ResetRequest {
            branch_name: MAIN_BRANCH.to_string(),
            target_oid: head.to_string(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!workdir.join(NEW_FILE).exists());

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(
        std::fs::read_to_string(workdir.join(NEW_FILE)).unwrap(),
        EDITED_CONTENT,
        "the unstaged edit on top of a staged new file must survive a reset --hard"
    );
}

#[test]
fn discard_refuses_to_run_when_the_backup_cannot_be_written() {
    let scratch = common::init_repo("discard-save-write-refused");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    test_support::write_and_stage(repo, TRACKED_FILE, INITIAL_CONTENT);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    let refs_dir = repo.path().join("refs");
    let original_mode = std::fs::metadata(&refs_dir).unwrap().permissions();
    std::fs::set_permissions(&refs_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]);
    std::fs::set_permissions(&refs_dir, original_mode).unwrap();

    let error = result.unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::SaveRequired { .. } }));
    assert_eq!(
        std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT,
        "the discard must not run when the backup ref cannot be written"
    );
}

#[test]
fn restore_paths_refuses_a_link_leaving_the_worktree_and_saves_the_rest_once_confirmed() {
    let scratch = common::init_repo("discard-one-leaving-link");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const LINK: &str = "link";
    const OUTSIDE: &str = "../outside";
    const NORMAL: &str = "normal.txt";
    const INITIAL: &str = "initial\n";
    const EDITED_NORMAL: &str = "edited normal\n";
    test_support::write_and_stage(repo, NORMAL, INITIAL);
    std::os::unix::fs::symlink(NORMAL, workdir.join(LINK)).unwrap();
    test_support::stage(repo, LINK);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, NORMAL, EDITED_NORMAL);
    std::fs::remove_file(workdir.join(LINK)).unwrap();
    std::os::unix::fs::symlink(OUTSIDE, workdir.join(LINK)).unwrap();
    let repo_path = workdir.to_str().unwrap().to_string();

    let error = git_engine::restore_paths(&repo_path, &[".".to_string()], false, &[]).unwrap_err();
    assert_save_required_for(&error, LINK);
    assert_eq!(std::fs::read_to_string(workdir.join(NORMAL)).unwrap(), EDITED_NORMAL);
    assert_eq!(std::fs::read_link(workdir.join(LINK)).unwrap(), Path::new(OUTSIDE));

    let outcome = git_engine::restore_paths(&repo_path, &[".".to_string()], true, &[]).unwrap();
    assert_eq!(
        std::fs::read_to_string(workdir.join(NORMAL)).unwrap(),
        INITIAL,
        "the good path must still be restored"
    );
    assert_eq!(outcome.unsaved_paths, vec![LINK.to_string()]);
    assert!(
        outcome.discard_id.is_some(),
        "the normal file's backup must not be lost because the link could not be saved"
    );

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].paths, vec![NORMAL.to_string()]);

    let restored = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(restored.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(workdir.join(NORMAL)).unwrap(), EDITED_NORMAL);
    assert_eq!(restored.not_restored_paths, vec![LINK.to_string()]);
}

#[test]
fn restore_paths_refuses_when_before_content_exceeds_the_repository_budget() {
    let scratch = common::init_repo("discard-too-large-total");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const FILE_COUNT: usize = 11;
    let file_bytes = MAX_FILE_BYTES - (1024 * 1024);
    let mut names = Vec::new();
    for index in 0..FILE_COUNT {
        let name = format!("big-{index}.bin");
        write_file(&workdir, &name, b"seed\n");
        test_support::stage(repo, &name);
        names.push(name);
    }
    test_support::commit_all(repo, "seed big files", None);
    for (index, name) in names.iter().enumerate() {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new().write(true).open(workdir.join(name)).unwrap();
        file.set_len(file_bytes).unwrap();
        file.seek(SeekFrom::Start(file_bytes - 1)).unwrap();
        file.write_all(&[index as u8 + 1]).unwrap();
    }
    let repo_path = workdir.to_str().unwrap().to_string();

    let error = git_engine::restore_paths(&repo_path, &names, false, &[]).unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::SaveRequired { .. } }));
    for name in &names {
        assert_eq!(
            std::fs::metadata(workdir.join(name)).unwrap().len(),
            file_bytes,
            "the restore must not run while the backup cannot be saved"
        );
    }

    let outcome = git_engine::restore_paths(&repo_path, &names, true, &[]).unwrap();
    assert_eq!(outcome.not_saved, Some(DiscardNotSavedReason::TooLarge));
    for name in &names {
        assert_eq!(
            std::fs::read_to_string(workdir.join(name)).unwrap(),
            "seed\n",
            "with explicit confirmation the restore proceeds without a backup"
        );
    }
}

#[test]
fn restore_paths_refuses_a_confirmed_retry_whose_lost_set_no_longer_matches() {
    let fixture = BareRemoteFixture::new("discard-confirmed-mismatch");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    let oversized = vec![b'a'; (MAX_FILE_BYTES + 1) as usize];
    write_file(&workdir, TRACKED_FILE, oversized);
    let repo_path = workdir.to_str().unwrap().to_string();

    let error =
        git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap_err();
    assert_save_required_for(&error, TRACKED_FILE);

    let wrong_confirmation = ["a-different-file.txt".to_string()];
    let retry = git_engine::restore_paths(
        &repo_path,
        &[TRACKED_FILE.to_string()],
        true,
        &wrong_confirmation,
    )
    .unwrap_err();
    assert_save_required_for(&retry, TRACKED_FILE);
    assert_eq!(
        std::fs::metadata(workdir.join(TRACKED_FILE)).unwrap().len(),
        MAX_FILE_BYTES + 1,
        "a confirmed set that no longer matches what is actually lost must not discard anything"
    );
}

#[test]
fn restore_paths_names_every_path_when_one_file_is_unsaveable_and_the_total_is_too_large() {
    let scratch = common::init_repo("discard-partial-plus-total-too-large");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const FILE_COUNT: usize = 11;
    let file_bytes = MAX_FILE_BYTES - (1024 * 1024);
    let mut names = Vec::new();
    for index in 0..FILE_COUNT {
        let name = format!("big-{index}.bin");
        write_file(&workdir, &name, b"seed\n");
        test_support::stage(repo, &name);
        names.push(name);
    }
    const OVERSIZED: &str = "oversized.bin";
    write_file(&workdir, OVERSIZED, b"seed\n");
    test_support::stage(repo, OVERSIZED);
    names.push(OVERSIZED.to_string());
    test_support::commit_all(repo, "seed big files", None);
    for name in names.iter().take(FILE_COUNT) {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new().write(true).open(workdir.join(name)).unwrap();
        file.set_len(file_bytes).unwrap();
        file.seek(SeekFrom::Start(file_bytes - 1)).unwrap();
        file.write_all(&[1]).unwrap();
    }
    write_file(&workdir, OVERSIZED, vec![b'a'; (MAX_FILE_BYTES + 1) as usize]);
    let repo_path = workdir.to_str().unwrap().to_string();

    let Error::Discard { reason: DiscardRejection::SaveRequired { paths, .. } } =
        git_engine::restore_paths(&repo_path, &names, false, &[]).unwrap_err()
    else {
        panic!("expected a refusal naming every path");
    };
    let mut expected = names.clone();
    expected.sort();
    let mut actual = paths;
    actual.sort();
    assert_eq!(
        actual, expected,
        "a total-size refusal must name every path, including the one already unsaveable on its own"
    );
}

#[test]
fn discard_hunk_ref_exists_before_a_failing_action_leaves_a_backup() {
    let scratch = common::init_repo("discard-hunk-ref-before-action");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const NESTED: &str = "locked/two-hunks.txt";
    const BASE: &str =
        "alpha\nctx1\nctx2\nctx3\nctx4\nctx5\nctx6\nctx7\nctx8\nctx9\nctx10\nfoxtrot\n";
    const EDITED: &str =
        "ALPHA\nctx1\nctx2\nctx3\nctx4\nctx5\nctx6\nctx7\nctx8\nctx9\nctx10\nFOXTROT\n";
    test_support::write_and_stage(repo, NESTED, BASE);
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, NESTED, EDITED);
    let repo_path = workdir.to_str().unwrap().to_string();

    let diff =
        git_engine::get_diff_file(&repo_path, &shared_types::DiffTarget::WorkdirToIndex, NESTED)
            .unwrap();
    assert_eq!(diff.hunks.len(), 2, "the fixture must produce exactly two separate hunks");
    let selection = diff.hunks[0].selection.clone().unwrap();

    let locked_dir = workdir.join("locked");
    let original_mode = std::fs::metadata(&locked_dir).unwrap().permissions();
    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = git_engine::discard_hunk(&repo_path, &selection, false);
    std::fs::set_permissions(&locked_dir, original_mode).unwrap();

    let error = result.unwrap_err();
    let Error::DiscardInterrupted { id, .. } = &error else {
        panic!("a failed action must name the entry saved before it, got {error}");
    };

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "the backup must already be on disk although the action itself failed"
    );
    assert_eq!(&listing.entries[0].id, id);
    assert_eq!(listing.entries[0].paths, vec![NESTED.to_string()]);
}

#[test]
fn restore_discard_brings_back_mixed_line_endings_byte_for_byte() {
    let scratch = common::init_repo("discard-mixed-line-endings");
    let repo = &scratch.repo;
    let workdir = scratch.path.clone();
    const MIXED: &[u8] = b"one\r\nchanged\n";
    repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
    test_support::write_and_stage(repo, ".gitattributes", "* text=auto\n");
    test_support::write_and_stage(repo, TRACKED_FILE, "one\ntwo\n");
    test_support::commit_all(repo, "seed", None);
    write_file(&workdir, TRACKED_FILE, MIXED);
    let repo_path = workdir.to_str().unwrap().to_string();

    let discarded =
        git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]).unwrap();
    let outcome = git_engine::restore_discard(&repo_path, &discarded.discard_id.unwrap()).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read(workdir.join(TRACKED_FILE)).unwrap(), MIXED);
}

#[test]
fn restore_discard_works_file_by_file_and_after_the_clone_moved() {
    let directory = tempfile::tempdir().unwrap();
    let first_path = directory.path().join("first");
    let moved_path = directory.path().join("moved");
    const OTHER_FILE: &str = "other.txt";
    let repo = Repository::init(&first_path).unwrap();
    test_support::write_and_stage(&repo, TRACKED_FILE, INITIAL_CONTENT);
    test_support::write_and_stage(&repo, OTHER_FILE, INITIAL_CONTENT);
    test_support::commit_all(&repo, "seed", None);
    write_file(&first_path, TRACKED_FILE, DIRTY_CONTENT);
    write_file(&first_path, OTHER_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(first_path.to_str().unwrap(), &[".".to_string()], false, &[])
        .unwrap();
    drop(repo);

    std::fs::rename(&first_path, &moved_path).unwrap();
    write_file(&moved_path, OTHER_FILE, CHANGED_AFTER_DISCARD);
    let repo_path = moved_path.to_str().unwrap();
    let listing = git_engine::list_discards(repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1, "a moved clone must keep its discards");

    let outcome = git_engine::restore_discard(repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Conflicted);
    assert_eq!(outcome.restored_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(conflicted(&outcome), vec![OTHER_FILE.to_string()]);
    assert_eq!(std::fs::read_to_string(moved_path.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
    assert_eq!(
        std::fs::read_to_string(moved_path.join(OTHER_FILE)).unwrap(),
        CHANGED_AFTER_DISCARD
    );
}

#[test]
fn restore_discard_refuses_a_symlink_that_leaves_the_worktree() {
    let scratch = common::init_repo("discard-crafted-escaping-link");
    let repo = &scratch.repo;
    const LINK: &str = "link";
    let target = repo.blob(b"../outside").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(LINK, target, i32::from(FileMode::Link)).unwrap();
    let before = builder.write().unwrap();
    let id = craft_discard_entry(repo, before, empty_tree(repo), unix_now());

    let outcome = git_engine::restore_discard(scratch.path.to_str().unwrap(), &id).unwrap();
    assert_eq!(conflicted(&outcome), vec![LINK.to_string()]);
    assert!(std::fs::symlink_metadata(scratch.path.join(LINK)).is_err());
}

#[test]
fn restore_discard_compares_every_file_before_it_brings_back_gitattributes() {
    let fixture = BareRemoteFixture::new("discard-gitattributes");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    const ATTRIBUTES_FILE: &str = ".gitattributes";
    const TEXT_FILE: &str = "notes.txt";
    const EDITED: &str = "edited\n";
    repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
    test_support::write_and_stage(repo, ATTRIBUTES_FILE, "*.txt text eol=crlf\n");
    test_support::write_and_stage(repo, TEXT_FILE, "one\n");
    let parent = repo.head().unwrap().target();
    let head = test_support::commit_all(repo, "attributes", parent);
    write_file(&workdir, ATTRIBUTES_FILE, "");
    write_file(&workdir, TEXT_FILE, EDITED);
    let repo_path = workdir.to_str().unwrap();

    let id = reset_hard(repo_path, head);
    assert_eq!(std::fs::read_to_string(workdir.join(TEXT_FILE)).unwrap(), "one\r\n");

    let outcome = git_engine::restore_discard(repo_path, &id).unwrap();
    assert_eq!(conflicted(&outcome), Vec::<String>::new());
    assert_eq!(std::fs::read_to_string(workdir.join(TEXT_FILE)).unwrap(), EDITED);
    assert_eq!(std::fs::read_to_string(workdir.join(ATTRIBUTES_FILE)).unwrap(), "");
}

#[test]
fn reset_hard_keeps_a_submodule_and_saves_its_staged_pointer() {
    let fixture = BareRemoteFixture::new("discard-submodule-pointer");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    const MODULE: &str = "module";
    let module = Repository::init(workdir.join(MODULE)).unwrap();
    test_support::write_and_stage(&module, TRACKED_FILE, INITIAL_CONTENT);
    let module_first = test_support::commit_all(&module, "first", None);
    let stage_pointer = || {
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(MODULE)).unwrap();
        index.write().unwrap();
        index.get_path(Path::new(MODULE), 0).unwrap().id
    };
    let first = stage_pointer();
    let parent = repo.head().unwrap().target();
    let head = test_support::commit_all(repo, "add module", parent);
    test_support::write_and_stage(&module, TRACKED_FILE, DIRTY_CONTENT);
    test_support::commit_all(&module, "second", Some(module_first));
    let second = stage_pointer();
    assert_ne!(first, second);
    let repo_path = workdir.to_str().unwrap();
    let pointer = || {
        let index = Repository::open(repo_path).unwrap().index().unwrap();
        index.get_path(Path::new(MODULE), 0).unwrap().id
    };

    let id = reset_hard(repo_path, head);
    assert_eq!(pointer(), first);
    assert_eq!(
        std::fs::read_to_string(workdir.join(MODULE).join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT
    );

    git_engine::restore_discard(repo_path, &id).unwrap();
    assert_eq!(pointer(), second);
}

#[test]
fn reset_hard_saves_line_endings_that_git_sees_as_unchanged() {
    let fixture = BareRemoteFixture::new("discard-reset-line-endings");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    const TEXT_FILE: &str = "notes.txt";
    const MIXED: &str = "one\r\ntwo\n";
    repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
    test_support::write_and_stage(repo, ".gitattributes", "* text=auto\n");
    test_support::write_and_stage(repo, TEXT_FILE, "one\ntwo\n");
    let parent = repo.head().unwrap().target();
    let head = test_support::commit_all(repo, "attributes", parent);
    write_file(&workdir, TEXT_FILE, MIXED);
    let repo_path = workdir.to_str().unwrap();

    let id = reset_hard(repo_path, head);
    git_engine::restore_discard(repo_path, &id).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TEXT_FILE)).unwrap(), MIXED);
}

#[test]
fn restore_paths_leaves_a_marked_file_alone_until_it_is_named() {
    let fixture = BareRemoteFixture::new("discard-marked-file");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    let parent = repo.head().unwrap().target();
    test_support::write_and_stage(repo, STAGED_FILE, STAGED_CONTENT);
    test_support::commit_all(repo, "second file", parent);
    test_support::git(&workdir, &["update-index", "--skip-worktree", TRACKED_FILE]);
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap();
    let read = |path: &str| std::fs::read_to_string(workdir.join(path)).unwrap();
    let restore = |path: &str| {
        git_engine::restore_paths(repo_path, &[path.to_string()], false, &[]).unwrap().discard_id
    };

    assert_eq!(restore("."), None);
    assert_eq!(read(TRACKED_FILE), DIRTY_CONTENT);

    write_file(&workdir, STAGED_FILE, DIRTY_CONTENT);
    assert!(restore(".").is_some());
    assert_eq!(read(STAGED_FILE), STAGED_CONTENT);
    assert_eq!(read(TRACKED_FILE), DIRTY_CONTENT);

    let id = restore(TRACKED_FILE).unwrap();
    assert_eq!(read(TRACKED_FILE), INITIAL_CONTENT);
    git_engine::restore_discard(repo_path, &id).unwrap();
    assert_eq!(read(TRACKED_FILE), DIRTY_CONTENT);
}

#[test]
fn reset_hard_refuses_to_replace_a_clean_submodule_with_a_file() {
    let fixture = BareRemoteFixture::new("discard-submodule-replaced");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    const MODULE: &str = "module";
    let parent = repo.head().unwrap().target();
    test_support::write_and_stage(repo, MODULE, STAGED_CONTENT);
    let target = test_support::commit_all(repo, "a file", parent);
    std::fs::remove_file(workdir.join(MODULE)).unwrap();
    let module = Repository::init(workdir.join(MODULE)).unwrap();
    test_support::write_and_stage(&module, TRACKED_FILE, INITIAL_CONTENT);
    test_support::commit_all(&module, "first", None);
    test_support::stage(repo, MODULE);
    test_support::commit_all(repo, "a submodule", Some(target));

    let error = try_reset_hard(workdir.to_str().unwrap(), target).unwrap_err();

    assert_save_required_for(&error, MODULE);
    assert_eq!(
        std::fs::read_to_string(workdir.join(MODULE).join(TRACKED_FILE)).unwrap(),
        INITIAL_CONTENT
    );
}

#[test]
fn reset_hard_saves_an_assume_unchanged_edit_of_the_same_size() {
    let fixture = BareRemoteFixture::new("discard-assume-unchanged");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    let edited = INITIAL_CONTENT.to_uppercase();
    test_support::git(&workdir, &["update-index", "--assume-unchanged", TRACKED_FILE]);
    write_file(&workdir, TRACKED_FILE, &edited);
    let repo_path = workdir.to_str().unwrap();

    let id = reset_hard(repo_path, repo.head().unwrap().target().unwrap());
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    git_engine::restore_discard(repo_path, &id).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), edited);
}

#[test]
fn restoring_a_file_runs_the_filter_program_and_a_failing_one_keeps_it() {
    let fixture = BareRemoteFixture::new("discard-restore-filtered");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    let repo_path = workdir.to_str().unwrap().to_string();
    test_support::configure_upper_filter(&fixture.local, "*");
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let restore = || git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()], false, &[]);

    restore().unwrap();
    let filtered = INITIAL_CONTENT.to_ascii_uppercase();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), filtered);

    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    test_support::break_upper_filter(&fixture.local);
    let failed = restore().unwrap_err();
    assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}
