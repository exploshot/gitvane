use ngg::conflict_agent_commands::conflict_agent_identity;
use ngg::error::IpcErrorCode;
use ngg::error::refusal::{IpcConflictAgentRefusal, IpcRefusal};
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, repository_identity_from_directory,
};

#[tokio::test]
async fn deleted_repository_path_returns_typed_conflict_agent_unavailable() {
    let root = tempfile::tempdir().expect("temporary directory");
    let repository = root.path().join("deleted-repository");
    git2::Repository::init(&repository).expect("repository fixture");
    let identity = repository_identity_from_directory(&repository).expect("repository identity");
    grant_repository_to_scope(identity, &repository, GrantSource::UserDialog)
        .expect("repository grant");
    std::fs::remove_dir_all(&repository).expect("delete repository fixture");

    let error = conflict_agent_identity(repository.to_string_lossy().into_owned())
        .await
        .expect_err("deleted repository must refuse");

    assert_eq!(error.code, IpcErrorCode::ConflictAgentRefused);
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::ConflictAgent { reason: IpcConflictAgentRefusal::Unavailable })
    );
}
