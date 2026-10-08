use std::sync::Arc;

use gitvane_core::pr_fact_refresh::FactRefreshEmitter;
use providers::oauth::attempt::{
    BrowserExit, BrowserOpener, ConnectFuture, SignInCompletion, SignInRegistry, SignInSink,
};
use shared_errors::Error;
use shared_types::provider::{
    ProviderOAuthAvailability, ProviderSignInRequest, ProviderSignInStatus,
};
use tauri::{AppHandle, State};

use crate::error::IpcError;
use crate::provider_commands::{ProviderService, app_fact_refresh_emitter};

const BROWSER_UNAVAILABLE: &str = "the system browser could not be opened";

pub struct SystemBrowserOpener;

impl BrowserOpener for SystemBrowserOpener {
    fn open(&self, url: &str) -> shared_errors::Result<BrowserExit> {
        tauri_plugin_opener::open_url(url, None::<&str>)
            .map_err(|_| Error::Ipc { detail: BROWSER_UNAVAILABLE.to_owned() })?;
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

pub struct ProviderSignInSink {
    service: Arc<ProviderService>,
    fact_refresh_emitter: FactRefreshEmitter,
}

impl SignInSink for ProviderSignInSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move {
            let account = self.service.connect_oauth(completion).await?;
            self.service
                .enqueue_fact_refresh_for_account(
                    account.provider_account_id.clone(),
                    Arc::clone(&self.fact_refresh_emitter),
                )
                .await;
            Ok(account)
        })
    }
}

pub fn sign_in_registry(
    service: Arc<ProviderService>,
    app: AppHandle,
) -> shared_errors::Result<Arc<SignInRegistry>> {
    gitvane_core::oauth::sign_in_registry(
        Arc::new(SystemBrowserOpener),
        Arc::new(ProviderSignInSink {
            service,
            fact_refresh_emitter: app_fact_refresh_emitter(app),
        }),
    )
}

pub async fn deliver_oauth_callback(
    registry: &Arc<SignInRegistry>,
    directory: &std::path::Path,
    url: &str,
) -> shared_errors::Result<()> {
    gitvane_core::oauth::deliver_oauth_callback_with_session(registry, directory, url).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_oauth_availability() -> Result<ProviderOAuthAvailability, IpcError> {
    Ok(gitvane_core::oauth::get_provider_oauth_availability_impl())
}

#[tauri::command]
#[specta::specta]
pub async fn begin_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    request: ProviderSignInRequest,
) -> Result<ProviderSignInStatus, IpcError> {
    gitvane_core::oauth::begin_provider_sign_in_impl(state.inner(), request)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn poll_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<ProviderSignInStatus, IpcError> {
    gitvane_core::oauth::poll_provider_sign_in_impl(state.inner(), &attempt_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_provider_sign_in(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<ProviderSignInStatus, IpcError> {
    gitvane_core::oauth::cancel_provider_sign_in_impl(state.inner(), &attempt_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn open_provider_sign_in_verification(
    state: State<'_, Arc<SignInRegistry>>,
    attempt_id: String,
) -> Result<(), IpcError> {
    gitvane_core::oauth::open_provider_sign_in_verification_impl(state.inner(), &attempt_id)
        .await
        .map_err(IpcError::from)
}
