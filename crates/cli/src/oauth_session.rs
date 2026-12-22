use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::oauth::{
    SessionRequest, SessionResponse, SystemBrowser, session_protocol, session_unavailable,
};
use providers::oauth::attempt::{ConnectFuture, SignInCompletion, SignInSink};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpTransport, ReqwestTransport, SpendCaller, TransportConfig};
use rustix::fs::{FlockOperation, flock};
use shared_errors::{Error, OAuthSessionStartFailure};
use shared_types::provider::{ProviderAccountView, ProviderSignInRequest, ProviderSignInStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::data_dir;

const SOCKET_LOCK_NAME: &str = "oauth-session.lock";
const SERVICE_ARGUMENT: &str = "--oauth-session-service";
const CALLBACK_INPUT_INVALID: &str = "provider callback input is invalid";
const CALLBACK_LINE_END_BYTES: usize = 2;
const SERVICE_IDLE_SECONDS: u64 = 60 * 15;
const FIXTURE_IDLE_SECONDS: u64 = 60;
const FIRST_PRIVATE_FD: i32 = 3;
const SOCKET_PERMISSIONS: u32 = 0o600;
const SOCKET_CONNECT_OPERATION: &str = "oauth_socket_connect";
const SOCKET_INSPECTION_OPERATION: &str = "oauth_socket_inspection";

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
                completion,
                transport,
                &sessions,
                SpendCaller::Cli,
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

fn lock_socket(directory: &std::path::Path) -> shared_errors::Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(SOCKET_PERMISSIONS)
        .open(directory.join(SOCKET_LOCK_NAME))
        .map_err(|_| startup_failure(OAuthSessionStartFailure::Lock))?;
    flock(&lock, FlockOperation::LockExclusive)
        .map_err(|_| startup_failure(OAuthSessionStartFailure::Lock))?;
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

fn startup_failure(reason: OAuthSessionStartFailure) -> Error {
    Error::OAuthSessionStart { reason }
}

fn socket_io(operation: &'static str, path: &std::path::Path, error: std::io::Error) -> Error {
    Error::Repo { operation, path: Some(path.to_path_buf()), detail: error.to_string() }
}

async fn exchange(request: &SessionRequest) -> shared_errors::Result<ProviderSignInStatus> {
    gitvane_core::oauth::exchange_session(&data_dir::app_data_dir()?, request).await?.status()
}

pub fn startup_channel() -> shared_errors::Result<Option<std::fs::File>> {
    if !is_service_argument(&std::env::args_os().collect::<Vec<_>>()) {
        return Ok(None);
    }
    let channel = rustix::io::fcntl_dupfd_cloexec(std::io::stdout(), FIRST_PRIVATE_FD)
        .map_err(|_| session_unavailable())?;
    let null = std::fs::File::options()
        .write(true)
        .open("/dev/null")
        .map_err(|_| session_unavailable())?;
    rustix::stdio::dup2_stdout(null).map_err(|_| session_unavailable())?;
    Ok(Some(channel.into()))
}

pub fn signal_startup(
    channel: &mut Option<std::fs::File>,
    result: shared_errors::Result<()>,
) -> shared_errors::Result<()> {
    use std::io::Write;
    if let Some(mut channel) = channel.take() {
        let error = result.err().map(|error| match error {
            Error::OAuthSessionStart { reason } => {
                gitvane_core::oauth::SessionError::Startup { reason }
            }
            _ => gitvane_core::oauth::SessionError::Startup {
                reason: OAuthSessionStartFailure::Initialization,
            },
        });
        let response = SessionResponse { status: None, error };
        channel
            .write_all(&serde_json::to_vec(&response).map_err(|_| session_protocol())?)
            .map_err(|_| session_unavailable())?;
    }
    Ok(())
}

pub async fn begin(request: ProviderSignInRequest) -> shared_errors::Result<ProviderSignInStatus> {
    let mut service = None;
    let result = tokio::time::timeout(gitvane_core::oauth::SESSION_TIMEOUT, async {
        let wire =
            SessionRequest::Begin { kind: request.kind, scope_profile: request.scope_profile };
        let status = match exchange(&wire).await {
            Ok(status) => status,
            Err(Error::OAuthSessionUnavailable) => {
                let executable = std::env::current_exe().map_err(|_| session_unavailable())?;
                service = Some(
                    tokio::process::Command::new(executable)
                        .arg(SERVICE_ARGUMENT)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .map_err(|_| session_unavailable())?,
                );
                let child = service.as_mut().ok_or_else(session_unavailable)?;
                let mut body = Vec::new();
                child
                    .stdout
                    .take()
                    .ok_or_else(session_unavailable)?
                    .take(gitvane_core::oauth::SESSION_REPLY_LIMIT + 1)
                    .read_to_end(&mut body)
                    .await
                    .map_err(|_| session_unavailable())?;
                let response: SessionResponse =
                    serde_json::from_slice(&body).map_err(|_| session_protocol())?;
                response.completed()?;
                exchange(&wire).await?
            }
            Err(error) => return Err(error),
        };
        if status.state == shared_types::provider::ProviderSignInState::Opening {
            exchange(&SessionRequest::WaitReady { attempt_id: status.attempt_id }).await
        } else {
            Ok(status)
        }
    })
    .await
    .map_err(|_| session_unavailable())
    .and_then(std::convert::identity);
    if result.is_err()
        && let Some(child) = service.as_mut()
        && child.try_wait().map_err(|_| session_unavailable())?.is_none()
    {
        child.start_kill().map_err(|_| session_unavailable())?;
    }
    result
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

pub async fn serve(channel: &mut Option<std::fs::File>) -> shared_errors::Result<()> {
    let directory = data_dir::app_data_dir()
        .map_err(|_| startup_failure(OAuthSessionStartFailure::Directory))?;
    let path = directory.join(gitvane_core::oauth::SESSION_SOCKET_NAME);
    std::fs::create_dir_all(&directory)
        .map_err(|_| startup_failure(OAuthSessionStartFailure::Directory))?;
    let startup_lock = lock_socket(&directory)?;
    match std::fs::symlink_metadata(&path) {
        Ok(_) if listener_is_live(&path).await? => return signal_startup(channel, Ok(())),
        Ok(_) => std::fs::remove_file(&path)
            .map_err(|_| startup_failure(OAuthSessionStartFailure::Socket))?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(socket_io(SOCKET_INSPECTION_OPERATION, &path, error)),
    }
    let listener =
        UnixListener::bind(&path).map_err(|_| startup_failure(OAuthSessionStartFailure::Socket))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SOCKET_PERMISSIONS))
        .map_err(|_| startup_failure(OAuthSessionStartFailure::Socket))?;
    let identity = std::fs::metadata(&path)
        .map_err(|error| socket_io(SOCKET_INSPECTION_OPERATION, &path, error))?;
    let database = Arc::new(
        store::open_peer_sql_store(&directory)
            .map_err(|_| startup_failure(OAuthSessionStartFailure::Database))?,
    );
    let fixture = std::env::var_os(providers::oauth::device::DEVICE_ENDPOINT_ENV).is_some();
    let transport = if fixture {
        ReqwestTransport::oauth_loopback_fixture()
    } else {
        ReqwestTransport::new(TransportConfig::default())
    }
    .map_err(|_| startup_failure(OAuthSessionStartFailure::Transport))?;
    let registry = gitvane_core::oauth::sign_in_registry_with_transport(
        Arc::new(transport),
        Arc::new(SystemBrowser),
        Arc::new(AccountSink { database }),
    );
    drop(startup_lock);
    signal_startup(channel, Ok(()))?;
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
        SessionRequest::WaitReady { attempt_id } => {
            registry.wait_until_ready(&attempt_id).await.map(Some)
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
