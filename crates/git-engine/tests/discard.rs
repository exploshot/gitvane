use crate::common;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, INITIAL_CONTENT, MAIN_BRANCH, TRACKED_FILE,
};
use common::write_file;
use git2::Repository;
use shared_types::{DiscardRestoreStatus, ResetMode, ResetRequest};

const STAGED_FILE: &str = "staged-addition.txt";
const STAGED_CONTENT: &str = "new staged content\n";
const CHANGED_AFTER_DISCARD: &str = "changed again after the discard\n";
const RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;

fn current_unix_time() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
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
fn cleanup_discards_evicts_entries_past_the_retention_window() {
    let fixture = BareRemoteFixture::new("discard-cleanup-retention");
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, TRACKED_FILE, DIRTY_CONTENT);
    let repo_path = workdir.to_str().unwrap().to_string();
    git_engine::restore_paths(&repo_path, &[TRACKED_FILE.to_string()]).unwrap();

    let before = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(before.entries.len(), 1, "a discard entry must exist before cleanup runs");

    let still_listed = git_engine::list_discards(&repo_path).unwrap();
    assert_eq!(
        still_listed.entries.len(),
        1,
        "list_discards must never evict by itself, only a save or an explicit cleanup may"
    );

    let now = current_unix_time();
    let past_retention = now + RETENTION_SECONDS + 1;
    let report = git_engine::cleanup_discards(
        &repo_path,
        past_retention,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(report.removed_entries, 1);
    assert!(report.unreadable_entries.is_empty());

    let after = git_engine::list_discards(&repo_path).unwrap();
    assert!(after.entries.is_empty(), "an entry past the retention window must be evicted");
}

#[test]
fn cleanup_discards_keeps_and_reports_entries_it_cannot_read() {
    let fixture = BareRemoteFixture::new("discard-cleanup-unreadable");
    let repo = &fixture.local;
    let workdir = repo.workdir().unwrap().to_path_buf();
    let repo_path = workdir.to_str().unwrap().to_string();

    let bogus_blob = repo.blob(b"not a discard manifest").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("manifest.json", bogus_blob, git2::FileMode::Blob.into()).unwrap();
    let tree_oid = builder.write().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("gitvane", "gitvane@localhost").unwrap();
    let commit_oid =
        repo.commit(None, &signature, &signature, "discard entry", &tree, &[]).unwrap();
    const CORRUPT_ID: &str = "999999999";
    repo.reference(&format!("refs/ngg/discard/{CORRUPT_ID}"), commit_oid, false, "discard entry")
        .unwrap();

    let now = current_unix_time();
    let far_future = now + RETENTION_SECONDS * 10;
    let report = git_engine::cleanup_discards(
        &repo_path,
        far_future,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(report.removed_entries, 0, "an unreadable entry must never be auto-evicted");
    assert_eq!(report.unreadable_entries, vec![CORRUPT_ID.to_string()]);
    assert!(
        repo.find_reference(&format!("refs/ngg/discard/{CORRUPT_ID}")).is_ok(),
        "the unreadable entry's ref must still be there after cleanup"
    );

    let listing = git_engine::list_discards(&repo_path).unwrap();
    assert!(listing.entries.is_empty());
    assert_eq!(listing.unreadable_entries, vec![CORRUPT_ID.to_string()]);
}
