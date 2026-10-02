use shared_errors::Error;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::worker_control::worker_stop_requested;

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
