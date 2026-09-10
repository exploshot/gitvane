use std::sync::Arc;

use providers::contract::time::{SystemClock, TokioSleeper};
use providers::oauth::attempt::{
    BrowserOpener, ConnectFuture, SignInCompletion, SignInRegistry, SignInSink,
};
use providers::oauth::config::{availability, domain_kind};
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::Error;
use shared_types::provider::{
    ProviderOAuthAvailability, ProviderSignInRequest, ProviderSignInStatus,
};
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::ProviderService;

const BROWSER_UNAVAILABLE: &str = "the system browser could not be opened";

pub struct SystemBrowserOpener;

impl BrowserOpener for SystemBrowserOpener {
    fn open(&self, url: &str) -> shared_errors::Result<()> {
        tauri_plugin_opener::open_url(url, None::<&str>)
            .map_err(|_| Error::Ipc { detail: BROWSER_UNAVAILABLE.to_owned() })
    }
}

pub struct ProviderSignInSink {
    service: Arc<ProviderService>,
}

impl SignInSink for ProviderSignInSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move { self.service.connect_oauth(completion).await })
    }
}

pub fn sign_in_registry(
    service: Arc<ProviderService>,
) -> shared_errors::Result<Arc<SignInRegistry>> {
    let transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default())?);
    Ok(Arc::new(SignInRegistry::new(
        transport,
        Arc::new(SystemBrowserOpener),
        Arc::new(TokioSleeper),
        Arc::new(SystemClock),
        Arc::new(ProviderSignInSink { service }),
    )))
}

pub async fn deliver_oauth_callback(
    registry: &Arc<SignInRegistry>,
    url: &str,
) -> shared_errors::Result<()> {
    registry.deliver_callback(url).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_oauth_availability() -> Result<ProviderOAuthAvailability, IpcError> {
    Ok(availability())
}

#[tauri::command]
#[specta::specta]
pub async fn begin_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    request: ProviderSignInRequest,
) -> Result<ProviderSignInStatus, IpcError> {
    state
        .inner()
        .begin(domain_kind(request.kind), request.scope_profile)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn poll_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<ProviderSignInStatus, IpcError> {
    state.status(&attempt_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<ProviderSignInStatus, IpcError> {
    state.cancel(&attempt_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn open_provider_sign_in_verification(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<(), IpcError> {
    state.reopen_verification(&attempt_id).await.map_err(IpcError::from)
}
