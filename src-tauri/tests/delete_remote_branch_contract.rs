use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    grant_repository_identity, repository_identity_from_directory, run_repository_transport,
    GrantSource,
};
use shared_errors::Error;
use shared_types::DeleteRemoteBranchRequest;
use std::sync::Arc;
use workspace_runtime::transport::TransportOperation;

const REMOTE_NAME: &str = "origin";
const BRANCH_NAME: &str = "topic";
const BRANCH_REF: &str = "refs/heads/topic";
const STALE_OID: &str = "1111111111111111111111111111111111111111";

struct Credentials;
impl git_engine::CredentialSource for Credentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential, Error> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}

struct Repositories;
impl git_engine::RepositoryCredentials for Repositories {
    fn for_repository(
        &self,
        _repository: &std::path::Path,
    ) -> Arc<dyn git_engine::CredentialSource> {
        Arc::new(Credentials)
    }
}

#[tokio::test]
async fn delete_remote_branch_transport_preserves_typed_refusal_and_exact_request_wire_shape() {
    let root = tempfile::tempdir().expect("fixture directory");
    let remote = git2::Repository::init_bare(root.path().join("remote.git")).expect("bare remote");
    let tree_oid = remote.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = remote.find_tree(tree_oid).expect("tree");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let oid = remote
        .commit(Some(BRANCH_REF), &signature, &signature, "fixture", &tree, &[])
        .expect("remote commit");
    remote.set_head(BRANCH_REF).expect("remote head");
    let path = root.path().join("local");
    git2::Repository::clone(remote.path().to_str().expect("remote path"), &path)
        .expect("local repository");
    let path = path.canonicalize().expect("canonical repository path");
    grant_repository_identity(
        repository_identity_from_directory(&path).expect("identity"),
        &path,
        GrantSource::UserDialog,
    )
    .expect("grant");
    let _owner = ngg::desktop_workers::initialize().expect("desktop authority");
    let operation = TransportOperation::DeleteRemoteBranch {
        request: DeleteRemoteBranchRequest {
            remote_name: REMOTE_NAME.to_owned(),
            branch_name: BRANCH_NAME.to_owned(),
            expected_remote_oid: Some(STALE_OID.to_owned()),
        },
    };
    let wire = serde_json::to_value(&operation).expect("wire serialization");
    assert_eq!(
        wire,
        serde_json::json!({
            "operation": "deleteRemoteBranch",
            "parameters": { "request": {
                "remoteName": REMOTE_NAME,
                "branchName": BRANCH_NAME,
                "expectedRemoteOid": STALE_OID
            }}
        })
    );
    let operation = serde_json::from_value(wire).expect("wire roundtrip");
    let error = run_repository_transport(
        None,
        path.to_str().expect("repository path").to_owned(),
        operation,
        Arc::new(Repositories),
        None,
    )
    .await
    .expect_err("stale confirmation must refuse deletion");
    assert_eq!(error.code, IpcErrorCode::RemoteBranchDeleteRefused);
    assert_eq!(
        error,
        IpcError::from(Error::RemoteBranchDeleteRefused {
            remote_name: REMOTE_NAME.to_owned(),
            branch_name: BRANCH_NAME.to_owned(),
            expected_remote_oid: STALE_OID.to_owned(),
            advertised_remote_oid: Some(oid.to_string()),
        })
    );
    assert_eq!(remote.refname_to_id(BRANCH_REF).expect("remote ref retained"), oid);
}
