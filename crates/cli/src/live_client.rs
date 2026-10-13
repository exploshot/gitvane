use crate::GlobalArgs;
use crate::reply::{Failure, result_mismatch, settle_live};
use crate::target::{Client, open_host_client};
use shared_errors::Error;
use shared_types::remote_protocol::{RpcFailureCode, RpcResponse};
use std::path::PathBuf;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const DAEMON_RUNTIME_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
const DAEMON_STATE: &str = "live job controller";
const DAEMON_OWNER: &str = "the running gitvane-daemon process";
const LIVE_OPERATION: &str = "live controller";

#[derive(Clone, Copy)]
enum LiveTarget {
    DaemonSession,
    HostController,
}

pub(crate) async fn request(
    global: &GlobalArgs,
    operation: LiveOperation,
) -> Result<(LiveResult, Option<String>), Failure> {
    let runtime = runtime_directory(global)?;
    let client = open_host_client(&runtime).await?;
    exchange(client, operation, LiveTarget::DaemonSession).await
}

pub(crate) async fn request_host_controller(
    global: &GlobalArgs,
    operation: LiveOperation,
) -> Result<(LiveResult, Option<String>), Failure> {
    let runtime = runtime_directory(global)?;
    let client = open_host_client(&runtime).await.map_err(|failure| match failure {
        Failure::Local(Error::RemoteSessionUnavailable) => controller_unavailable(),
        other => other,
    })?;
    exchange(client, operation, LiveTarget::HostController).await
}

async fn exchange(
    client: Client,
    operation: LiveOperation,
    target: LiveTarget,
) -> Result<(LiveResult, Option<String>), Failure> {
    let response = client
        .request(client.host_grant().clone(), RepositoryOperation::LiveControl(operation.clone()))
        .await;
    let closed = client.shutdown().await;
    let session_lost =
        matches!(&closed, Err(Error::RemotePeerClosed | Error::RemoteSessionUnavailable));
    let response =
        response.map_err(|error| transport_failure(error, target)).and_then(|response| {
            match response {
                RpcResponse::Success(success) => match success.result {
                    RepositoryResult::LiveControl(result) if result.matches(&operation) => {
                        Ok(result)
                    }
                    _ => Err(result_mismatch(LIVE_OPERATION)),
                },
                RpcResponse::Failure(failure)
                    if session_lost && failure.error.code == RpcFailureCode::OutcomeUnknown =>
                {
                    Err(session_unavailable(target))
                }
                RpcResponse::Failure(failure) => Err(Failure::from_rpc(failure)),
            }
        });
    settle_live(response, closed.map_err(|error| transport_failure(error, target)))
}

fn transport_failure(error: Error, target: LiveTarget) -> Failure {
    match error {
        Error::RemotePeerClosed | Error::RemoteSessionUnavailable => session_unavailable(target),
        other => other.into(),
    }
}

fn session_unavailable(target: LiveTarget) -> Failure {
    match target {
        LiveTarget::DaemonSession => Error::RemoteSessionUnavailable.into(),
        LiveTarget::HostController => controller_unavailable(),
    }
}

fn runtime_directory(global: &GlobalArgs) -> Result<PathBuf, Failure> {
    global
        .daemon
        .clone()
        .or_else(|| global.remote.clone())
        .or_else(|| {
            std::env::var_os(DAEMON_RUNTIME_ENV)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .ok_or_else(controller_unavailable)
}

fn controller_unavailable() -> Failure {
    Error::ProcessStateUnavailable { state: DAEMON_STATE, owner: DAEMON_OWNER }.into()
}
