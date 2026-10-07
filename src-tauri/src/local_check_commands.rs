use agents::microvm::session::MicroVmRunner;
use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, LocalCheckRun, LocalCheckRunRefusal, LocalRepositoryIdentity,
    RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, State};
use workspace_runtime::agent_run_microvm::MicroVmBundle;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_identity_mutation, run_repository_identity_operation,
};
use gitvane_core::stack_journal::block_on;
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";
const LOCAL_CHECK_VM_UNAVAILABLE: &str = "local check microVM unavailable";
fn local_check_backend<R: Runtime>(app: &AppHandle<R>) -> Option<BackendGuest> {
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
        Ok(backend) => Some(BackendGuest::new(backend)),
        Err(error) => {
            eprintln!("{LOCAL_CHECK_VM_UNAVAILABLE}: {error}");
            None
        }
    }
}

pub struct LocalCheckVmCapability(pub Option<Arc<MicroVmRunner>>);

impl LocalCheckVmCapability {
    pub fn from_runner(runner: Option<Arc<MicroVmRunner>>) -> Self {
        Self(runner)
    }
}

pub fn local_check_refusal(
    refusal: git_engine::LocalPullRequestReadRefusal,
) -> Result<LocalCheckRunRefusal, Error> {
    workspace_runtime::local_review_quality::local_check_refusal(refusal)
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
    block_on(workspace_runtime::local_review_quality::run_checks(path, path, store, request, guest))
}

pub fn recordable_local_check_run(run: &LocalCheckRun) -> bool {
    workspace_runtime::local_review_quality::recordable_local_check_run(run)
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
    let vm_available = vm.0.is_some();
    run_custom_repository_identity_mutation(repo_path, move |path, common, checkpoint| {
        checkpoint()?;
        let guest = if vm_available { local_check_backend(&app) } else { None };
        block_on(workspace_runtime::local_review_quality::run_checks(
            &path,
            &common,
            store.as_ref(),
            request,
            guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest),
        ))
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
