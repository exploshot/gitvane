use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, ListLocalCheckDefinitionsRequest, LocalCheckDefinition,
    LocalCheckRun, LocalCheckRunRefusal, LocalCommitOid, LocalRepositoryIdentity,
    PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest, RunLocalChecksOutcome,
    RunLocalChecksRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{run_repository_identity_operation, GitOperationKind};

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";

#[derive(serde::Serialize)]
enum RunAdmission {
    Ready { path: String, identity: LocalRepositoryIdentity },
    Refused(LocalCheckRunRefusal),
}

fn identity(path: &std::path::Path) -> Result<LocalRepositoryIdentity, Error> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    Ok(LocalRepositoryIdentity::new(path))
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_check_definitions(
    request: ListLocalCheckDefinitionsRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<Vec<LocalCheckDefinition>, IpcError> {
    let repository_identity = run_repository_identity_operation(
        request.repository_path,
        GitOperationKind::Read,
        |path| identity(&path),
    )
    .await?;
    store.list_local_check_definitions(repository_identity).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn put_local_check_definition(
    request: PutLocalCheckDefinitionRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    let repository_identity = run_repository_identity_operation(
        request.repository_path,
        GitOperationKind::Read,
        |path| identity(&path),
    )
    .await?;
    store
        .put_local_check_definition(repository_identity, request.definition)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_local_check_definition(
    request: RemoveLocalCheckDefinitionRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<bool, IpcError> {
    let repository_identity = run_repository_identity_operation(
        request.repository_path,
        GitOperationKind::Read,
        |path| identity(&path),
    )
    .await?;
    store
        .remove_local_check_definition(repository_identity, request.name)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn run_local_checks(
    request: RunLocalChecksRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<RunLocalChecksOutcome, IpcError> {
    let id = request.id.clone();
    let expected_head_oid = request.expected_head_oid.clone();
    let admission = run_repository_identity_operation(
        request.repository_path,
        GitOperationKind::Read,
        move |path| {
            let repository_identity = identity(&path)?;
            let path = path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?
                .to_owned();
            let id = git_engine::LocalPullRequestId::parse(id.as_str())?;
            match git_engine::open_local_pull_request(&path, &id)? {
                git_engine::OpenLocalPullRequestOutcome::Found(record)
                    if record.head_oid == expected_head_oid.as_str() =>
                {
                    Ok(RunAdmission::Ready { path, identity: repository_identity })
                }
                git_engine::OpenLocalPullRequestOutcome::Found(record) => {
                    Ok(RunAdmission::Refused(LocalCheckRunRefusal::HeadMoved {
                        observed_head_oid: LocalCommitOid::new(record.head_oid),
                    }))
                }
                git_engine::OpenLocalPullRequestOutcome::Missing => {
                    Ok(RunAdmission::Refused(LocalCheckRunRefusal::Missing))
                }
                git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
                    Ok(RunAdmission::Refused(LocalCheckRunRefusal::NotOpen))
                }
            }
        },
    )
    .await?;
    let (path, repository_identity) = match admission {
        RunAdmission::Ready { path, identity } => (path, identity),
        RunAdmission::Refused(reason) => return Ok(RunLocalChecksOutcome::Refused { reason }),
    };
    let definitions = store
        .list_local_check_definitions(repository_identity.clone())
        .await
        .map_err(IpcError::from)?;
    let run = workspace_runtime::local_checks::run_local_checks(
        &path,
        request.id.as_str(),
        request.expected_head_oid.as_str(),
        definitions,
    )
    .await
    .map_err(IpcError::from)?;
    store
        .record_local_check_run(repository_identity, request.id, run.clone())
        .await
        .map_err(IpcError::from)?;
    Ok(RunLocalChecksOutcome::Started { run })
}

#[tauri::command]
#[specta::specta]
pub async fn get_latest_local_check_run(
    request: GetLatestLocalCheckRunRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<Option<LocalCheckRun>, IpcError> {
    let repository_identity = run_repository_identity_operation(
        request.repository_path,
        GitOperationKind::Read,
        |path| identity(&path),
    )
    .await?;
    store
        .latest_local_check_run(repository_identity, request.id, request.head_oid)
        .await
        .map_err(IpcError::from)
}
