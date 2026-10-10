use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::oauth::{SessionRequest, SessionResponse, session_protocol, session_unavailable};
use providers::oauth::attempt::{
    BrowserExit, BrowserOpener, ConnectFuture, SignInCompletion, SignInSink,
};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use rustix::fs::{FlockOperation, flock};
use shared_errors::Error;
use shared_types::provider::{ProviderAccountView, ProviderSignInRequest, ProviderSignInStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::data_dir;

const SOCKET_LOCK_NAME: &str = "oauth-session.lock";
const SERVICE_ARGUMENT: &str = "--oauth-session-service";
const BROWSER_UNAVAILABLE: &str = "the system browser could not be opened";
const CALLBACK_INPUT_INVALID: &str = "provider callback input is invalid";
const CALLBACK_LINE_END_BYTES: usize = 2;
#[cfg(target_os = "macos")]
const BROWSER_COMMAND: &str = "open";
#[cfg(target_os = "linux")]
const BROWSER_COMMAND: &str = "xdg-open";
const SERVICE_IDLE_SECONDS: u64 = 60 * 15;
const FIXTURE_IDLE_SECONDS: u64 = 60;
const START_RETRIES: usize = 100;
const START_RETRY_MILLIS: u64 = 50;
const READY_RETRIES: usize = 150;
const READY_RETRY_MILLIS: u64 = 100;
const SOCKET_PERMISSIONS: u32 = 0o600;
const SOCKET_CONNECT_OPERATION: &str = "oauth_socket_connect";
const SOCKET_INSPECTION_OPERATION: &str = "oauth_socket_inspection";

fn browser_unavailable() -> Error {
    Error::Ipc { detail: BROWSER_UNAVAILABLE.to_owned() }
}

fn reap_browser(mut child: std::process::Child) -> shared_errors::Result<BrowserExit> {
    let (sender, receiver) = std::sync::mpsc::channel::<std::process::Child>();
    let (result_sender, result_receiver) = tokio::sync::oneshot::channel();
    if std::thread::Builder::new()
        .spawn(move || {
            let result = receiver
                .recv()
                .map_err(|_| browser_unavailable())
                .and_then(|mut child| child.wait().map_err(|_| browser_unavailable()))
                .and_then(
                    |status| {
                        if status.success() { Ok(()) } else { Err(browser_unavailable()) }
                    },
                );
            let _ = result_sender.send(result);
        })
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(browser_unavailable());
    }
    if let Err(error) = sender.send(child) {
        let mut child = error.0;
        let _ = child.kill();
        let _ = child.wait();
        return Err(browser_unavailable());
    }
    Ok(Box::pin(async move { result_receiver.await.map_err(|_| browser_unavailable())? }))
}

struct SystemBrowser;

impl BrowserOpener for SystemBrowser {
    fn open(&self, url: &str) -> shared_errors::Result<BrowserExit> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let mut child = std::process::Command::new(BROWSER_COMMAND)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| browser_unavailable())?;
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    return Ok(Box::pin(std::future::ready(Ok(()))));
                }
                Ok(Some(_)) => return Err(browser_unavailable()),
                Ok(None) => return reap_browser(child),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        Err(browser_unavailable())
    }
}

struct AccountSink {
    database: Arc<store::SqlStore>,
}

impl SignInSink for AccountSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move {
            let sessions = gitvane_core::provider_accounts::session_dependencies(
                Arc::clone(&self.database),
                Arc::new(OsOAuthCredentialStore),
            )?;
            let transport: Arc<dyn HttpTransport> =
                Arc::new(ReqwestTransport::new(TransportConfig::default())?);
            let prepared = gitvane_core::provider_accounts::prepare_oauth_connection(
                completion, transport, &sessions,
            )
            .await?;
            let guard = gitvane_core::provider_accounts::begin_oauth_publication(
                &self.database,
                &prepared.profile,
                prepared.publication,
            )
            .await?;
            let guard = gitvane_core::provider_accounts::publish_oauth_connection(
                Arc::clone(&self.database),
                Arc::clone(&sessions.oauth_credentials),
                prepared.profile,
                prepared.scope,
                prepared.envelope,
                guard,
                true,
            )
            .await?;
            let account = prepared.account;
            let registration = gitvane_core::provider_adapter::account_registration(
                prepared.adapter.scope(),
                &account,
            )?;
            let record = self.database.register_provider_account(registration).await?;
            let view = ProviderAccountView::new(account, record.id.as_str().to_owned())
                .with_compatibility(prepared.compatibility);
            guard.complete(view.clone()).await;
            Ok(view)
        })
    }
}

fn socket_path() -> shared_errors::Result<PathBuf> {
    Ok(data_dir::app_data_dir()?.join(gitvane_core::oauth::SESSION_SOCKET_NAME))
}

fn lock_socket(directory: &std::path::Path) -> shared_errors::Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(SOCKET_PERMISSIONS)
        .open(directory.join(SOCKET_LOCK_NAME))
        .map_err(|_| session_unavailable())?;
    flock(&lock, FlockOperation::LockExclusive).map_err(|_| session_unavailable())?;
    Ok(lock)
}

async fn listener_is_live(path: &std::path::Path) -> shared_errors::Result<bool> {
    match UnixStream::connect(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::ConnectionRefused => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match std::fs::symlink_metadata(path) {
                Err(missing) if missing.kind() == ErrorKind::NotFound => Ok(false),
                Ok(_) => Err(socket_io(SOCKET_CONNECT_OPERATION, path, error)),
                Err(inspect) => Err(socket_io(SOCKET_INSPECTION_OPERATION, path, inspect)),
            }
        }
        Err(error) => Err(socket_io(SOCKET_CONNECT_OPERATION, path, error)),
    }
}

fn socket_io(operation: &'static str, path: &std::path::Path, error: std::io::Error) -> Error {
    Error::Repo { operation, path: Some(path.to_path_buf()), detail: error.to_string() }
}

async fn exchange(request: &SessionRequest) -> shared_errors::Result<ProviderSignInStatus> {
    gitvane_core::oauth::exchange_session(&data_dir::app_data_dir()?, request).await?.status()
}

pub async fn begin(request: ProviderSignInRequest) -> shared_errors::Result<ProviderSignInStatus> {
    let wire = SessionRequest::Begin { kind: request.kind, scope_profile: request.scope_profile };
    match exchange(&wire).await {
        Ok(status) => return ready_status(status).await,
        Err(Error::OAuthSessionUnavailable) => {}
        Err(error) => return Err(error),
    }
    let executable = std::env::current_exe().map_err(|_| session_unavailable())?;
    std::process::Command::new(executable)
        .arg(SERVICE_ARGUMENT)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| session_unavailable())?;
    for _ in 0..START_RETRIES {
        tokio::time::sleep(Duration::from_millis(START_RETRY_MILLIS)).await;
        match exchange(&wire).await {
            Ok(status) => return ready_status(status).await,
            Err(Error::OAuthSessionUnavailable) => {}
            Err(error) => return Err(error),
        }
    }
    Err(session_unavailable())
}

async fn ready_status(
    mut status: ProviderSignInStatus,
) -> shared_errors::Result<ProviderSignInStatus> {
    for _ in 0..READY_RETRIES {
        if status.state != shared_types::provider::ProviderSignInState::Opening {
            return Ok(status);
        }
        tokio::time::sleep(Duration::from_millis(READY_RETRY_MILLIS)).await;
        status = poll(status.attempt_id).await?;
    }
    Ok(status)
}

pub async fn poll(attempt_id: String) -> shared_errors::Result<ProviderSignInStatus> {
    exchange(&SessionRequest::Poll { attempt_id }).await
}

pub async fn cancel(attempt_id: String) -> shared_errors::Result<ProviderSignInStatus> {
    exchange(&SessionRequest::Cancel { attempt_id }).await
}

pub async fn verify(attempt_id: String) -> shared_errors::Result<()> {
    gitvane_core::oauth::exchange_session(
        &data_dir::app_data_dir()?,
        &SessionRequest::Verify { attempt_id },
    )
    .await?
    .completed()
}

pub async fn callback() -> shared_errors::Result<()> {
    use std::io::Read;

    let mut url = String::new();
    std::io::stdin()
        .take((providers::oauth::code::MAX_CALLBACK_BYTES + CALLBACK_LINE_END_BYTES) as u64)
        .read_to_string(&mut url)
        .map_err(|_| Error::Validation { reason: CALLBACK_INPUT_INVALID.to_owned() })?;
    if url.ends_with('\n') {
        url.pop();
        if url.ends_with('\r') {
            url.pop();
        }
    }
    gitvane_core::oauth::deliver_oauth_callback_to_session(&data_dir::app_data_dir()?, &url).await
}

pub fn is_service_argument(arguments: &[std::ffi::OsString]) -> bool {
    arguments.len() == 2 && arguments[1] == SERVICE_ARGUMENT
}

pub async fn serve() -> shared_errors::Result<()> {
    let path = socket_path()?;
    let directory = data_dir::app_data_dir()?;
    std::fs::create_dir_all(&directory).map_err(|_| session_unavailable())?;
    let startup_lock = lock_socket(&directory)?;
    match std::fs::symlink_metadata(&path) {
        Ok(_) if listener_is_live(&path).await? => return Ok(()),
        Ok(_) => std::fs::remove_file(&path).map_err(|_| session_unavailable())?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(socket_io(SOCKET_INSPECTION_OPERATION, &path, error)),
    }
    let listener = UnixListener::bind(&path).map_err(|_| session_unavailable())?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SOCKET_PERMISSIONS))
        .map_err(|_| session_unavailable())?;
    let identity = std::fs::metadata(&path)
        .map_err(|error| socket_io(SOCKET_INSPECTION_OPERATION, &path, error))?;
    drop(startup_lock);
    let database = Arc::new(store::open_peer_sql_store(&directory)?);
    let fixture = std::env::var_os(providers::oauth::device::DEVICE_ENDPOINT_ENV).is_some();
    let transport: Arc<dyn HttpTransport> = if fixture {
        Arc::new(ReqwestTransport::oauth_loopback_fixture()?)
    } else {
        Arc::new(ReqwestTransport::new(TransportConfig::default())?)
    };
    let registry = gitvane_core::oauth::sign_in_registry_with_transport(
        transport,
        Arc::new(SystemBrowser),
        Arc::new(AccountSink { database }),
    );
    let idle_seconds = if fixture { FIXTURE_IDLE_SECONDS } else { SERVICE_IDLE_SECONDS };
    loop {
        let accepted =
            tokio::time::timeout(Duration::from_secs(idle_seconds), listener.accept()).await;
        let stream = match accepted {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(_)) | Err(_) => break,
        };
        let registry = Arc::clone(&registry);
        tokio::spawn(async move {
            let _ = handle(stream, registry).await;
        });
    }
    drop(listener);
    let shutdown_lock = lock_socket(&directory)?;
    match std::fs::metadata(&path) {
        Ok(current)
            if current.dev() == identity.dev()
                && current.ino() == identity.ino()
                && !listener_is_live(&path).await? =>
        {
            std::fs::remove_file(path).map_err(|_| session_unavailable())?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(socket_io(SOCKET_INSPECTION_OPERATION, &path, error)),
    }
    drop(shutdown_lock);
    Ok(())
}

async fn handle(
    mut stream: UnixStream,
    registry: Arc<providers::oauth::attempt::SignInRegistry>,
) -> shared_errors::Result<()> {
    let mut body = Vec::new();
    (&mut stream)
        .take(gitvane_core::oauth::SESSION_REQUEST_LIMIT + 1)
        .read_to_end(&mut body)
        .await
        .map_err(|_| session_protocol())?;
    if body.len() as u64 > gitvane_core::oauth::SESSION_REQUEST_LIMIT {
        return Err(session_protocol());
    }
    let request: SessionRequest = serde_json::from_slice(&body).map_err(|_| session_protocol())?;
    let result = match request {
        SessionRequest::Begin { kind, scope_profile } => {
            gitvane_core::oauth::begin_provider_sign_in_impl(
                &registry,
                ProviderSignInRequest { kind, scope_profile },
            )
            .await
            .map(Some)
        }
        SessionRequest::Poll { attempt_id } => {
            gitvane_core::oauth::poll_provider_sign_in_impl(&registry, &attempt_id).await.map(Some)
        }
        SessionRequest::Cancel { attempt_id } => {
            gitvane_core::oauth::cancel_provider_sign_in_impl(&registry, &attempt_id)
                .await
                .map(Some)
        }
        SessionRequest::Verify { attempt_id } => {
            gitvane_core::oauth::open_provider_sign_in_verification_impl(&registry, &attempt_id)
                .await
                .map(|()| None)
        }
        SessionRequest::Callback { url } => {
            gitvane_core::oauth::deliver_oauth_callback(&registry, &url).await.map(|()| None)
        }
    };
    let response = match result {
        Ok(status) => SessionResponse { status, error: None },
        Err(error) => SessionResponse {
            status: None,
            error: Some(gitvane_core::oauth::SessionError::from(error)),
        },
    };
    let body = serde_json::to_vec(&response).map_err(|_| session_protocol())?;
    stream.write_all(&body).await.map_err(|_| session_unavailable())
}
