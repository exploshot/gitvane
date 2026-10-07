use std::sync::Arc;

use providers::contract::time::{SystemClock, TokioSleeper};
use providers::oauth::attempt::{BrowserOpener, SignInRegistry, SignInSink};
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
