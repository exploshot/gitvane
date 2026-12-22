use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::provider::{ProviderKind, ProviderScopeProfile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use providers::contract::time::{SystemClock, TokioSleeper};
use providers::oauth::attempt::{BrowserExit, BrowserOpener, SignInRegistry, SignInSink};
use providers::oauth::config::availability;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_types::provider::{
    ProviderOAuthAvailability, ProviderSignInRequest, ProviderSignInStatus,
};

pub fn sign_in_registry(
    browser: Arc<dyn BrowserOpener>,
    sink: Arc<dyn SignInSink>,
) -> shared_errors::Result<Arc<SignInRegistry>> {
    let transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default())?);
    Ok(sign_in_registry_with_transport(transport, browser, sink))
}

pub fn sign_in_registry_with_transport(
    transport: Arc<dyn HttpTransport>,
    browser: Arc<dyn BrowserOpener>,
    sink: Arc<dyn SignInSink>,
) -> Arc<SignInRegistry> {
    Arc::new(SignInRegistry::new(
        transport,
        browser,
        Arc::new(TokioSleeper),
        Arc::new(SystemClock),
        sink,
    ))
}

pub async fn deliver_oauth_callback(
    registry: &Arc<SignInRegistry>,
    url: &str,
) -> shared_errors::Result<()> {
    registry.deliver_callback(url).await
}

pub async fn deliver_oauth_callback_with_session(
    registry: &Arc<SignInRegistry>,
    directory: &Path,
    url: &str,
) -> shared_errors::Result<()> {
    match registry.deliver_callback(url).await {
        Ok(()) => Ok(()),
        Err(Error::Validation { reason })
            if reason == providers::oauth::attempt::UNMATCHED_CALLBACK =>
        {
            deliver_oauth_callback_to_session(directory, url).await
        }
        Err(error) => Err(error),
    }
}

pub fn get_provider_oauth_availability_impl() -> ProviderOAuthAvailability {
    availability()
}

pub async fn begin_provider_sign_in_impl(
    registry: &Arc<SignInRegistry>,
    request: ProviderSignInRequest,
) -> shared_errors::Result<ProviderSignInStatus> {
    registry.begin(request.kind, request.scope_profile).await
}

pub async fn poll_provider_sign_in_impl(
    registry: &SignInRegistry,
    attempt_id: &str,
) -> shared_errors::Result<ProviderSignInStatus> {
    registry.status(attempt_id).await
}

pub async fn cancel_provider_sign_in_impl(
    registry: &SignInRegistry,
    attempt_id: &str,
) -> shared_errors::Result<ProviderSignInStatus> {
    registry.cancel(attempt_id).await
}

pub async fn open_provider_sign_in_verification_impl(
    registry: &SignInRegistry,
    attempt_id: &str,
) -> shared_errors::Result<()> {
    registry.reopen_verification(attempt_id).await
}

const BROWSER_UNAVAILABLE: &str = "the system browser could not be opened";
#[cfg(target_os = "macos")]
const BROWSER_COMMAND: &str = "open";
#[cfg(target_os = "linux")]
const BROWSER_COMMAND: &str = "xdg-open";

pub const SESSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
pub const SESSION_SOCKET_NAME: &str = "oauth-session.sock";
pub const SESSION_REQUEST_LIMIT: u64 = 4096;
pub const SESSION_REPLY_LIMIT: u64 = 8192;

const SESSION_FAILURE: &str = "provider sign-in session request failed";
const SESSION_REJECTED: &str = "provider sign-in session request was rejected";
const SESSION_PROVIDER: &str = "oauth";
const SESSION_PROTOCOL: &str = "provider sign-in session response is invalid";
const SESSION_REQUEST_TOO_LARGE: &str = "provider sign-in session request is too large";

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionRequest {
    Begin { kind: ProviderKind, scope_profile: ProviderScopeProfile },
    Poll { attempt_id: String },
    WaitReady { attempt_id: String },
    Cancel { attempt_id: String },
    Verify { attempt_id: String },
    Callback { url: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionResponse {
    pub status: Option<ProviderSignInStatus>,
    pub error: Option<SessionError>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionError {
    Validation {},
    Provider {},
    Unavailable {},
    Startup { reason: shared_errors::OAuthSessionStartFailure },
    Other {},
}

impl From<Error> for SessionError {
    fn from(error: Error) -> Self {
        match error {
            Error::Validation { .. } => Self::Validation {},
            Error::Provider { .. } => Self::Provider {},
            Error::OAuthSessionUnavailable => Self::Unavailable {},
            Error::OAuthSessionStart { reason } => Self::Startup { reason },
            _ => Self::Other {},
        }
    }
}

impl SessionError {
    fn into_error(self) -> Error {
        match self {
            Self::Validation {} => Error::Validation { reason: SESSION_REJECTED.to_owned() },
            Self::Provider {} => Error::Provider {
                provider: SESSION_PROVIDER.to_owned(),
                detail: SESSION_FAILURE.to_owned(),
            },
            Self::Unavailable {} => session_unavailable(),
            Self::Startup { reason } => Error::OAuthSessionStart { reason },
            Self::Other {} => Error::Ipc { detail: SESSION_FAILURE.to_owned() },
        }
    }
}

impl SessionResponse {
    pub fn status(self) -> shared_errors::Result<ProviderSignInStatus> {
        match (self.status, self.error) {
            (Some(status), None) => Ok(status),
            (None, Some(error)) => Err(error.into_error()),
            _ => Err(session_protocol()),
        }
    }

    pub fn completed(self) -> shared_errors::Result<()> {
        match (self.status, self.error) {
            (None, None) => Ok(()),
            (None, Some(error)) => Err(error.into_error()),
            _ => Err(session_protocol()),
        }
    }
}

pub fn session_unavailable() -> Error {
    Error::OAuthSessionUnavailable
}

pub fn session_protocol() -> Error {
    Error::Validation { reason: SESSION_PROTOCOL.to_owned() }
}

pub async fn exchange_session(
    directory: &Path,
    request: &SessionRequest,
) -> shared_errors::Result<SessionResponse> {
    tokio::time::timeout(SESSION_TIMEOUT, async {
        let mut stream = UnixStream::connect(directory.join(SESSION_SOCKET_NAME))
            .await
            .map_err(|_| session_unavailable())?;
        let body = serde_json::to_vec(request).map_err(|_| session_protocol())?;
        if body.len() as u64 > SESSION_REQUEST_LIMIT {
            return Err(Error::Validation { reason: SESSION_REQUEST_TOO_LARGE.to_owned() });
        }
        stream.write_all(&body).await.map_err(|_| session_unavailable())?;
        stream.shutdown().await.map_err(|_| session_unavailable())?;
        let mut response = Vec::new();
        stream
            .take(SESSION_REPLY_LIMIT + 1)
            .read_to_end(&mut response)
            .await
            .map_err(|_| session_unavailable())?;
        if response.len() as u64 > SESSION_REPLY_LIMIT {
            return Err(session_protocol());
        }
        serde_json::from_slice(&response).map_err(|_| session_protocol())
    })
    .await
    .map_err(|_| session_unavailable())?
}

pub async fn deliver_oauth_callback_to_session(
    directory: &Path,
    url: &str,
) -> shared_errors::Result<()> {
    providers::oauth::code::parse_callback(url)?;
    exchange_session(directory, &SessionRequest::Callback { url: url.to_owned() })
        .await?
        .completed()
}

fn browser_unavailable() -> Error {
    Error::Ipc { detail: BROWSER_UNAVAILABLE.to_owned() }
}

fn reap_browser(mut child: std::process::Child) -> Result<BrowserExit, Error> {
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

pub struct SystemBrowser;

impl BrowserOpener for SystemBrowser {
    fn open(&self, url: &str) -> Result<BrowserExit, Error> {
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
