use agents::ContainedWorkerBackend;
use agents::microvm::session::MicroVmRunner;
use shared_errors::Error;
use shared_types::{
    GetLatestLocalCheckRunRequest, LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus,
    LocalCommitOid, LocalRepositoryIdentity, RunLocalChecksOutcome, RunLocalChecksRequest,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, Runtime, State};
use workspace_runtime::agent_run_microvm::MicroVmBundle;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{
    GitOperationKind, repository_scope, run_custom_repository_mutation,
    run_repository_identity_operation,
};
use gitvane_core::stack_journal::block_on;
use workspace_runtime::local_checks::LocalCheckGuest;
use workspace_runtime::local_checks::{LocalCheckMutationFuture, LocalCheckMutationGate};

const INVALID_REPOSITORY_PATH: &str = "local check repository path is not UTF-8";
const CORRUPT_LOCAL_PULL_REQUEST: &str = "local pull request data is corrupt";
const LOCAL_CHECK_VM_UNAVAILABLE: &str = "local check microVM unavailable";
const GUEST_SHELL_NAME: &str = "sh";
const GUEST_SHELL_PATH: &str = "/bin/sh";

struct CancelOnDrop(Arc<AtomicBool>);

struct LocalCheckRepositoryGate {
    cancellation: Arc<AtomicBool>,
    path: PathBuf,
}

impl LocalCheckMutationGate for LocalCheckRepositoryGate {
    fn create<'a>(
        &'a self,
        repo_path: &'a str,
        head_oid: &'a str,
    ) -> LocalCheckMutationFuture<'a, git_engine::LocalCheckWorktree> {
        Box::pin(async move {
            if self.cancellation.load(Ordering::Acquire) {
                return Err(Error::ReviewAnalysisCancelled);
            }
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let head_oid = head_oid.to_owned();
            let cancellation = Arc::clone(&self.cancellation);
            let result =
                run_custom_repository_mutation(repo_path.to_owned(), move |path, checkpoint| {
                    checkpoint()?;
                    if cancellation.load(Ordering::Acquire) {
                        return Err(Error::ReviewAnalysisCancelled);
                    }
                    let path = path.to_str().ok_or_else(|| Error::Validation {
                        reason: INVALID_REPOSITORY_PATH.to_owned(),
                    })?;
                    let worktree = git_engine::create_local_check_worktree(path, &head_oid)?;
                    sender
                        .send(worktree)
                        .map_err(|error| Error::Ipc { detail: error.to_string() })?;
                    Ok(())
                })
                .await
                .map_err(IpcError::into_shared_error);
            match (result, receiver.try_recv()) {
                (Ok(()), Ok(worktree)) => Ok(worktree),
                (Err(primary), Ok(worktree)) => match self.remove(worktree).await {
                    Ok(()) => Err(primary),
                    Err(cleanup) => Err(Error::LocalCheckCleanupFailed {
                        check: Box::new(primary),
                        cleanup: Box::new(cleanup),
                    }),
                },
                (Err(error), Err(_)) => Err(error),
                (Ok(()), Err(error)) => Err(Error::Ipc { detail: error.to_string() }),
            }
        })
    }

    fn remove(&self, worktree: git_engine::LocalCheckWorktree) -> LocalCheckMutationFuture<'_, ()> {
        Box::pin(async move {
            let path = self
                .path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_PATH.to_owned() })?;
            run_custom_repository_mutation(path.to_owned(), move |_, checkpoint| {
                checkpoint()?;
                worktree.remove()
            })
            .await
            .map_err(IpcError::into_shared_error)
        })
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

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
    run_local_checks_impl_with_checkpoint(path, store, request, guest, &|| Ok(()), None)
}

fn run_local_checks_impl_with_checkpoint(
    path: &Path,
    store: &store::SqlStore,
    request: RunLocalChecksRequest,
    guest: Option<&dyn LocalCheckGuest>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<RunLocalChecksOutcome, Error> {
    checkpoint()?;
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
    let outcome = match gate {
        Some(gate) => {
            block_on(workspace_runtime::local_checks::run_review_check_suite_contained_with_gate(
                path,
                request.id.as_str(),
                request.expected_head_oid.as_str(),
                definitions,
                guest,
                checkpoint,
                gate,
            ))?
        }
        None => block_on(
            workspace_runtime::local_checks::run_review_check_suite_contained_with_checkpoint(
                path,
                request.id.as_str(),
                request.expected_head_oid.as_str(),
                definitions,
                guest,
                checkpoint,
            ),
        )?,
    };
    checkpoint()?;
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
    let outcome = run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        Ok(path)
    })
    .await;
    let guest = if vm.0.is_some() && outcome.is_ok() {
        local_check_backend(&app)
            .map(|backend| Arc::new(VmLocalCheckGuest { backend }) as Arc<dyn LocalCheckGuest>)
    } else {
        None
    };
    run_admitted_local_checks(request, Arc::clone(store.inner()), guest, outcome).await
}

pub async fn run_admitted_local_checks(
    request: RunLocalChecksRequest,
    store: Arc<store::SqlStore>,
    guest: Option<Arc<dyn LocalCheckGuest>>,
    outcome: Result<PathBuf, IpcError>,
) -> Result<RunLocalChecksOutcome, IpcError> {
    match outcome {
        Ok(path) => {
            let cancellation = Arc::new(AtomicBool::new(false));
            let _cancel_on_drop = CancelOnDrop(Arc::clone(&cancellation));
            let run_request = request.clone();
            let run_store = Arc::clone(&store);
            let runtime = tokio::runtime::Handle::try_current()
                .map_err(|error| IpcError::from(Error::Ipc { detail: error.to_string() }))?;
            let result = tokio::task::spawn_blocking(move || {
                let _runtime = runtime.enter();
                let admission = match repository_scope().admit(&path) {
                    Ok(admission) => admission,
                    Err(
                        Error::RepositoryPathUnavailable { .. }
                        | Error::RepositoryNotInSession { .. }
                        | Error::Repo { .. },
                    ) => return Err(Error::RepositoryPathUnavailable { path }),
                    Err(error) => return Err(error),
                };
                let gate = LocalCheckRepositoryGate {
                    cancellation: Arc::clone(&cancellation),
                    path: path.clone(),
                };
                let result = admission.with_binding(|| {
                    run_local_checks_impl_with_checkpoint(
                        &path,
                        run_store.as_ref(),
                        run_request,
                        guest.as_deref(),
                        &|| {
                            if cancellation.load(Ordering::Acquire) {
                                return Err(Error::ReviewAnalysisCancelled);
                            }
                            match repository_scope().validate_repository_admission(&admission) {
                                Ok(()) => Ok(()),
                                Err(
                                    Error::RepositoryPathUnavailable { .. }
                                    | Error::RepositoryNotInSession { .. }
                                    | Error::Repo { .. }
                                    | Error::Validation { .. },
                                ) => Err(Error::RepositoryPathUnavailable { path: path.clone() }),
                                Err(error) => Err(error),
                            }
                        },
                        Some(&gate),
                    )
                });
                match repository_scope().validate_repository_admission(&admission) {
                    Ok(()) => result,
                    Err(
                        Error::RepositoryPathUnavailable { .. }
                        | Error::RepositoryNotInSession { .. }
                        | Error::Repo { .. }
                        | Error::Validation { .. },
                    ) => Err(Error::RepositoryPathUnavailable { path }),
                    Err(error) => Err(error),
                }
            })
            .await
            .map_err(|error| IpcError::from(Error::Ipc { detail: error.to_string() }))?;
            match result {
                Ok(outcome) => Ok(outcome),
                Err(Error::RepositoryPathUnavailable { .. }) => {
                    unavailable_local_check_report(&store, &request).await
                }
                Err(error) => Err(IpcError::from(error)),
            }
        }
        Err(error) if error.code == IpcErrorCode::RepositoryPathUnavailable => {
            unavailable_local_check_report(&store, &request).await
        }
        Err(error) => Err(error),
    }
}

async fn unavailable_local_check_report(
    store: &store::SqlStore,
    request: &RunLocalChecksRequest,
) -> Result<RunLocalChecksOutcome, IpcError> {
    let definitions = store
        .list_local_check_definitions(LocalRepositoryIdentity::new(&request.repository_path))
        .await
        .map_err(IpcError::from)?;
    workspace_runtime::local_checks::unavailable_review_check_suite(
        request.id.as_str(),
        request.expected_head_oid.as_str(),
        definitions,
    )
    .map_err(IpcError::from)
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
