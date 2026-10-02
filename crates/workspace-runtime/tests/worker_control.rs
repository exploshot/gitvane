use shared_errors::Error;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::worker_control::{request_worker_stop, worker_stop_requested};

const VALID_LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const INVALID_STOP_REQUEST_REASON: &str = "remote worker stop request is malformed";
const EXPECTED_MALFORMED_RECORDS: usize = 2;
const STOP_REQUEST_FILE: &str = "gitvane-lease-stop";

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
