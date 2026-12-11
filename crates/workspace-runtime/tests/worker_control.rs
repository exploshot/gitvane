use shared_errors::Error;
use shared_types::agent_lease::{
    AgentLeaseAdvisory, AgentLeaseAdvisoryStatus, encode_agent_lease_advisory,
};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::worker_control::{
    listed_worker, request_worker_stop, worker_stop_requested,
};

const VALID_LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const STALE_LEASE_ID: &str = "ffffffffffffffffffffffffffffffff";
const INVALID_STOP_REQUEST_REASON: &str = "remote worker stop request is malformed";
const EXPECTED_MALFORMED_RECORDS: usize = 2;
const STOP_REQUEST_FILE: &str = "gitvane-lease-stop";
const ADVISORY_FILE: &str = "gitvane-lease.json";
const ADVISORY_LOCK_FILE: &str = "gitvane-lease.lock";
const OWNER_LOCK_FILE: &str = "gitvane-lease.owner.lock";
const WORKER_OWNER: &str = "AgentQ: worker";
const WORKER_TASK: &str = "task";
const WORKER_CONTROL_UNAVAILABLE: &str = "remote worker control is unavailable";
const PUBLICATION_WAIT_CHECK: Duration = Duration::from_millis(250);
const LIST_RESULT_TIMEOUT: Duration = Duration::from_secs(3);

#[test]
fn worker_control_reports_unavailable_after_repository_path_swap() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    let replacement_path = root.path().join("replacement");
    let parked_path = root.path().join("parked");
    git2::Repository::init(&repository_path).unwrap();
    git2::Repository::init(&replacement_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let original_gitdir = repository_path.join(".git");
    let owner_path = original_gitdir.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let advisory = AgentLeaseAdvisory::new(
        admission.canonical().to_str().unwrap().to_owned(),
        WORKER_OWNER.to_owned(),
        WORKER_TASK.to_owned(),
        VALID_LEASE_ID.to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    std::fs::write(
        original_gitdir.join(ADVISORY_FILE),
        encode_agent_lease_advisory(&advisory).unwrap(),
    )
    .unwrap();

    std::fs::rename(&repository_path, &parked_path).unwrap();
    std::fs::rename(&replacement_path, &repository_path).unwrap();

    assert!(matches!(
        listed_worker(&admission),
        Err(Error::Validation { reason }) if reason == WORKER_CONTROL_UNAVAILABLE
    ));
    assert!(matches!(
        request_worker_stop(&admission, VALID_LEASE_ID),
        Err(Error::Validation { reason }) if reason == WORKER_CONTROL_UNAVAILABLE
    ));
    assert!(matches!(
        worker_stop_requested(&admission, VALID_LEASE_ID),
        Err(Error::Validation { reason }) if reason == WORKER_CONTROL_UNAVAILABLE
    ));
    assert!(!parked_path.join(".git").join(STOP_REQUEST_FILE).exists());
    assert!(!parked_path.join(".git").join(ADVISORY_LOCK_FILE).exists());
    assert!(!repository_path.join(".git").join(STOP_REQUEST_FILE).exists());
    assert!(!repository_path.join(".git").join(ADVISORY_LOCK_FILE).exists());
}

#[test]
fn listed_worker_without_owner_returns_none() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    assert!(listed_worker(&admission).unwrap().is_none());
    let lock_path = metadata_path.join(ADVISORY_LOCK_FILE);
    std::fs::write(&lock_path, b"").unwrap();
    assert!(listed_worker(&admission).unwrap().is_none());
    std::fs::write(metadata_path.join(OWNER_LOCK_FILE), VALID_LEASE_ID.as_bytes()).unwrap();
    assert!(listed_worker(&admission).unwrap().is_none());
}

#[test]
fn listed_worker_checks_its_own_repository_inside_another_repository_binding() {
    let root = tempfile::tempdir().unwrap();
    let first_path = root.path().join("first");
    let second_path = root.path().join("second");
    git2::Repository::init(&first_path).unwrap();
    git2::Repository::init(&second_path).unwrap();
    let scope = RepositoryScope::default();
    for path in [&first_path, &second_path] {
        let identity = repository_identity_from_directory(path).unwrap();
        scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    }
    let first = scope.admit(&first_path).unwrap();
    let second = scope.admit(&second_path).unwrap();
    let listed = first.with_binding(|| listed_worker(&second)).unwrap();
    assert!(listed.is_none());
}

#[test]
fn listed_worker_creates_lock_before_first_launch_and_waits_for_publication() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let lock_path = metadata_path.join(ADVISORY_LOCK_FILE);
    assert!(!lock_path.exists());

    assert!(listed_worker(&admission).unwrap().is_none());
    assert!(lock_path.is_file());

    let publication = std::fs::File::options().read(true).write(true).open(lock_path).unwrap();
    rustix::fs::flock(&publication, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let (started_sender, started_receiver) = mpsc::channel();
    let (result_sender, result_receiver) = mpsc::channel();
    let listing_admission = admission.clone();
    let listing = std::thread::spawn(move || {
        started_sender.send(()).unwrap();
        result_sender.send(listed_worker(&listing_admission)).unwrap();
    });
    started_receiver.recv().unwrap();
    let early_result = result_receiver.recv_timeout(PUBLICATION_WAIT_CHECK);

    let owner_path = metadata_path.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let advisory = AgentLeaseAdvisory::new(
        admission.canonical().to_str().unwrap().to_owned(),
        WORKER_OWNER.to_owned(),
        WORKER_TASK.to_owned(),
        VALID_LEASE_ID.to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    std::fs::write(
        metadata_path.join(ADVISORY_FILE),
        encode_agent_lease_advisory(&advisory).unwrap(),
    )
    .unwrap();
    drop(publication);

    assert!(matches!(early_result, Err(RecvTimeoutError::Timeout)));
    let listed = result_receiver.recv_timeout(LIST_RESULT_TIMEOUT).unwrap().unwrap().unwrap();
    assert_eq!(listed.lease_id, VALID_LEASE_ID);
    listing.join().unwrap();
}

#[test]
fn listed_worker_waits_for_publication_before_probing_owner() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let lock_path = metadata_path.join(ADVISORY_LOCK_FILE);
    std::fs::write(&lock_path, b"").unwrap();
    let publication = std::fs::File::options().read(true).write(true).open(lock_path).unwrap();
    rustix::fs::flock(&publication, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();

    let (started_sender, started_receiver) = mpsc::channel();
    let (result_sender, result_receiver) = mpsc::channel();
    let listing_admission = admission.clone();
    let listing = std::thread::spawn(move || {
        started_sender.send(()).unwrap();
        result_sender.send(listed_worker(&listing_admission)).unwrap();
    });
    started_receiver.recv().unwrap();
    let early_result = result_receiver.recv_timeout(PUBLICATION_WAIT_CHECK);

    let owner_path = metadata_path.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let advisory = AgentLeaseAdvisory::new(
        admission.canonical().to_str().unwrap().to_owned(),
        WORKER_OWNER.to_owned(),
        WORKER_TASK.to_owned(),
        VALID_LEASE_ID.to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    std::fs::write(
        metadata_path.join(ADVISORY_FILE),
        encode_agent_lease_advisory(&advisory).unwrap(),
    )
    .unwrap();
    drop(publication);

    assert!(matches!(early_result, Err(RecvTimeoutError::Timeout)));
    let listed = result_receiver.recv_timeout(LIST_RESULT_TIMEOUT).unwrap().unwrap().unwrap();
    assert_eq!(listed.lease_id, VALID_LEASE_ID);
    listing.join().unwrap();
}

#[test]
fn listed_worker_reports_unavailable_while_owned_publication_lock_is_held() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let owner_path = metadata_path.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let lock_path = metadata_path.join(ADVISORY_LOCK_FILE);
    std::fs::write(&lock_path, b"").unwrap();
    let publication = std::fs::File::options().read(true).write(true).open(lock_path).unwrap();
    rustix::fs::flock(&publication, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();

    assert!(matches!(
        listed_worker(&admission),
        Err(Error::Validation { reason }) if reason == WORKER_CONTROL_UNAVAILABLE
    ));
}

#[test]
fn listed_worker_reads_owned_advisory_after_creating_missing_publication_lock() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let owner_path = metadata_path.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let advisory = AgentLeaseAdvisory::new(
        admission.canonical().to_str().unwrap().to_owned(),
        WORKER_OWNER.to_owned(),
        WORKER_TASK.to_owned(),
        VALID_LEASE_ID.to_owned(),
        u64::MAX,
        AgentLeaseAdvisoryStatus::Active,
    )
    .unwrap();
    std::fs::write(
        metadata_path.join(ADVISORY_FILE),
        encode_agent_lease_advisory(&advisory).unwrap(),
    )
    .unwrap();

    assert_eq!(listed_worker(&admission).unwrap().unwrap().lease_id, VALID_LEASE_ID);
    assert!(metadata_path.join(ADVISORY_LOCK_FILE).is_file());
}

#[test]
fn listed_worker_rejects_stale_advisory_after_new_owner_takes_lock() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    std::fs::write(metadata_path.join(ADVISORY_LOCK_FILE), b"").unwrap();
    let owner_path = metadata_path.join(OWNER_LOCK_FILE);
    std::fs::write(&owner_path, VALID_LEASE_ID.as_bytes()).unwrap();
    let owner = std::fs::File::options().read(true).write(true).open(&owner_path).unwrap();
    rustix::fs::flock(&owner, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let advisory_path = metadata_path.join(ADVISORY_FILE);
    let advisory = |lease_id: &str| {
        AgentLeaseAdvisory::new(
            admission.canonical().to_str().unwrap().to_owned(),
            WORKER_OWNER.to_owned(),
            WORKER_TASK.to_owned(),
            lease_id.to_owned(),
            u64::MAX,
            AgentLeaseAdvisoryStatus::Active,
        )
        .unwrap()
    };
    std::fs::write(&advisory_path, encode_agent_lease_advisory(&advisory(STALE_LEASE_ID)).unwrap())
        .unwrap();

    assert!(listed_worker(&admission).unwrap().is_none());

    std::fs::write(&advisory_path, encode_agent_lease_advisory(&advisory(VALID_LEASE_ID)).unwrap())
        .unwrap();
    assert_eq!(listed_worker(&admission).unwrap().unwrap().lease_id, VALID_LEASE_ID);
}

#[test]
fn malformed_worker_stop_records_return_validation_errors() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let stop_request_path = metadata_path.join(STOP_REQUEST_FILE);
    let malformed_records =
        [format!("{VALID_LEASE_ID}x").into_bytes(), b"0123456789abcdef0123456789abcdeg".to_vec()];
    let mut exercised = 0;

    for record in malformed_records {
        std::fs::write(&stop_request_path, record).unwrap();
        assert!(matches!(
            worker_stop_requested(&admission, VALID_LEASE_ID),
            Err(Error::Validation { reason }) if reason == INVALID_STOP_REQUEST_REASON
        ));
        exercised += 1;
    }

    assert!(exercised >= EXPECTED_MALFORMED_RECORDS);
}

#[test]
fn worker_stop_request_rejects_hard_linked_stop_file_without_truncating_target() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let stop_request_path = metadata_path.join(STOP_REQUEST_FILE);
    let target_path = root.path().join("writable-target");
    let target_contents = b"preserve this content";
    std::fs::write(&stop_request_path, target_contents).unwrap();
    std::fs::hard_link(&stop_request_path, &target_path).unwrap();

    assert!(request_worker_stop(&admission, VALID_LEASE_ID).is_err());
    assert_eq!(std::fs::read(&target_path).unwrap(), target_contents);
}

#[test]
fn worker_stop_request_replaces_existing_file_without_changing_open_inode() {
    let root = tempfile::tempdir().unwrap();
    let repository_path = root.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&repository_path).unwrap();
    scope.grant_repository_identity(identity, &repository_path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&repository_path).unwrap();
    let metadata_path =
        git_engine::worktree_metadata_directory(repository_path.to_str().unwrap()).unwrap();
    let stop_request_path = metadata_path.join(STOP_REQUEST_FILE);
    let previous = b"previous stop request";
    std::fs::write(&stop_request_path, previous).unwrap();
    let mut prior_file = std::fs::File::open(&stop_request_path).unwrap();

    request_worker_stop(&admission, VALID_LEASE_ID).unwrap();

    let mut retained = Vec::new();
    std::io::Read::read_to_end(&mut prior_file, &mut retained).unwrap();
    assert_eq!(retained.as_slice(), previous);
    assert_eq!(std::fs::read(&stop_request_path).unwrap(), VALID_LEASE_ID.as_bytes());
}
