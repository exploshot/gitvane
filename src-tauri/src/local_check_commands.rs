use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, ListLocalCheckDefinitionsRequest, LocalCheckDefinition,
    LocalCheckRun, LocalCheckRunRefusal, LocalCommitOid, LocalRepositoryIdentity,
    PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest, RunLocalChecksOutcome,
    RunLocalChecksRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    run_custom_repository_mutation, run_repository_identity_operation, GitOperationKind,
};
use gitvane_core::stack_journal::block_on;

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";

fn identity(path: &std::path::Path) -> Result<LocalRepositoryIdentity, Error> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    Ok(LocalRepositoryIdentity::new(path))
}

fn put_local_check_definition_impl(
    path: &std::path::Path,
    store: &store::SqlStore,
    definition: LocalCheckDefinition,
) -> Result<(), Error> {
    block_on(store.put_local_check_definition(identity(path)?, definition))
}

fn remove_local_check_definition_impl(
    path: &std::path::Path,
    store: &store::SqlStore,
    name: String,
) -> Result<bool, Error> {
    block_on(store.remove_local_check_definition(identity(path)?, name))
}

fn run_local_checks_impl(
    path: &std::path::Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
) -> Result<RunLocalChecksOutcome, Error> {
    let repository_identity = identity(path)?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    match git_engine::open_local_pull_request(path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(record)
            if record.head_oid == request.expected_head_oid.as_str() => {}
        git_engine::OpenLocalPullRequestOutcome::Found(record) => {
            return Ok(RunLocalChecksOutcome::Refused {
                reason: LocalCheckRunRefusal::HeadMoved {
                    observed_head_oid: LocalCommitOid::new(record.head_oid),
                },
            })
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::Missing })
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
            return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::NotOpen })
        }
    }
    let definitions = block_on(store.list_local_check_definitions(repository_identity.clone()))?;
    let run = block_on(workspace_runtime::local_checks::run_local_check_suite(
        path,
        request.id.as_str(),
        request.expected_head_oid.as_str(),
        definitions,
    ))?;
    block_on(store.record_local_check_run(repository_identity, request.id, run.clone()))?;
    Ok(RunLocalChecksOutcome::Started { run })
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
    let repo_path = request.repository_path;
    let definition = request.definition;
    let store = std::sync::Arc::clone(store.inner());
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        put_local_check_definition_impl(&path, store.as_ref(), definition)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_local_check_definition(
    request: RemoveLocalCheckDefinitionRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<bool, IpcError> {
    let repo_path = request.repository_path;
    let name = request.name;
    let store = std::sync::Arc::clone(store.inner());
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        remove_local_check_definition_impl(&path, store.as_ref(), name)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn run_local_checks(
    request: RunLocalChecksRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
) -> Result<RunLocalChecksOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    let store = std::sync::Arc::clone(store.inner());
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        run_local_checks_impl(&path, store.as_ref(), request)
    })
    .await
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
