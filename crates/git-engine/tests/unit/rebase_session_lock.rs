use std::fs::{File, OpenOptions};

use git2::Repository;

use super::{
    lock_session, rebase_error, release_session, Error, REBASE_EXECUTE_STEP, SESSION_OPERATION_LOCK,
};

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
    assert!(matches!(
        lock_session(&repository),
        Err(Error::Rebase { step, detail })
            if step == REBASE_EXECUTE_STEP
                && detail == std::fs::TryLockError::WouldBlock.to_string()
    ));
    drop(guard);
    let replacement = lock_session(&repository).unwrap();
    assert!(matches!(
        lock_session(&repository),
        Err(Error::Rebase { step, detail })
            if step == REBASE_EXECUTE_STEP
                && detail == std::fs::TryLockError::WouldBlock.to_string()
    ));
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
