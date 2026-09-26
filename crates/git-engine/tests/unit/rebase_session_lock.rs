use std::fs::{File, OpenOptions};

use std::path::{Path, PathBuf};

use git2::{Oid, Repository};

use super::{
    cleanup_rebase_session, ensure_no_active_rebase_in, finish_session, lock_session, rebase_error,
    reclaim_recovery_journal, recovery_registrations, register_recovery, release_session,
    sequencer_root, Error, RecoveryRecord, REBASE_EXECUTE_STEP, SEQUENCER_DIRECTORY_PREFIX,
    SESSION_OPERATION_LOCK,
};
use shared_types::{RebaseExecution, RebasePause};

fn open(repository: &Repository) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(repository.path().join(SESSION_OPERATION_LOCK))
        .unwrap()
}

#[cfg(unix)]
#[test]
fn closing_one_descriptor_keeps_a_duplicated_file_lock_owned() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let first = open(&repository);
    first.try_lock().unwrap();
    let duplicate = first.try_clone().unwrap();
    drop(first);
    let contender = open(&repository);
    assert!(matches!(contender.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    duplicate.unlock().unwrap();
    contender.try_lock().unwrap();
    contender.unlock().unwrap();
}

#[test]
fn session_guard_explicitly_releases_lock_while_duplicate_remains_open() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let guard = lock_session(&repository).unwrap();
    let duplicate = guard.file.try_clone().unwrap();
    assert!(matches!(lock_session(&repository), Err(Error::RebaseInProgress)));
    drop(guard);
    let replacement = lock_session(&repository).unwrap();
    assert!(matches!(lock_session(&repository), Err(Error::RebaseInProgress)));
    drop(replacement);
    assert!(duplicate.metadata().unwrap().is_file());
    drop(duplicate);
    drop(lock_session(&repository).unwrap());
}

#[test]
fn early_error_releases_session_lock_even_with_retained_duplicate() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let mut duplicate = None;
    let result: Result<(), Error> = (|| {
        let guard = lock_session(&repository)?;
        duplicate = Some(guard.file.try_clone().unwrap());
        Err(rebase_error(REBASE_EXECUTE_STEP, "fixture early refusal"))
    })();
    assert!(result.is_err());
    assert!(duplicate.as_ref().unwrap().metadata().unwrap().is_file());
    drop(lock_session(&repository).unwrap());
    drop(duplicate);
}

#[test]
fn explicit_release_succeeds_after_sequencer_directory_removal() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let guard = lock_session(&repository).unwrap();
    let duplicate = guard.file.try_clone().unwrap();
    drop(repository);
    std::fs::remove_dir_all(directory.path()).unwrap();
    guard.release().unwrap();
    assert!(duplicate.metadata().unwrap().is_file());
    let recreated = Repository::init(directory.path()).unwrap();
    lock_session(&recreated).unwrap().release().unwrap();
    drop(duplicate);
}

#[test]
fn explicit_release_preserves_original_operation_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let guard = lock_session(&repository).unwrap();
    let duplicate = guard.file.try_clone().unwrap();
    let result: Result<(), Error> = release_session(
        Err(rebase_error(REBASE_EXECUTE_STEP, "original operation refusal")),
        guard,
    );
    assert!(
        matches!(result, Err(Error::Rebase { detail, .. }) if detail == "original operation refusal")
    );
    lock_session(&repository).unwrap().release().unwrap();
    drop(duplicate);
}

fn blocked_completion(repository: &Repository, name: &str) -> PathBuf {
    let root = sequencer_root(repository).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join(format!("{SEQUENCER_DIRECTORY_PREFIX}{name}"));
    std::fs::write(&path, b"file instead of sequencer directory").unwrap();
    register_recovery(repository, &path).unwrap();
    assert_eq!(recovery_registrations(repository).unwrap().len(), 1);
    let execution =
        RebaseExecution { sequencer_head_oid: String::new(), applied_step_count: 0, pause: None };
    assert!(finish_session(Ok(execution), &path, repository).is_err());
    path
}

fn assert_single_completed(repository: &Repository, path: &Path) {
    let records = recovery_registrations(repository).unwrap();
    assert_eq!(records.len(), 1);
    assert!(matches!(
        &records[0],
        RecoveryRecord::Completed { registration, .. }
            if Path::new(&registration.sequencer_path) == path
    ));
}

fn make_removable(path: &Path) {
    std::fs::remove_file(path).unwrap();
    std::fs::create_dir(path).unwrap();
    std::fs::write(path.join("partial"), b"partially removed sequencer").unwrap();
}

#[test]
fn failed_completed_session_removal_stays_retryable_and_does_not_block_start() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = blocked_completion(&repository, "unit");
    assert_single_completed(&repository, &path);
    assert!(ensure_no_active_rebase_in(&repository).is_ok());
    assert!(register_recovery(&repository, &path).is_err());
    assert_single_completed(&repository, &path);
    assert!(path.is_file());
    make_removable(&path);
    let pause = RebasePause {
        sequencer_path: path.to_str().unwrap().to_owned(),
        edit_commit_oid: Oid::ZERO_SHA1.to_string(),
        next_step_index: 0,
    };
    let workdir = directory.path().to_str().unwrap();
    cleanup_rebase_session(workdir, pause.clone()).unwrap();
    assert!(recovery_registrations(&repository).unwrap().is_empty());
    assert!(!path.exists());
    assert!(cleanup_rebase_session(workdir, pause).is_err());
    assert!(ensure_no_active_rebase_in(&repository).is_ok());
}

#[test]
fn start_reclaim_finishes_a_failed_completed_session_removal() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = blocked_completion(&repository, "reclaim");
    assert_single_completed(&repository, &path);
    assert!(reclaim_recovery_journal(&repository).is_err());
    assert_single_completed(&repository, &path);
    make_removable(&path);
    reclaim_recovery_journal(&repository).unwrap();
    assert!(recovery_registrations(&repository).unwrap().is_empty());
    assert!(!path.exists());
    reclaim_recovery_journal(&repository).unwrap();
}
