use std::fs::{File, OpenOptions};

use git2::Repository;

use super::{
    ensure_no_active_rebase_in, finish_session, lock_session, rebase_error, recovery_registrations,
    register_recovery, release_session, Error, REBASE_EXECUTE_STEP, SESSION_OPERATION_LOCK,
};
use shared_types::RebaseExecution;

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

#[test]
fn completed_session_deregisters_before_failed_sequencer_removal() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = directory.path().join("removal-target");
    std::fs::write(&path, b"file instead of sequencer directory").unwrap();
    register_recovery(&repository, &path).unwrap();
    assert_eq!(recovery_registrations(&repository).unwrap().len(), 1);
    let execution =
        RebaseExecution { sequencer_head_oid: String::new(), applied_step_count: 0, pause: None };
    assert!(finish_session(Ok(execution), &path, &repository).is_err());
    assert_eq!(recovery_registrations(&repository).unwrap().len(), 0);
    assert!(ensure_no_active_rebase_in(&repository).is_ok());
    assert!(path.is_file());
}
