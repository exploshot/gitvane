use std::fs::{File, OpenOptions};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use std::path::{Path, PathBuf};

use git2::{Oid, Repository};

use super::{
    Error, REBASE_EXECUTE_STEP, RecoveryRecord, SEQUENCER_DIRECTORY_PREFIX, SESSION_OPERATION_LOCK,
    cleanup_rebase_session, ensure_no_active_rebase_in, finish_session, lock_session, rebase_error,
    reclaim_recovery_journal, recovery_registrations, register_recovery, release_session,
    sequencer_root,
};
#[cfg(unix)]
use super::{
    SEQUENCER_GIT_DIRECTORY, SEQUENCER_TOKEN_FILE, publish_sequencer_directory,
    register_sequencer_identity, sequencer_identities, unregister_sequencer_identity,
    verify_retained_rebase_sequencer_identity, write_initial_sequencer_file,
};
use shared_types::{RebaseExecution, RebasePause};

#[cfg(unix)]
const TEST_SEQUENCER_TOKEN: &str = "00112233445566778899aabbccddeeff";
#[cfg(unix)]
const CREATED_SEQUENCER_TOKEN: &str = "112233445566778899aabbccddeeff00";
#[cfg(unix)]
const CREATED_SEQUENCER_NAME: &str = "created";
#[cfg(unix)]
const INVALID_REGISTRATION_DETAIL: &str = "invalid or unregistered rebase recovery journal entry";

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
fn create_test_sequencer_directory(root: &Path) -> (PathBuf, File, String) {
    let path = root.join(format!("{SEQUENCER_DIRECTORY_PREFIX}{CREATED_SEQUENCER_NAME}"));
    std::fs::create_dir(&path).unwrap();
    let descriptor = File::open(&path).unwrap();
    (path, descriptor, CREATED_SEQUENCER_TOKEN.to_owned())
}

#[cfg(unix)]
#[test]
fn created_sequencer_descriptor_remains_bound_after_path_replacement() {
    let scratch = tempfile::tempdir().unwrap();
    let repository = Repository::init(scratch.path()).unwrap();
    let root = sequencer_root(&repository).unwrap();
    std::fs::create_dir(&root).unwrap();
    let (path, descriptor, token) = create_test_sequencer_directory(&root);
    let created = descriptor.metadata().unwrap();
    let opened = std::fs::metadata(&path).unwrap();
    assert_eq!((created.dev(), created.ino()), (opened.dev(), opened.ino()));
    std::fs::create_dir(path.join(SEQUENCER_GIT_DIRECTORY)).unwrap();
    write_initial_sequencer_file(&descriptor, SEQUENCER_TOKEN_FILE, token.as_bytes()).unwrap();
    register_sequencer_identity(&path, descriptor, token).unwrap();
    register_recovery(&repository, &path).unwrap();

    let parked = scratch.path().join("parked");
    std::fs::rename(&path, &parked).unwrap();
    std::fs::create_dir(&path).unwrap();
    let replacement = File::open(&path).unwrap();
    assert!(
        !verify_retained_rebase_sequencer_identity(repository.path(), &path, &replacement).unwrap()
    );
    let identities = sequencer_identities().lock().unwrap();
    let pinned = identities.get(&path).unwrap().0.metadata().unwrap();
    assert_eq!((created.dev(), created.ino()), (pinned.dev(), pinned.ino()));
    drop(identities);
    unregister_sequencer_identity(&path).unwrap();
}

#[cfg(unix)]
#[test]
fn sequencer_publication_refuses_an_existing_destination() {
    let root = tempfile::tempdir().unwrap();
    let staging = ".pending-created";
    let published = "created";
    std::fs::create_dir(root.path().join(staging)).unwrap();
    std::fs::create_dir(root.path().join(published)).unwrap();
    let parent = File::open(root.path()).unwrap();
    let directory = File::open(root.path().join(staging)).unwrap();
    assert!(matches!(
        publish_sequencer_directory(&parent, staging, published, &directory),
        Err(Error::Validation { .. })
    ));
    assert!(root.path().join(staging).is_dir());
    assert!(root.path().join(published).is_dir());
}

#[cfg(unix)]
#[test]
fn sequencer_publication_refuses_a_descriptor_for_another_directory() {
    let root = tempfile::tempdir().unwrap();
    let staging = ".pending-created";
    let published = "created";
    let other = "other";
    std::fs::create_dir(root.path().join(staging)).unwrap();
    std::fs::create_dir(root.path().join(other)).unwrap();
    let parent = File::open(root.path()).unwrap();
    let unrelated = File::open(root.path().join(other)).unwrap();
    assert!(matches!(
        publish_sequencer_directory(&parent, staging, published, &unrelated),
        Err(Error::Validation { .. })
    ));
    assert!(root.path().join(published).is_dir());
}

#[cfg(unix)]
#[test]
fn changed_creation_token_returns_typed_invalid_registration() {
    let scratch = tempfile::tempdir().unwrap();
    let repository = Repository::init(scratch.path()).unwrap();
    let root = sequencer_root(&repository).unwrap();
    std::fs::create_dir(&root).unwrap();
    let (path, descriptor, token) = create_test_sequencer_directory(&root);
    assert_ne!(token, TEST_SEQUENCER_TOKEN);
    std::fs::create_dir(path.join(SEQUENCER_GIT_DIRECTORY)).unwrap();
    write_initial_sequencer_file(&descriptor, SEQUENCER_TOKEN_FILE, token.as_bytes()).unwrap();
    register_sequencer_identity(&path, descriptor, token).unwrap();
    register_recovery(&repository, &path).unwrap();
    std::fs::write(
        path.join(SEQUENCER_GIT_DIRECTORY).join(SEQUENCER_TOKEN_FILE),
        TEST_SEQUENCER_TOKEN,
    )
    .unwrap();
    let opened = File::open(&path).unwrap();
    assert!(matches!(
        verify_retained_rebase_sequencer_identity(repository.path(), &path, &opened),
        Err(Error::Rebase { detail, .. }) if detail == INVALID_REGISTRATION_DETAIL
    ));
    unregister_sequencer_identity(&path).unwrap();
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
    std::fs::create_dir(&path).unwrap();
    #[cfg(unix)]
    {
        std::fs::create_dir(path.join(SEQUENCER_GIT_DIRECTORY)).unwrap();
        let descriptor = File::open(&path).unwrap();
        let token = TEST_SEQUENCER_TOKEN.to_owned();
        write_initial_sequencer_file(&descriptor, SEQUENCER_TOKEN_FILE, token.as_bytes()).unwrap();
        register_sequencer_identity(&path, descriptor, token).unwrap();
    }
    register_recovery(repository, &path).unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::write(&path, b"file instead of sequencer directory").unwrap();
    assert_eq!(recovery_registrations(repository).unwrap().len(), 1);
    let execution =
        RebaseExecution { sequencer_head_oid: String::new(), applied_step_count: 0, pause: None };
    assert!(
        finish_session(
            Ok(execution),
            &path,
            repository,
            crate::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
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
    cleanup_rebase_session(workdir, pause.clone(), crate::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert!(recovery_registrations(&repository).unwrap().is_empty());
    assert!(!path.exists());
    assert!(
        cleanup_rebase_session(workdir, pause, crate::GitEnvironmentPolicy::ScrubInherited)
            .is_err()
    );
    assert!(ensure_no_active_rebase_in(&repository).is_ok());
}

#[test]
fn start_reclaim_finishes_a_failed_completed_session_removal() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = blocked_completion(&repository, "reclaim");
    assert_single_completed(&repository, &path);
    assert!(
        reclaim_recovery_journal(&repository, crate::GitEnvironmentPolicy::ScrubInherited).is_err()
    );
    assert_single_completed(&repository, &path);
    make_removable(&path);
    reclaim_recovery_journal(&repository, crate::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(recovery_registrations(&repository).unwrap().is_empty());
    assert!(!path.exists());
    reclaim_recovery_journal(&repository, crate::GitEnvironmentPolicy::ScrubInherited).unwrap();
}
