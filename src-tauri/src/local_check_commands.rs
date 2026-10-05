use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus,
    LocalCommitOid, LocalRepositoryIdentity, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_identity_operation,
};
use gitvane_core::stack_journal::block_on;

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";
const CORRUPT_LOCAL_PULL_REQUEST: &str = "local pull request data is corrupt";

pub fn local_check_refusal(
    refusal: git_engine::LocalPullRequestReadRefusal,
) -> Result<LocalCheckRunRefusal, Error> {
    match refusal {
        git_engine::LocalPullRequestReadRefusal::NamespaceLimit { .. } => {
            Ok(LocalCheckRunRefusal::NotOpen)
        }
        git_engine::LocalPullRequestReadRefusal::Corrupt(cause) => {
            Err(Error::Validation { reason: format!("{CORRUPT_LOCAL_PULL_REQUEST}: {cause:?}") })
        }
    }
}

fn identity(path: &std::path::Path) -> Result<LocalRepositoryIdentity, Error> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
    Ok(LocalRepositoryIdentity::new(path))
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
            });
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::Missing });
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(refusal) => {
            return Ok(RunLocalChecksOutcome::Refused { reason: local_check_refusal(refusal)? });
        }
    }
    let definitions = block_on(store.list_local_check_definitions(repository_identity.clone()))?;
    let run = block_on(workspace_runtime::local_checks::run_local_check_suite(
        path,
        request.id.as_str(),
        request.expected_head_oid.as_str(),
        definitions,
    ))?;
    if !recordable_local_check_run(&run) {
        return Ok(RunLocalChecksOutcome::Started { run });
    }
    block_on(store.record_local_check_run(repository_identity, request.id, run.clone()))?;
    Ok(RunLocalChecksOutcome::Started { run })
}

pub fn recordable_local_check_run(run: &LocalCheckRun) -> bool {
    !run.checks.iter().any(|check| matches!(check.status, LocalCheckStatus::LaunchFailed { .. }))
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
