use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use providers::oauth::attempt::{BrowserOpener, ConnectFuture, SignInCompletion, SignInSink};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccountView, ProviderKind, ProviderScopeProfile, ProviderSignInRequest,
    ProviderSignInStatus,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::data_dir;

const SOCKET_NAME: &str = "oauth-session.sock";
const SOCKET_LOCK_NAME: &str = "oauth-session.lock";
const SERVICE_ARGUMENT: &str = "--oauth-session-service";
const SERVICE_UNAVAILABLE: &str = "provider sign-in session is unavailable";
const SERVICE_PROTOCOL: &str = "provider sign-in session response is invalid";
const DEVICE_FLOW_REQUIRED: &str = "gv sign-in requires a provider device flow";
const SERVICE_REQUEST_LIMIT: u64 = 4096;
const SERVICE_REPLY_LIMIT: u64 = 8192;
const SERVICE_IDLE_SECONDS: u64 = 60 * 15;
const FIXTURE_IDLE_SECONDS: u64 = 60;
const START_RETRIES: usize = 100;
const START_RETRY_MILLIS: u64 = 50;
const READY_RETRIES: usize = 150;
const READY_RETRY_MILLIS: u64 = 100;
const SOCKET_PERMISSIONS: u32 = 0o600;

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Begin { kind: ProviderKind, scope_profile: ProviderScopeProfile },
    Poll { attempt_id: String },
    Cancel { attempt_id: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    status: Option<ProviderSignInStatus>,
    error: Option<String>,
}

struct NoBrowser;

impl BrowserOpener for NoBrowser {
    fn open(&self, _: &str) -> shared_errors::Result<()> {
        Ok(())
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
            gitvane_core::provider_accounts::refuse_oauth_replacement(
                &self.database,
                &prepared.profile,
            )?;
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
            )
            .await?;
            let account = prepared.account;
            let registration = gitvane_core::provider_adapter::account_registration(
                prepared.adapter.scope(),
                &account,
            )?;
            let record = self.database.register_provider_account(registration).await?;
            let view = ProviderAccountView::new(account, record.id.as_str().to_owned());
            guard.complete(view.clone()).await;
            Ok(view)
        })
    }
}

fn session_unavailable() -> Error {
    Error::RemoteTransport { reason: SERVICE_UNAVAILABLE }
}

fn session_protocol() -> Error {
    Error::Validation { reason: SERVICE_PROTOCOL.to_owned() }
}

fn socket_path() -> shared_errors::Result<PathBuf> {
    Ok(data_dir::app_data_dir()?.join(SOCKET_NAME))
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
        Err(error)
            if matches!(error.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) =>
        {
            Ok(false)
        }
        Err(_) => Err(session_unavailable()),
    }
}

async fn exchange(request: &Request) -> shared_errors::Result<ProviderSignInStatus> {
    let mut stream =
        UnixStream::connect(socket_path()?).await.map_err(|_| session_unavailable())?;
    let body = serde_json::to_vec(request).map_err(|_| session_protocol())?;
    stream.write_all(&body).await.map_err(|_| session_unavailable())?;
    stream.shutdown().await.map_err(|_| session_unavailable())?;
    let mut response = Vec::new();
    stream
        .take(SERVICE_REPLY_LIMIT + 1)
        .read_to_end(&mut response)
        .await
        .map_err(|_| session_unavailable())?;
    if response.len() as u64 > SERVICE_REPLY_LIMIT {
        return Err(session_protocol());
    }
    let response: Response = serde_json::from_slice(&response).map_err(|_| session_protocol())?;
    match (response.status, response.error) {
        (Some(status), None) => Ok(status),
        (None, Some(reason)) => Err(Error::Validation { reason }),
        _ => Err(session_protocol()),
    }
}

pub async fn begin(request: ProviderSignInRequest) -> shared_errors::Result<ProviderSignInStatus> {
    if request.kind != ProviderKind::GitHub {
        return Err(Error::Validation { reason: DEVICE_FLOW_REQUIRED.to_owned() });
    }
    let wire = Request::Begin { kind: request.kind, scope_profile: request.scope_profile };
    match exchange(&wire).await {
        Ok(status) => return ready_status(status).await,
        Err(Error::RemoteTransport { .. }) => {}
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
            Err(Error::RemoteTransport { .. }) => {}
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
    exchange(&Request::Poll { attempt_id }).await
}

pub async fn cancel(attempt_id: String) -> shared_errors::Result<ProviderSignInStatus> {
    exchange(&Request::Cancel { attempt_id }).await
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
        Err(_) => return Err(session_unavailable()),
    }
    let listener = UnixListener::bind(&path).map_err(|_| session_unavailable())?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SOCKET_PERMISSIONS))
        .map_err(|_| session_unavailable())?;
    let identity = std::fs::metadata(&path).map_err(|_| session_unavailable())?;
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
        Arc::new(NoBrowser),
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
        Err(_) => return Err(session_unavailable()),
    }
    drop(shutdown_lock);
    Ok(())
}

async fn handle(
    mut stream: UnixStream,
    registry: Arc<providers::oauth::attempt::SignInRegistry>,
) -> shared_errors::Result<()> {
    let mut body = Vec::new();
    stream
        .take(SERVICE_REQUEST_LIMIT + 1)
        .read_to_end(&mut body)
        .await
        .map_err(|_| session_protocol())?;
    if body.len() as u64 > SERVICE_REQUEST_LIMIT {
        return Err(session_protocol());
    }
    let request: Request = serde_json::from_slice(&body).map_err(|_| session_protocol())?;
    let result = match request {
        Request::Begin { kind, scope_profile } => {
            gitvane_core::oauth::begin_provider_sign_in_impl(
                &registry,
                ProviderSignInRequest { kind, scope_profile },
            )
            .await
        }
        Request::Poll { attempt_id } => {
            gitvane_core::oauth::poll_provider_sign_in_impl(&registry, &attempt_id).await
        }
        Request::Cancel { attempt_id } => {
            gitvane_core::oauth::cancel_provider_sign_in_impl(&registry, &attempt_id).await
        }
    };
    let response = match result {
        Ok(status) => Response { status: Some(status), error: None },
        Err(error) => Response { status: None, error: Some(error.to_string()) },
    };
    let body = serde_json::to_vec(&response).map_err(|_| session_protocol())?;
    stream.write_all(&body).await.map_err(|_| session_unavailable())
}
