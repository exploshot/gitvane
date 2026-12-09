use crate::GlobalArgs;
use crate::reply::{Failure, result_mismatch, settle_live};
use crate::target::{Client, open_host_client};
use shared_errors::Error;
use shared_types::remote_protocol::RpcResponse;
use std::path::PathBuf;
use workspace_runtime::daemon_runtime::RUNTIME_DIRECTORY_ENV;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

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
    let client =
        open_host_client(&runtime, forwarded(global)).await.map_err(|failure| match failure {
            Failure::Local(error) => transport_failure(error, LiveTarget::DaemonSession),
            other => other,
        })?;
    exchange(client, operation, LiveTarget::DaemonSession).await
}

pub(crate) fn controller_configured(global: &GlobalArgs) -> bool {
    controller_runtime(global).is_some()
}

pub(crate) async fn request_host_controller(
    global: &GlobalArgs,
    operation: LiveOperation,
) -> Result<(LiveResult, Option<String>), Failure> {
    let session = ControllerSession::open(global).await?;
    let response = session.call(operation).await;
    let closed = session.close().await;
    settle_live(response, closed)
}

pub(crate) struct ControllerSession {
    client: Client,
}

impl ControllerSession {
    pub(crate) async fn open(global: &GlobalArgs) -> Result<Self, Failure> {
        let runtime = runtime_directory(global)?;
        let client =
            open_host_client(&runtime, forwarded(global)).await.map_err(
                |failure| match failure {
                    Failure::Local(error) => transport_failure(error, LiveTarget::HostController),
                    other => other,
                },
            )?;
        Ok(Self { client })
    }

    pub(crate) async fn call(&self, operation: LiveOperation) -> Result<LiveResult, Failure> {
        call(&self.client, operation, LiveTarget::HostController).await
    }

    pub(crate) async fn close(self) -> Result<(), Failure> {
        self.client
            .shutdown()
            .await
            .map_err(|error| transport_failure(error, LiveTarget::HostController))
    }
}

async fn exchange(
    client: Client,
    operation: LiveOperation,
    target: LiveTarget,
) -> Result<(LiveResult, Option<String>), Failure> {
    let response = call(&client, operation, target).await;
    let closed = client.shutdown().await;
    settle_live(response, closed.map_err(|error| transport_failure(error, target)))
}

async fn call(
    client: &Client,
    operation: LiveOperation,
    target: LiveTarget,
) -> Result<LiveResult, Failure> {
    let response = client
        .request(client.host_grant().clone(), RepositoryOperation::LiveControl(operation.clone()))
        .await
        .map_err(|error| transport_failure(error, target))?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::LiveControl(result) if result.matches(&operation) => Ok(result),
            _ => Err(result_mismatch(LIVE_OPERATION)),
        },
        RpcResponse::Failure(failure) => Err(Failure::from_rpc(failure)),
    }
}

fn transport_failure(error: Error, target: LiveTarget) -> Failure {
    match error.root_cause() {
        Error::RemotePeerClosed | Error::RemoteSessionUnavailable => session_unavailable(target),
        Error::RemoteCall { code, .. } if *code == Error::RemotePeerClosed.code() => {
            session_unavailable(target)
        }
        _ => error.into(),
    }
}

fn session_unavailable(target: LiveTarget) -> Failure {
    match target {
        LiveTarget::DaemonSession => Error::RemoteSessionUnavailable.into(),
        LiveTarget::HostController => controller_unavailable(),
    }
}

fn runtime_directory(global: &GlobalArgs) -> Result<PathBuf, Failure> {
    controller_runtime(global).ok_or_else(controller_unavailable)
}

fn forwarded(global: &GlobalArgs) -> bool {
    global.daemon.is_none() && global.remote.is_some()
}

fn controller_runtime(global: &GlobalArgs) -> Option<PathBuf> {
    global.daemon.clone().or_else(|| global.remote.clone()).or_else(|| {
        std::env::var_os(RUNTIME_DIRECTORY_ENV).filter(|value| !value.is_empty()).map(PathBuf::from)
    })
}

fn controller_unavailable() -> Failure {
    Error::ProcessStateUnavailable { state: DAEMON_STATE, owner: DAEMON_OWNER }.into()
}
