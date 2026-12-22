use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderScopeProfile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use providers::contract::time::{SystemClock, TokioSleeper};
use providers::oauth::attempt::{self, BrowserExit, BrowserOpener, SignInRegistry, SignInSink};
pub use providers::oauth::config::availability as get_provider_oauth_availability_impl;
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_types::provider::ProviderSignInErrorCode;
use shared_types::provider::ProviderSignInStatus;

pub struct SystemBrowser;

impl BrowserOpener for SystemBrowser {
    fn open(&self, url: &str) -> Result<BrowserExit> {
        let url = url.to_owned();
        Ok(Box::pin(async move {
            tokio::task::spawn_blocking(move || crate::browser::open(&url))
                .await
                .map_err(|error| Error::Ipc { detail: error.to_string() })?
        }))
    }
}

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

pub async fn deliver_oauth_callback_with_session(
    registry: &Arc<SignInRegistry>,
    directory: &Path,
    url: &str,
) -> shared_errors::Result<()> {
    match registry.deliver_callback(url).await {
        Ok(()) => Ok(()),
        Err(Error::OAuthCallbackUnmatched) => {
            deliver_oauth_callback_to_session(directory, url).await
        }
        Err(error) => Err(error),
    }
}

use providers::oauth::attempt::MESSAGE_BROWSER as BROWSER_UNAVAILABLE;
const SESSION_REPLY_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);
pub const SESSION_TIMEOUT: std::time::Duration =
    providers::oauth::attempt::READY_TIMEOUT.saturating_add(SESSION_REPLY_BUDGET);
pub const SESSION_SOCKET_NAME: &str = "oauth-session-v2.sock";
pub const SESSION_REQUEST_LIMIT: u64 = 4096;
pub const SESSION_REPLY_LIMIT: u64 = 8192;

const SESSION_PROTOCOL: &str = "provider sign-in session response is invalid";
const SESSION_REQUEST_TOO_LARGE: &str = "provider sign-in session request is too large";

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionRequest {
    Begin { kind: ProviderKind, scope_profile: ProviderScopeProfile },
    Poll { attempt_id: String },
    Cancel { attempt_id: String },
    Verify { attempt_id: String },
    Callback { url: String },
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionResponse(pub std::result::Result<Option<ProviderSignInStatus>, SessionError>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionValidationReason {
    InvalidAttempt,
    UnknownAttempt,
    NotDeviceCode,
    Finished,
    NoVerification,
    RejectedCallback,
    Cancelled,
}

impl SessionValidationReason {
    const MESSAGES: [(Self, &'static str); 7] = [
        (Self::InvalidAttempt, attempt::INVALID_ATTEMPT_ID),
        (Self::UnknownAttempt, attempt::UNKNOWN_ATTEMPT),
        (Self::NotDeviceCode, attempt::ATTEMPT_NOT_DEVICE_CODE),
        (Self::Finished, attempt::ATTEMPT_ALREADY_TERMINAL),
        (Self::NoVerification, attempt::ATTEMPT_NO_VERIFICATION_URL),
        (Self::RejectedCallback, providers::oauth::code::REJECTED_CALLBACK),
        (Self::Cancelled, attempt::MESSAGE_CANCELLED),
    ];
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionError {
    Validation { reason: SessionValidationReason },
    Provider { provider: ProviderKind, code: ProviderSignInErrorCode },
    Unavailable {},
    CallbackUnmatched {},
    Startup { reason: shared_errors::OAuthSessionStartFailure },
    Browser {},
    Other {},
}

impl From<Error> for SessionError {
    fn from(error: Error) -> Self {
        match error {
            Error::Validation { reason } => {
                match SessionValidationReason::MESSAGES
                    .iter()
                    .find(|(_, message)| *message == reason)
                {
                    Some((reason, _)) => Self::Validation { reason: *reason },
                    None => Self::Other {},
                }
            }
            Error::Provider { provider, detail }
                if detail == attempt::failure_message(ProviderSignInErrorCode::AttemptLimit) =>
            {
                match [ProviderKind::GitHub, ProviderKind::GitLab]
                    .into_iter()
                    .find(|kind| kind.label() == provider)
                {
                    Some(provider) => {
                        Self::Provider { provider, code: ProviderSignInErrorCode::AttemptLimit }
                    }
                    None => Self::Other {},
                }
            }
            Error::Ipc { detail } if detail == BROWSER_UNAVAILABLE => Self::Browser {},
            Error::OAuthSessionUnavailable => Self::Unavailable {},
            Error::OAuthCallbackUnmatched => Self::CallbackUnmatched {},
            Error::OAuthSessionStart { reason } => Self::Startup { reason },
            _ => Self::Other {},
        }
    }
}

impl SessionError {
    fn into_error(self) -> Error {
        match self {
            Self::Validation { reason } => {
                match SessionValidationReason::MESSAGES.iter().find(|(code, _)| *code == reason) {
                    Some((_, message)) => Error::Validation { reason: (*message).to_owned() },
                    None => session_protocol(),
                }
            }
            Self::Provider { provider, code } => Error::Provider {
                provider: provider.label().to_owned(),
                detail: attempt::failure_message(code).to_owned(),
            },
            Self::Unavailable {} => session_unavailable(),
            Self::CallbackUnmatched {} => Error::OAuthCallbackUnmatched,
            Self::Startup { reason } => Error::OAuthSessionStart { reason },
            Self::Browser {} => Error::Ipc { detail: BROWSER_UNAVAILABLE.to_owned() },
            Self::Other {} => Error::Ipc {
                detail: attempt::failure_message(ProviderSignInErrorCode::Unknown).to_owned(),
            },
        }
    }
}

impl SessionResponse {
    pub fn status(self) -> shared_errors::Result<ProviderSignInStatus> {
        self.0.map_err(SessionError::into_error)?.ok_or_else(session_protocol)
    }

    pub fn completed(self) -> shared_errors::Result<()> {
        match self.0.map_err(SessionError::into_error)? {
            None => Ok(()),
            Some(_) => Err(session_protocol()),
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
