use ngg::conflict_agent_commands::conflict_agent_identity;
use ngg::error::IpcErrorCode;
use ngg::error::refusal::{IpcConflictAgentRefusal, IpcRefusal};
use ngg::ipc::dispatch::{
    GrantSource, admit_conflict_agent_repository, grant_repository_to_scope,
    repository_identity_from_directory,
};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const REPOSITORY_A: &str = "repository-a";
const REPOSITORY_B: &str = "repository-b";
const REPOSITORY_ALIAS: &str = "repository-alias";
const STORE_DIRECTORY: &str = "store";
const STACK_ID: &str = "stack-a";
const OPERATION_ID: &str = "operation-a";
const BRANCH_NAME: &str = "feature/a";
const CONFLICT_PATH: &str = "src/lib.rs";
const RUN_ID_BYTES: [u8; 16] = [7; 16];
const BLOB_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CONFLICT_FILE_MODE: u32 = 0o100644;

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

#[cfg(unix)]
#[tokio::test]
async fn conflict_agent_settlement_refuses_a_repointed_path() {
    let root = tempfile::tempdir().expect("fixture root");
    let repository_a = root.path().join(REPOSITORY_A);
    let repository_b = root.path().join(REPOSITORY_B);
    let alias = root.path().join(REPOSITORY_ALIAS);
    git2::Repository::init(&repository_a).expect("repository A");
    git2::Repository::init(&repository_b).expect("repository B");
    std::os::unix::fs::symlink(&repository_a, &alias).expect("initial alias");
    let identity = repository_identity_from_directory(&repository_a).expect("repository identity");
    grant_repository_to_scope(identity, &repository_a, GrantSource::UserDialog)
        .expect("repository grant");
    let admission = admit_conflict_agent_repository(alias.to_string_lossy().into_owned())
        .await
        .expect("conflict agent admission");
    let repository_id =
        admission.common().expect("admitted identity").to_string_lossy().into_owned();
    let store = store::open_app_sql_store(&root.path().join(STORE_DIRECTORY)).expect("store");
    let run_id = AgentRunId::from_bytes(RUN_ID_BYTES);
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new(STACK_ID.to_owned()),
            operation_id: StackOperationId::new(OPERATION_ID.to_owned()),
            branch_name: BRANCH_NAME.to_owned(),
        },
        vec![ConflictAgentPath {
            path: CONFLICT_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: BLOB_OID.to_owned(),
                    mode: CONFLICT_FILE_MODE,
                    content: b"ours".to_vec(),
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    store::record_conflict_agent_run(&store, repository_id, run_id, bundle)
        .await
        .expect("pending draft");

    std::fs::remove_file(&alias).expect("remove original alias");
    std::os::unix::fs::symlink(&repository_b, &alias).expect("repoint alias");

    let former_bundle = store::get_conflict_agent_draft(&store, run_id)
        .await
        .expect("bundle read")
        .expect("pending bundle")
        .bundle;
    let bundle_error = gitvane_core::conflict_agent::finish_bundle_read(&admission, former_bundle)
        .expect_err("repointed repository cannot receive former bundle");
    assert!(matches!(
        bundle_error,
        Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
    ));

    let error = gitvane_core::conflict_agent::discard_draft(
        &store,
        &admission,
        OPERATION_ID,
        BRANCH_NAME,
        run_id,
    )
    .await
    .expect_err("repointed repository must refuse settlement");
    assert!(matches!(
        error,
        Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
    ));
    assert!(store::get_conflict_agent_draft(&store, run_id).await.expect("draft read").is_some());

    let error = gitvane_core::conflict_agent::settle_accepted_draft(&store, &admission, run_id)
        .await
        .expect_err("late admission loss must report unavailable after settlement");
    assert!(matches!(
        error,
        Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
    ));
    assert!(
        store::get_conflict_agent_draft(&store, run_id)
            .await
            .expect("settled draft read")
            .is_none()
    );
}
