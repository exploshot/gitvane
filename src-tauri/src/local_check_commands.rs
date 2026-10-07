use agents::ContainedWorkerBackend;
use agents::microvm::session::MicroVmRunner;
use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus,
    LocalCommitOid, LocalRepositoryIdentity, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, State};
use workspace_runtime::agent_run_microvm::MicroVmBundle;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_identity_operation,
};
use gitvane_core::stack_journal::block_on;
use workspace_runtime::local_checks::LocalCheckGuest;

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";
const CORRUPT_LOCAL_PULL_REQUEST: &str = "local pull request data is corrupt";
const LOCAL_CHECK_VM_UNAVAILABLE: &str = "local check microVM unavailable";
const GUEST_SHELL_NAME: &str = "sh";
const GUEST_SHELL_PATH: &str = "/bin/sh";

fn local_check_backend<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<dyn ContainedWorkerBackend>> {
    let bundle = app
        .path()
        .resource_dir()
        .map_err(|error| Error::Ipc { detail: error.to_string() })
        .and_then(|resources| {
            let data = app
                .path()
                .app_data_dir()
                .map_err(|error| Error::Ipc { detail: error.to_string() })?;
            MicroVmBundle::locate(&resources, &data)?.worker_backend()
        });
    match bundle {
        Ok(backend) => Some(backend),
        Err(error) => {
            eprintln!("{LOCAL_CHECK_VM_UNAVAILABLE}: {error}");
            None
        }
    }
}

pub struct LocalCheckVmCapability(pub Option<Arc<MicroVmRunner>>);

struct VmLocalCheckGuest {
    backend: Arc<dyn ContainedWorkerBackend>,
}

impl LocalCheckVmCapability {
    pub fn from_runner(runner: Option<Arc<MicroVmRunner>>) -> Self {
        Self(runner)
    }
}

impl LocalCheckGuest for VmLocalCheckGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        (program == GUEST_SHELL_NAME).then(|| PathBuf::from(GUEST_SHELL_PATH))
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        Ok(Arc::clone(&self.backend))
    }
}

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

pub fn run_local_checks_impl(
    path: &std::path::Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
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
    let outcome = block_on(workspace_runtime::local_checks::run_review_check_suite_contained(
        path,
        request.id.as_str(),
        request.expected_head_oid.as_str(),
        definitions,
        guest,
    ))?;
    if let RunLocalChecksOutcome::Started { run } = &outcome
        && recordable_local_check_run(run)
    {
        block_on(store.record_local_check_run(repository_identity, request.id, run.clone()))?;
    }
    Ok(outcome)
}

pub fn recordable_local_check_run(run: &LocalCheckRun) -> bool {
    !run.checks.iter().any(|check| matches!(check.status, LocalCheckStatus::LaunchFailed { .. }))
}

#[tauri::command]
#[specta::specta]
pub async fn run_local_checks(
    request: RunLocalChecksRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle,
) -> Result<RunLocalChecksOutcome, IpcError> {
    run_local_checks_with_runtime(request, store, vm, app).await
}

pub async fn run_local_checks_with_runtime<R: Runtime>(
    request: RunLocalChecksRequest,
    store: State<'_, std::sync::Arc<store::SqlStore>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle<R>,
) -> Result<RunLocalChecksOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    let store = std::sync::Arc::clone(store.inner());
    let store_for_run = Arc::clone(&store);
    let unavailable_request = request.clone();
    let vm_available = vm.0.is_some();
    let outcome = run_custom_repository_mutation(repo_path.clone(), move |path, checkpoint| {
        checkpoint()?;
        let guest = if vm_available {
            local_check_backend(&app).map(|backend| VmLocalCheckGuest { backend })
        } else {
            None
        };
        run_local_checks_impl(
            &path,
            store_for_run.as_ref(),
            request,
            guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest),
        )
    })
    .await;
    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(error) if error.code == IpcErrorCode::RepositoryPathUnavailable => {
            let definitions = store
                .list_local_check_definitions(LocalRepositoryIdentity::new(&repo_path))
                .await
                .map_err(IpcError::from)?;
            workspace_runtime::local_checks::run_review_check_suite_contained(
                &repo_path,
                unavailable_request.id.as_str(),
                unavailable_request.expected_head_oid.as_str(),
                definitions,
                None,
            )
            .await
            .map_err(IpcError::from)
        }
        Err(error) => Err(error),
    }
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
