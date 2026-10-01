use std::future::Future;
use std::path::PathBuf;

use providers_remote::{
    REMOTE_DIRECTORY_LISTING_LIMIT, REMOTE_HOST_SPECS_PROBE_LIMIT, SshDirectoryConfig,
    SshHostSpecsConfig,
};
use shared_errors::{Error, SshConfigError, SshDirectoryError, SshHostSpecsError};
use shared_types::remote_clone::{CloneCancelOutcome, CloneStartOutcome, RemoteCloneRequest};
use shared_types::remote_connect::{
    RemoteDirectoryListing, RemoteDirectoryRequest, SshConfigHosts,
};
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
use shared_types::remote_protocol::{RemoteCloneJobId, RpcErrorResponse, RpcResponse};
use workspace_runtime::clone_operation::{CloneOperation, CloneResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const RESOLVE_KNOWN_HOSTS: &str = "resolve_known_hosts";
const REMOTE_CLONE_RESULT_MISMATCH: &str = "remote clone result mismatch";

pub enum SshConfigListingFailure {
    Task,
    Config(SshConfigError),
}

pub async fn list_ssh_config_hosts_impl() -> Result<SshConfigHosts, SshConfigListingFailure> {
    tokio::task::spawn_blocking(providers_remote::list_ssh_config_hosts)
        .await
        .map_err(|_| SshConfigListingFailure::Task)?
        .map_err(SshConfigListingFailure::Config)
}

pub enum SshProbeFailure<E> {
    Setup(Error),
    Probe(E),
}

pub async fn list_remote_directory_impl<F>(
    request: &RemoteDirectoryRequest,
    discover_ssh_binary: F,
) -> Result<RemoteDirectoryListing, SshProbeFailure<SshDirectoryError>>
where
    F: FnOnce() -> shared_errors::Result<PathBuf>,
{
    let known_hosts = providers_remote::user_known_hosts().map_err(SshProbeFailure::Probe)?;
    let config = SshDirectoryConfig {
        ssh_binary: discover_ssh_binary().map_err(SshProbeFailure::Setup)?,
        known_hosts,
        timeout: REMOTE_DIRECTORY_LISTING_LIMIT,
    };
    providers_remote::list_remote_directory(config, request).await.map_err(SshProbeFailure::Probe)
}

pub async fn remote_host_specs_impl<F>(
    request: &RemoteHostSpecsRequest,
    discover_ssh_binary: F,
) -> Result<RemoteHostSpecs, SshProbeFailure<SshHostSpecsError>>
where
    F: FnOnce() -> shared_errors::Result<PathBuf>,
{
    let known_hosts = providers_remote::user_known_hosts().map_err(|error| {
        SshProbeFailure::Probe(match error {
            SshDirectoryError::HostTrustUnusable { reason } => {
                SshHostSpecsError::HostTrustUnusable { reason }
            }
            other => SshHostSpecsError::Io {
                operation: RESOLVE_KNOWN_HOSTS,
                source: std::io::Error::other(other.to_string()),
            },
        })
    })?;
    let config = SshHostSpecsConfig {
        ssh_binary: discover_ssh_binary().map_err(SshProbeFailure::Setup)?,
        known_hosts,
        timeout: REMOTE_HOST_SPECS_PROBE_LIMIT,
    };
    providers_remote::probe_host_specs(config, request).await.map_err(SshProbeFailure::Probe)
}

pub enum RemoteCloneFailure {
    Operation(Error),
    Rpc(Box<RpcErrorResponse>),
}

pub async fn start_remote_clone_impl<F, Fut>(
    request: RemoteCloneRequest,
    request_host: F,
) -> Result<CloneStartOutcome, RemoteCloneFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = shared_errors::Result<RpcResponse<RepositoryResult>>>,
{
    request.ensure_network_transport().map_err(RemoteCloneFailure::Operation)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Start(request));
    let response = request_host(operation).await.map_err(RemoteCloneFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Start(outcome)) => Ok(outcome),
            _ => Err(RemoteCloneFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_CLONE_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteCloneFailure::Rpc(Box::new(failure))),
    }
}

pub async fn cancel_remote_clone_impl<F, Fut>(
    job_id: String,
    request_host: F,
) -> Result<CloneCancelOutcome, RemoteCloneFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = shared_errors::Result<RpcResponse<RepositoryResult>>>,
{
    let job_id = RemoteCloneJobId::try_from(job_id).map_err(RemoteCloneFailure::Operation)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(job_id));
    let response = request_host(operation).await.map_err(RemoteCloneFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Cancel(outcome)) => Ok(outcome),
            _ => Err(RemoteCloneFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_CLONE_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteCloneFailure::Rpc(Box::new(failure))),
    }
}
