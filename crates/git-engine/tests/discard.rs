use crate::common;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, INITIAL_CONTENT, MAIN_BRANCH, TRACKED_FILE,
};
use common::write_file;
use git_engine::history_purge::{finalize_history_purge, purge_history};
use git2::{Repository, WorktreeAddOptions};
use shared_errors::{DiscardRejection, Error};
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::{DiscardRestoreStatus, ResetMode, ResetRequest};

const STAGED_FILE: &str = "staged-addition.txt";
const STAGED_CONTENT: &str = "new staged content\n";
const CHANGED_AFTER_DISCARD: &str = "changed again after the discard\n";
const RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn craft_aged_discard_entry(repo: &Repository, id: &str, age_seconds: i64) {
    let when = git2::Time::new(unix_now() - age_seconds, 0);
    let signature = git2::Signature::new("gitvane", "gitvane@localhost", &when).unwrap();
    let tree = repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    let base = repo.commit(None, &signature, &signature, "base", &tree, &[]).unwrap();
    let base_commit = repo.find_commit(base).unwrap();
    let index = repo.commit(None, &signature, &signature, "index", &tree, &[&base_commit]).unwrap();
    let index_commit = repo.find_commit(index).unwrap();
    let worktree = repo.path().to_str().unwrap();
    let message = format!("discard-format: 1\noperation: paths\nworktree: {worktree}\n");
    let commit_oid = repo
        .commit(None, &signature, &signature, &message, &tree, &[&base_commit, &index_commit])
        .unwrap();
    repo.reference(&format!("refs/ngg/discard/{id}"), commit_oid, false, "discard entry").unwrap();
}

#[test]
fn restore_paths_discard_can_be_restored_from_the_ledger() {
    let fixture = BareRemoteFixture::new("discard-restore-paths");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1, "restore_paths must leave exactly one ledger entry");
    assert!(listing.unreadable_entries.is_empty());

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Applied);
    assert_eq!(outcome.conflicted_paths, Vec::<String>::new());
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), DIRTY_CONTENT);
}

#[test]
fn restore_discard_refuses_to_overwrite_changes_made_after_the_discard() {
    let fixture = BareRemoteFixture::new("discard-restore-conflict");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    write_file(&workdir, TRACKED_FILE, CHANGED_AFTER_DISCARD);

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    let outcome = git_engine::restore_discard(&repo_path, &listing.entries[0].id).unwrap();
    assert_eq!(outcome.status, DiscardRestoreStatus::Conflicted);
    assert_eq!(outcome.restored_paths, Vec::<String>::new());
    assert_eq!(outcome.conflicted_paths, vec![TRACKED_FILE.to_string()]);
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

    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();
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
    let oversized = vec![b'a'; (git_engine::DISCARD_MAX_FILE_BYTES + 1) as usize];
    write_file(&workdir, TRACKED_FILE, oversized);
    let repo_path = workdir.to_str().unwrap().to_string();

    let outcome = git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();
    assert_eq!(outcome.discard.unsaved_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(
        outcome.discard.discard_id, None,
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
    test_support::commit_blobs(repo, Some("HEAD"), None, &[(NESTED_FILE, NESTED_INITIAL)], "seed");
    std::fs::remove_dir_all(workdir.join("d")).unwrap();
    write_file(&workdir, "d", BLOCKER_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();

    let outcome = git_engine::restore_paths(&repo_path, &[NESTED_FILE.to_string()]).unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(NESTED_FILE)).unwrap(), NESTED_INITIAL);
    assert!(
        outcome.discard.discard_id.is_some(),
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

    git_engine::restore_paths(&repo_path, &[CRLF_FILE.to_string()]).unwrap();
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
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(workdir.join(TRACKED_FILE)).unwrap(), INITIAL_CONTENT);
    assert!(!workdir.join(STAGED_FILE).exists());

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1, "reset --hard must leave exactly one ledger entry");
    assert_eq!(
        reset_outcome.discard_id.as_deref(),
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
    git_engine::restore_paths(&main_repo_path, &[TRACKED_FILE.to_string()]).unwrap();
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
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();
    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.entries.len(), 1);

    let clone_path = fixture.root().join("mirror-clone");
    let clone_output = std::process::Command::new("git")
        .args(["clone", repo_path.as_str(), clone_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(clone_output.status.success(), "{}", String::from_utf8_lossy(&clone_output.stderr));
    let fetch_output = std::process::Command::new("git")
        .args(["-C", clone_path.to_str().unwrap(), "fetch", "origin", "+refs/ngg/*:refs/ngg/*"])
        .output()
        .unwrap();
    assert!(fetch_output.status.success(), "{}", String::from_utf8_lossy(&fetch_output.stderr));

    let clone_repo_path = clone_path.to_str().unwrap().to_string();
    let foreign_listing = git_engine::list_discards(&clone_repo_path).unwrap();
    assert!(
        foreign_listing.entries.is_empty(),
        "a discard ref carried in by a mirror-style fetch must never be listed as this clone's own"
    );

    let error = git_engine::restore_discard(&clone_repo_path, &listing.entries[0].id).unwrap_err();
    assert!(matches!(error, Error::Discard { reason: DiscardRejection::ForeignWorktree { .. } }));
}

#[test]
fn a_discard_past_the_retention_window_is_evicted_by_the_next_save() {
    let fixture = BareRemoteFixture::new("discard-retention-eviction");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    let repo_path = workdir.to_str().unwrap().to_string();
    const OLD_ID: &str = "999999999";
    craft_aged_discard_entry(&fixture.local, OLD_ID, RETENTION_SECONDS + 1);
    assert!(fixture.local.find_reference(&format!("refs/ngg/discard/{OLD_ID}")).is_ok());

    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "the aged entry must be evicted by the save that follows it"
    );
    assert_ne!(listing.entries[0].id, OLD_ID);
    assert!(
        fixture.local.find_reference(&format!("refs/ngg/discard/{OLD_ID}")).is_err(),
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
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();

    assert!(
        repo.find_reference(&format!("refs/ngg/discard/{CORRUPT_ID}")).is_ok(),
        "an unreadable entry must never be auto-evicted, even when a later save runs cleanup"
    );
    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(listing.unreadable_entries, vec![CORRUPT_ID.to_string()]);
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
    git_engine::restore_paths(&repo_path, &["safe".to_string()]).unwrap();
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
