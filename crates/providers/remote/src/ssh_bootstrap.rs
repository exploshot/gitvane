use crate::VerifiedResourceBundle;
use crate::remote_consent::DeploymentConsentToken;
use crate::ssh_staging::Input;
use crate::{
    AuthSecret, Cancellation, SshDaemonLauncher, SshLauncherExit, SshStderrTail, StagedDaemon,
};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::{
    BOOTSTRAP_TOKEN_BYTES, BootstrapToken, DaemonBootstrapReceipt, DaemonBootstrapRequest,
    decode_bootstrap_receipt, encode_bootstrap_frame,
};
use shared_types::remote_connect::RemoteConnectIntent;
use std::time::Duration;
use tokio::sync::oneshot;

const SESSION_BYTES: usize = 16;
const OBSERVER_LIMIT: Duration = Duration::from_secs(1800);
pub(crate) const READY_LIMIT: Duration = Duration::from_secs(30);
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
    pub fn exit_code(&self) -> Option<i32> {
        self.launcher.exit_code()
    }
    pub fn stderr_tail(&self) -> SshStderrTail {
        self.launcher.stderr_tail()
    }
    pub async fn wait_for_exit(&mut self) -> Result<Option<i32>> {
        self.launcher.wait_for_exit().await
    }
    async fn wait_ready(&mut self) -> Result<()> {
        tokio::time::timeout(READY_LIMIT, self.launcher.wait_ready())
            .await
            .map_err(|_| Error::Timeout { phase: Phase::Launch, budget: READY_LIMIT })?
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
    prepare_and_launch_inner(staged, intent, None).await
}

pub async fn prepare_and_launch_with_resources(
    staged: StagedDaemon,
    intent: RemoteConnectIntent,
    bundle: VerifiedResourceBundle,
    consent: &DeploymentConsentToken,
) -> Result<OwnedRemoteDaemon> {
    staged.ensure_resource_consent(&bundle, consent)?;
    prepare_and_launch_inner(staged, intent, Some(bundle)).await
}

async fn prepare_and_launch_inner(
    staged: StagedDaemon,
    intent: RemoteConnectIntent,
    bundle: Option<VerifiedResourceBundle>,
) -> Result<OwnedRemoteDaemon> {
    tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let result = supervise(staged, intent, bundle, stop).await;
        deliver_owned(sender, result).await
    });
    tokio::time::timeout(OBSERVER_LIMIT, receiver)
        .await
        .map_err(|_| {
            combine(
                Error::Timeout { phase: Phase::Preparation, budget: OBSERVER_LIMIT },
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
    let frame = Input::Bootstrap(frame);
    Ok(PreparedInput { request, frame, secret: AuthSecret::from_bytes(token) })
}

async fn supervise(
    staged: StagedDaemon,
    intent: RemoteConnectIntent,
    bundle: Option<VerifiedResourceBundle>,
    stop: Cancellation,
) -> Result<OwnedRemoteDaemon> {
    let prepared = input(&staged, &intent);
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(primary) => return fail_staging(staged, primary).await,
    };
    supervise_prepared(staged, prepared, bundle, stop).await
}

async fn supervise_prepared(
    staged: StagedDaemon,
    prepared: PreparedInput,
    bundle: Option<VerifiedResourceBundle>,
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
    if let Some(bundle) = bundle
        && let Err(primary) = staged.stage_resources(bundle, stop.clone()).await
    {
        let primary = match staged.discard_prepared(receipt.runtime_directory()).await {
            Ok(()) => primary,
            Err(cleanup) => combine(primary, cleanup),
        };
        return fail_staging(staged, primary).await;
    }
    if stop.requested() {
        return cancel_prepared_runtime(staged, receipt.runtime_directory()).await;
    }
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
    let mut owned = OwnedRemoteDaemon {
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
    let ready = tokio::select! {
        result = owned.wait_ready() => result,
        _ = stop.cancelled() => Err(Error::Cancelled),
    };
    if let Err(primary) = ready {
        return Err(stop_owner(owned, primary).await);
    }
    Ok(owned)
}
pub async fn cancel_prepared_runtime(
    staged: StagedDaemon,
    runtime_directory: &str,
) -> Result<OwnedRemoteDaemon> {
    let primary = match staged.discard_prepared(runtime_directory).await {
        Ok(()) => Error::Cancelled,
        Err(cleanup) => combine(Error::Cancelled, cleanup),
    };
    fail_staging(staged, primary).await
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
        Err(cleanup) if reports_launch_outcome(&primary, &cleanup) => primary,
        Err(cleanup) => combine(primary, cleanup),
    }
}
fn reports_launch_outcome(primary: &Error, cleanup: &Error) -> bool {
    let launch_outcome = matches!(
        cleanup,
        Error::AppArmorProfileUnavailable { .. }
            | Error::ResourceDirectoryUnavailable { .. }
            | Error::Protocol(shared_errors::Error::OwnedRemoteDataBusy)
            | Error::Exited { phase: Phase::Launch, .. }
    );
    launch_outcome && primary.typed_code_class() == cleanup.typed_code_class()
}
pub async fn deliver_owned(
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
        source: std::io::Error::other(
            "a runtime directory may remain on the host; its removal was not confirmed",
        ),
    }
}
fn combine(primary: Error, cleanup: Error) -> Error {
    Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) }
}
