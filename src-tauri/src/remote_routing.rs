use gitvane_core::remote_connections::{
    RemoteWorkerFailure, launch_worker_impl, list_worker_profiles_impl,
};
use shared_errors::{Error, RemoteConnectError};
use shared_types::endpoint::{REMOTE_SCHEME, parse_repository_endpoint};
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseId};
use shared_types::remote_protocol::RpcResponse;
use shared_types::remote_workers::{WorkerProfileId, WorkerTaskId, WorkerTaskInput};
use shared_types::{AgentWorktreeLease, JobCancelRequest, JobId, JobProgress, RepositoryEndpoint};
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::service::{RegisteredRemoteWindow, RemoteConnectionService};
use super::workers::{RemoteWorkerLaunch, RemoteWorkerProfile};
use super::{
    LocalJobReservation, RemoteWindowRegistry, TransportReply, outcome_unknown_ipc_error,
    rpc_failure_ipc_error, transport,
};
use crate::error::IpcError;

const RESULT_MISMATCH: &str = "remote result mismatch";
const MUTATION_JOB: &str = "remote mutations do not accept a job identity";

#[derive(Clone, Copy)]
pub struct RemoteRoute<'a> {
    label: &'a str,
    service: &'a RemoteConnectionService,
    windows: &'a RemoteWindowRegistry,
}
impl<'a> RemoteRoute<'a> {
    pub(crate) fn admit_repository(&self, endpoint: &str) -> Result<(), IpcError> {
        let window =
            self.windows.resolve_optional(self.label)?.ok_or(Error::RemoteSessionUnavailable)?;
        self.service.admit_repository(&window, endpoint).map_err(IpcError::from)
    }
    pub fn new<R: tauri::Runtime>(
        window: &'a tauri::Window<R>,
        service: &'a RemoteConnectionService,
        windows: &'a RemoteWindowRegistry,
    ) -> Self {
        Self::labelled(window.label(), service, windows)
    }
    pub(super) fn labelled(
        label: &'a str,
        service: &'a RemoteConnectionService,
        windows: &'a RemoteWindowRegistry,
    ) -> Self {
        Self { label, service, windows }
    }
    fn window(&self) -> shared_errors::Result<RegisteredRemoteWindow> {
        let window = self.windows.resolve(self.label)?;
        if window.is_retired() {
            return Err(Error::RemoteSessionUnavailable);
        }
        Ok(window)
    }
    async fn request(
        &self,
        endpoint: &str,
        operation: RepositoryOperation,
        job: Option<JobId>,
    ) -> Result<RepositoryResult, IpcError> {
        let window = self.window()?;
        let response = match job {
            Some(job) => self.service.request_job(&window, endpoint, job, operation).await?,
            None => self.service.request(&window, endpoint, operation).await?,
        };
        settled(response)
    }
}

fn settled(response: RpcResponse<RepositoryResult>) -> Result<RepositoryResult, IpcError> {
    match response {
        RpcResponse::Success(success) => Ok(success.result),
        RpcResponse::Failure(failure) => Err(rpc_failure_ipc_error(failure)),
    }
}

pub(crate) fn is_remote(repo_path: &str) -> shared_errors::Result<bool> {
    Ok(matches!(parse_repository_endpoint(repo_path)?, RepositoryEndpoint::Remote { .. }))
}

pub(crate) async fn flow(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: FlowOperation,
) -> Result<FlowResult, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    route.admit_repository(repo_path)?;
    let RepositoryEndpoint::Remote { path, .. } = parse_repository_endpoint(repo_path)? else {
        return Err(transport(RESULT_MISMATCH).into());
    };
    let expected = operation.clone();
    let RepositoryResult::Flow(mut result) =
        route.request(repo_path, RepositoryOperation::Flow(operation), None).await?
    else {
        return Err(transport(RESULT_MISMATCH).into());
    };
    if !result.matches(&expected, &path) {
        return Err(transport(RESULT_MISMATCH).into());
    }
    match &mut result {
        FlowResult::Execution(execution) => {
            execution.package.repository_path = repo_path.to_owned()
        }
        FlowResult::List { executions, .. } => {
            for execution in executions {
                execution.package.repository_path = repo_path.to_owned();
            }
        }
        FlowResult::ForRun(Some(execution)) => {
            execution.package.repository_path = repo_path.to_owned()
        }
        FlowResult::ForRun(None) => {}
    }
    Ok(result)
}

pub(crate) async fn read(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: ReadOperation,
) -> Result<ReadResult, IpcError> {
    read_job(route, repo_path, operation, None).await
}

pub(crate) async fn read_job(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: ReadOperation,
    job: Option<JobId>,
) -> Result<ReadResult, IpcError> {
    read_job_in_lane(route, repo_path, operation, job, JobLane::Interactive).await
}

pub(crate) async fn read_job_in_lane(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: ReadOperation,
    job: Option<JobId>,
    lane: JobLane,
) -> Result<ReadResult, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    route.admit_repository(repo_path)?;
    let request =
        RepositoryOperation::ReadInLane { operation: operation.remote_history_request()?, lane };
    match route.request(repo_path, request, job).await? {
        RepositoryResult::Read(result) => Ok(result.settle_remote_history(&operation)?),
        _ => Err(transport(RESULT_MISMATCH).into()),
    }
}

pub(crate) async fn mutation(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: MutationOperation,
    job: Option<JobId>,
) -> Result<MutationResult, IpcError> {
    if job.is_some() {
        return Err(Error::Validation { reason: MUTATION_JOB.to_owned() }.into());
    }
    let route = route.ok_or_else(unsupported)?;
    match route.request(repo_path, RepositoryOperation::Mutation(operation), None).await? {
        RepositoryResult::Mutation(result) => Ok(result),
        _ => Err(transport(RESULT_MISMATCH).into()),
    }
}

pub(crate) async fn repository_transport(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    operation: TransportOperation,
    job: Option<JobId>,
) -> Result<TransportResult, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    let window = route.window()?;
    match route.service.request_transport(&window, repo_path, job, operation).await? {
        TransportReply::OutcomeUnknown => Err(outcome_unknown_ipc_error()),
        TransportReply::Settled(response) => match settled(*response)? {
            RepositoryResult::Transport(result) => Ok(result),
            _ => Err(transport(RESULT_MISMATCH).into()),
        },
    }
}

pub(crate) async fn list_leases(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
) -> Result<Vec<AgentWorktreeLease>, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    route.admit_repository(repo_path)?;
    let operation = RepositoryOperation::LeaseControl(LeaseControlOperation::List {});
    match route.request(repo_path, operation, None).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
            Ok(Vec::from(leases))
        }
        _ => Err(transport(RESULT_MISMATCH).into()),
    }
}

pub(crate) async fn break_remote_lease(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    lease_id: String,
) -> Result<(), IpcError> {
    let route = route.ok_or_else(unsupported)?;
    let lease_id = RemoteLeaseId::try_from(lease_id)?;
    let operation = RepositoryOperation::LeaseControl(LeaseControlOperation::Break { lease_id });
    match route.request(repo_path, operation, None).await? {
        RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested { .. }) => Ok(()),
        _ => Err(transport(RESULT_MISMATCH).into()),
    }
}

pub(crate) async fn list_worker_profiles(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
) -> Result<Vec<RemoteWorkerProfile>, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    route.admit_repository(repo_path)?;
    let window = route.window()?;
    list_worker_profiles_impl(|operation| route.service.request(&window, repo_path, operation))
        .await
        .map_err(worker_failure)
}

pub(crate) async fn launch_worker(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
    profile_id: String,
    task_id: String,
    input: String,
) -> Result<RemoteWorkerLaunch, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    let window = route.window()?;
    WorkerProfileId::try_from(profile_id.clone())?;
    WorkerTaskId::try_from(task_id.clone())?;
    WorkerTaskInput::try_from(input.clone())?;
    route.service.admit_repository(&window, repo_path).map_err(|error| match error {
        Error::RemotePeerClosed => IpcError::from(Error::RemoteSessionUnavailable),
        other => IpcError::from(other),
    })?;
    match route
        .service
        .provision_worker_resources(&window, repo_path)
        .await
        .map_err(super::ipc_error)?
        .status
    {
        ResourceBundleStatus::Available => {}
        ResourceBundleStatus::FailedVerification => {
            return Err(super::ipc_error(RemoteConnectError::ResourceBundleFailedVerification));
        }
        ResourceBundleStatus::Missing | ResourceBundleStatus::Unknown => {
            return Err(super::ipc_error(RemoteConnectError::ResourceBundleUnavailable));
        }
    }
    launch_worker_impl(profile_id, task_id, input, |operation| {
        route.service.request_bound(&window, repo_path, operation)
    })
    .await
    .map_err(worker_failure)
}

pub(crate) async fn provision_worker_resources(
    route: Option<RemoteRoute<'_>>,
    repo_path: &str,
) -> Result<ResourceBundleStatus, IpcError> {
    let route = route.ok_or_else(unsupported)?;
    route.admit_repository(repo_path)?;
    let window = route.window()?;
    route
        .service
        .provision_worker_resources(&window, repo_path)
        .await
        .map(|staged| staged.status)
        .map_err(super::ipc_error)
}

fn worker_failure(failure: RemoteWorkerFailure) -> IpcError {
    match failure {
        RemoteWorkerFailure::Operation(error) => IpcError::from(error),
        RemoteWorkerFailure::Rpc(failure) => rpc_failure_ipc_error(*failure),
    }
}

pub(crate) fn poll_job(
    route: Option<RemoteRoute<'_>>,
    job: &JobId,
) -> Result<JobProgress, IpcError> {
    if let Some(route) = route {
        let window = route.windows.resolve_optional(route.label)?;
        if let Some(progress) = route.service.poll_job(window.as_ref(), job)? {
            return Ok(progress);
        }
    }
    crate::ipc::dispatch::poll_job(job)
}

pub(crate) fn cancel_job(
    route: Option<RemoteRoute<'_>>,
    request: &JobCancelRequest,
) -> Result<JobProgress, IpcError> {
    if let Some(route) = route {
        let window = route.windows.resolve_optional(route.label)?;
        if let Some(progress) = route.service.cancel_job(window.as_ref(), request)? {
            return Ok(progress);
        }
    }
    crate::ipc::dispatch::cancel_job(request)
}

pub(crate) fn reserve_local(
    route: Option<RemoteRoute<'_>>,
    job: Option<&JobId>,
) -> shared_errors::Result<Option<LocalJobReservation>> {
    match (route, job) {
        (Some(route), Some(job)) => route.service.reserve_local_job(job).map(Some),
        _ => Ok(None),
    }
}

fn unsupported() -> Error {
    Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }
}
