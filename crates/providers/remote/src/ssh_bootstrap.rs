use crate::ssh_staging::Input;
use crate::{AuthSecret, Cancellation, SshDaemonLauncher, SshLauncherExit, StagedDaemon};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::{
    decode_bootstrap_receipt, encode_bootstrap_frame, BootstrapToken, DaemonBootstrapReceipt,
    DaemonBootstrapRequest, BOOTSTRAP_TOKEN_BYTES,
};
use shared_types::remote_connect::RemoteConnectIntent;
use std::time::Duration;
use tokio::sync::oneshot;

const SESSION_BYTES: usize = 16;
const OBSERVER_LIMIT: Duration = Duration::from_secs(180);
type Result<T> = std::result::Result<T, Error>;

pub struct OwnedRemoteDaemon {
    launcher: SshDaemonLauncher,
    receipt: DaemonBootstrapReceipt,
    secret: AuthSecret,
    expected_version: String,
}
impl OwnedRemoteDaemon {
    pub fn secret(&self) -> &AuthSecret {
        &self.secret
    }
    pub fn socket_path(&self) -> &str {
        self.receipt.socket_path()
    }
    pub fn expected_version(&self) -> &str {
        &self.expected_version
    }
    pub fn is_running(&self) -> bool {
        self.launcher.is_running()
    }
    pub async fn wait_for_exit(&mut self) -> Result<Option<i32>> {
        self.launcher.wait_for_exit().await
    }
    pub async fn shutdown(self) -> Result<SshLauncherExit> {
        let Self { launcher, receipt, secret, expected_version } = self;
        let result = launcher.shutdown().await;
        drop((receipt, secret, expected_version));
        result
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}
struct PreparedInput {
    request: DaemonBootstrapRequest,
    frame: Input,
    secret: AuthSecret,
}

pub async fn prepare_and_launch(
    staged: StagedDaemon,
    intent: RemoteConnectIntent,
) -> Result<OwnedRemoteDaemon> {
    tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let result = supervise(staged, intent, stop).await;
        deliver(sender, result).await
    });
    tokio::time::timeout(OBSERVER_LIMIT, receiver)
        .await
        .map_err(|_| {
            combine(
                Error::Timeout { phase: Phase::Preparation },
                uncertain("preparation_supervisor_unconfirmed"),
            )
        })?
        .map_err(|_| Error::SupervisorStopped)?
}

fn input(staged: &StagedDaemon, intent: &RemoteConnectIntent) -> Result<PreparedInput> {
    let mut session = [0; SESSION_BYTES];
    let mut token = [0; BOOTSTRAP_TOKEN_BYTES];
    getrandom::fill(&mut session).map_err(|_| random_error())?;
    getrandom::fill(&mut token).map_err(|_| random_error())?;
    let session: String = session.iter().map(|byte| format!("{byte:02x}")).collect();
    let request = staged.bootstrap_request(intent, &session)?;
    let frame = encode_bootstrap_frame(&request, &BootstrapToken::from_bytes(token))?;
    Ok(PreparedInput {
        request,
        frame: Input::Bootstrap(frame),
        secret: AuthSecret::from_bytes(token),
    })
}

async fn supervise(
    staged: StagedDaemon,
    intent: RemoteConnectIntent,
    stop: Cancellation,
) -> Result<OwnedRemoteDaemon> {
    let prepared = match input(&staged, &intent) {
        Ok(prepared) => prepared,
        Err(primary) => return fail_staging(staged, primary).await,
    };
    supervise_prepared(staged, prepared, stop).await
}

async fn supervise_prepared(
    staged: StagedDaemon,
    prepared: PreparedInput,
    stop: Cancellation,
) -> Result<OwnedRemoteDaemon> {
    let launch_config = match staged.launch_config() {
        Ok(config) => config,
        Err(primary) => return fail_staging(staged, primary).await,
    };
    if stop.requested() {
        return fail_staging(staged, Error::Cancelled).await;
    }
    let PreparedInput { request, frame, secret } = prepared;
    let result = staged
        .prepare(frame, stop.clone())
        .await
        .and_then(|bytes| Ok(decode_bootstrap_receipt(&bytes, &request)?));
    let receipt = match result {
        Ok(receipt) => receipt,
        Err(primary) => {
            return fail_staging(
                staged,
                combine(primary, uncertain("unconfirmed_preparation_runtime")),
            )
            .await;
        }
    };
    let launcher = match SshDaemonLauncher::start(launch_config, &receipt) {
        Ok(launcher) => launcher,
        Err(primary) => {
            return fail_staging(
                staged,
                combine(primary, uncertain("confirmed_runtime_could_not_launch")),
            )
            .await;
        }
    };
    let owned = OwnedRemoteDaemon {
        launcher,
        receipt,
        secret,
        expected_version: request.artifact().binary_version().to_owned(),
    };
    if stop.requested() {
        let error = stop_owner(owned, Error::Cancelled).await;
        return fail_staging(staged, error).await;
    }
    if let Err(primary) = staged.cleanup().await {
        return Err(stop_owner(owned, primary).await);
    }
    if stop.requested() {
        return Err(stop_owner(owned, Error::Cancelled).await);
    }
    Ok(owned)
}
async fn fail_staging(staged: StagedDaemon, primary: Error) -> Result<OwnedRemoteDaemon> {
    match staged.cleanup().await {
        Ok(()) => Err(primary),
        Err(cleanup) => Err(combine(primary, cleanup)),
    }
}
async fn stop_owner(owned: OwnedRemoteDaemon, primary: Error) -> Error {
    match owned.shutdown().await {
        Ok(_) => primary,
        Err(cleanup) => combine(primary, cleanup),
    }
}
async fn deliver(
    sender: oneshot::Sender<Result<OwnedRemoteDaemon>>,
    result: Result<OwnedRemoteDaemon>,
) -> Result<()> {
    match sender.send(result) {
        Ok(()) => Ok(()),
        Err(Ok(owned)) => owned.shutdown().await.map(|_| ()),
        Err(Err(error)) => Err(error),
    }
}
fn random_error() -> Error {
    Error::Io {
        phase: Phase::Preparation,
        operation: "bootstrap_randomness",
        source: std::io::ErrorKind::Other.into(),
    }
}
fn uncertain(operation: &'static str) -> Error {
    Error::Io {
        phase: Phase::Shutdown,
        operation,
        source: std::io::Error::other("remote runtime cleanup is unconfirmed"),
    }
}
fn combine(primary: Error, cleanup: Error) -> Error {
    Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) }
}

#[cfg(test)]
#[path = "../tests/private/ssh_bootstrap.rs"]
mod tests;
