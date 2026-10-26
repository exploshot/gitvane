use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use gitvane_core::pr_fact_refresh::FactRefreshEmitter;
pub(crate) use gitvane_core::pr_fact_refresh::{PrFactRefreshEvent, PrFactRefreshOutcome};
use gitvane_core::provider_commands::{
    self as core, ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
};
pub use gitvane_core::provider_service::Connection;
pub(crate) use gitvane_core::provider_service::submit_review_to_provider;
use providers::contract::auth::ApiCredentialStore;
use providers::contract::dto as domain;
use providers::oauth::secret::OAuthCredentialStore;
use providers::transport::HttpTransport;
use shared_errors::{Error, InsightUnavailability};
use shared_types::provider::*;
use shared_types::{CiInsights, CiInsightsUnavailableReason};
use shared_types::{MappedProviderRepository, ResolveRemoteBranchReviewRequest};
use tauri::{AppHandle, Emitter, State};

use crate::error::IpcError;

const BROWSER_REVIEW_OPEN_FAILED: &str = "Could not open the pull request in your browser";
const BROWSER_ISSUE_OPEN_FAILED: &str = "Could not open the issue in your browser";
pub const PR_FACT_REFRESH_EVENT: &str = "pr-facts-refreshed";
pub const PROVIDER_ACCOUNTS_RESTORED_EVENT: &str = "provider-accounts-restored";
const RESTORE_NOT_STARTED: u8 = 0;
const RESTORE_RUNNING: u8 = 1;
const RESTORE_FINISHED: u8 = 2;

pub struct ProviderService {
    inner: gitvane_core::provider_service::ProviderService,
    restore_state: AtomicU8,
}

impl ProviderService {
    pub fn new(database: Arc<store::SqlStore>, sql: Arc<store::SqlStore>) -> Result<Self, Error> {
        Ok(Self {
            inner: gitvane_core::provider_service::ProviderService::new(database, sql)?,
            restore_state: AtomicU8::new(RESTORE_NOT_STARTED),
        })
    }

    pub fn deferred_with_credentials(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
    ) -> Result<Self, Error> {
        Ok(Self {
            inner: gitvane_core::provider_service::ProviderService::deferred_with_credentials(
                database,
                sql,
                credentials,
            )?,
            restore_state: AtomicU8::new(RESTORE_NOT_STARTED),
        })
    }

    pub fn with_credentials(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
    ) -> Result<Self, Error> {
        Ok(Self {
            inner: gitvane_core::provider_service::ProviderService::with_credentials(
                database,
                sql,
                credentials,
            )?,
            restore_state: AtomicU8::new(RESTORE_NOT_STARTED),
        })
    }

    pub fn with_stores(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
        oauth_credentials: Arc<dyn OAuthCredentialStore>,
    ) -> Result<Self, Error> {
        Ok(Self {
            inner: gitvane_core::provider_service::ProviderService::with_stores(
                database,
                sql,
                credentials,
                oauth_credentials,
            )?,
            restore_state: AtomicU8::new(RESTORE_NOT_STARTED),
        })
    }

    fn begin_restore(&self) -> bool {
        self.restore_state
            .compare_exchange(
                RESTORE_NOT_STARTED,
                RESTORE_RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    fn finish_restore(&self, succeeded: bool) {
        let next = if succeeded { RESTORE_FINISHED } else { RESTORE_NOT_STARTED };
        self.restore_state.store(next, Ordering::Release);
    }

    fn allow_retry(&self) {
        let _ = self.restore_state.compare_exchange(
            RESTORE_FINISHED,
            RESTORE_NOT_STARTED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

impl std::ops::Deref for ProviderService {
    type Target = gitvane_core::provider_service::ProviderService;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl ProviderCommandSource for ProviderService {
    fn connection<'a>(
        &'a self,
        id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        ProviderCommandSource::connection(&self.inner, id)
    }

    fn registered_account_id<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ProviderFuture<'a, store::RecordId> {
        ProviderCommandSource::registered_account_id(&self.inner, connection_id)
    }

    fn cached_repository_path(
        &self,
        account_id: store::RecordId,
        remote_id: String,
    ) -> ProviderFuture<'_, String> {
        ProviderCommandSource::cached_repository_path(&self.inner, account_id, remote_id)
    }

    fn require_registered_account<'a>(
        &'a self,
        connection_id: &'a str,
        account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        ProviderCommandSource::require_registered_account(&self.inner, connection_id, account_id)
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        number: u64,
        expected_head: String,
        verdict: domain::ReviewVerdict,
        body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        ProviderCommandSource::submit_review(
            &self.inner,
            repository,
            number,
            expected_head,
            verdict,
            body,
        )
    }
}
pub(crate) fn app_fact_refresh_emitter(app: AppHandle) -> FactRefreshEmitter {
    Arc::new(move |event| {
        app.emit(PR_FACT_REFRESH_EVENT, event)
            .map_err(|_| invalid("PR fact refresh event could not be emitted"))
    })
}

#[tauri::command]
#[specta::specta]
pub async fn connect_provider(
    state: State<'_, Arc<ProviderService>>,
    app: AppHandle,
    request: ProviderConnectRequest,
) -> Result<ProviderAccountView, IpcError> {
    let transport =
        gitvane_core::provider_accounts::connect_transport(&request).map_err(IpcError::from)?;
    connect_provider_with_transport(
        state.inner(),
        request,
        transport,
        app_fact_refresh_emitter(app),
    )
    .await
    .map_err(IpcError::from)
}

async fn connect_provider_with_transport(
    service: &Arc<ProviderService>,
    request: ProviderConnectRequest,
    transport: Arc<dyn HttpTransport>,
    emit: FactRefreshEmitter,
) -> Result<ProviderAccountView, Error> {
    let account = service.connect_with_transport(request, transport).await?;
    service.enqueue_fact_refresh_for_account(account.provider_account_id.clone(), emit).await;
    Ok(account)
}

#[tauri::command]
#[specta::specta]
pub fn retry_credential_store(state: State<'_, Arc<ProviderService>>) -> Result<(), IpcError> {
    gitvane_core::provider_accounts::retry_credential_store().map_err(IpcError::from)?;
    state.allow_retry();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_accounts(
    state: State<'_, Arc<ProviderService>>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
    credentials: State<'_, Arc<dyn crate::ipc::dispatch::RepositoryCredentials>>,
    service: State<'_, Arc<crate::review_repository::ReviewRepositoryService>>,
    queue: State<'_, Arc<workspace_runtime::review_precompute::ReviewPrecomputeQueue>>,
) -> Result<ProviderAccountListing, IpcError> {
    let listing = state.cached_accounts().await.map_err(IpcError::from)?;
    if state.begin_restore() {
        let provider = Arc::clone(state.inner());
        let store = Arc::clone(store.inner());
        let credentials = Arc::clone(credentials.inner());
        let service = Arc::clone(service.inner());
        let queue = Arc::clone(queue.inner());
        tokio::spawn(async move {
            let succeeded = match provider.restore().await {
                Ok(accounts) => {
                    let emit = app_fact_refresh_emitter(app.clone());
                    for account in &accounts.accounts {
                        provider
                            .enqueue_fact_refresh_for_account(
                                account.provider_account_id.clone(),
                                Arc::clone(&emit),
                            )
                            .await;
                    }
                    let reconciliation_provider = Arc::clone(&provider);
                    provider
                        .enqueue_review_reconciliation(async move {
                            if let Err(error) =
                                crate::pull_request_commands::reconcile_cached_review_precomputes(
                                    &accounts,
                                    store,
                                    &queue,
                                    reconciliation_provider,
                                    credentials,
                                    service,
                                )
                                .await
                            {
                                eprintln!(
                                    "cached review precompute reconciliation failed: {error}"
                                );
                            }
                        })
                        .await;
                    true
                }
                Err(error) => {
                    eprintln!("provider restoration failed: {error}");
                    false
                }
            };
            provider.finish_restore(succeeded);
            if succeeded {
                if let Err(error) = app.emit(PROVIDER_ACCOUNTS_RESTORED_EVENT, ()) {
                    eprintln!("provider restoration event failed: {error}");
                }
            }
        });
    }
    Ok(listing)
}

#[tauri::command]
#[specta::specta]
pub async fn disconnect_provider(
    state: State<'_, Arc<ProviderService>>,
    queue: State<'_, Arc<workspace_runtime::review_precompute::ReviewPrecomputeQueue>>,
    gate: State<'_, Arc<crate::pull_request_inbox_commands::PullRequestInboxGate>>,
    connection_id: String,
) -> Result<(), IpcError> {
    if let Some(account_id) = state.connected_account_id(&connection_id).await {
        queue.cancel_account(&account_id).map_err(IpcError::from)?;
    }
    let disconnected = state.disconnect(&connection_id).await;
    if state.connected_account_id(&connection_id).await.is_none() {
        gate.retire_account(&connection_id).await;
    }
    disconnected.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn map_provider_repository(
    state: State<'_, Arc<ProviderService>>,
    sql: State<'_, Arc<store::SqlStore>>,
    connection_id: String,
    full_path: String,
    expected_remote_id: Option<String>,
) -> Result<ProviderRepository, IpcError> {
    core::map_provider_repository_and_cache_impl(
        &**state,
        &sql,
        connection_id,
        full_path,
        expected_remote_id,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn map_linked_provider_repository(
    state: State<'_, Arc<ProviderService>>,
    sql: State<'_, Arc<store::SqlStore>>,
    connection_id: String,
    provider_account_id: String,
    full_path: String,
    linked_remote_id: Option<String>,
) -> Result<MappedProviderRepository, IpcError> {
    core::map_linked_provider_repository_impl(
        &**state,
        &sql,
        core::LinkedRepositoryRequest {
            connection_id,
            provider_account_id,
            full_path,
            linked_remote_id,
        },
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_issues(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    cursor: Option<String>,
    issue_state: ProviderIssueState,
) -> Result<ProviderIssuePage, IpcError> {
    core::list_provider_issues_impl(&**state, repository, cursor, issue_state)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_issue(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderIssue, IpcError> {
    core::get_provider_issue_impl(&**state, repository, number).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_reference(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
    merge_request: bool,
) -> Result<ProviderReferenceOutcome, IpcError> {
    core::get_provider_reference_impl(&**state, repository, number, merge_request)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn open_provider_issue_in_browser(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<(), IpcError> {
    let url = core::provider_issue_browser_url_impl(&**state, repository, number)
        .await
        .map_err(IpcError::from)?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_ISSUE_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn open_change_request_in_browser(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
    remote_id: String,
    number: u64,
) -> Result<(), IpcError> {
    open_change_request_in_browser_impl(&state, connection_id, remote_id, number).await
}

async fn open_change_request_in_browser_impl(
    state: &ProviderService,
    connection_id: String,
    remote_id: String,
    number: u64,
) -> Result<(), IpcError> {
    let url = core::change_request_browser_url_impl(state, connection_id, remote_id, number)
        .await
        .map_err(IpcError::from)?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_REVIEW_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn check_start_pull_request(
    request: ResolveRemoteBranchReviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<(), IpcError> {
    crate::repository_provider_link_commands::start_pull_request_url_impl(
        store.inner(),
        &provider,
        request,
    )
    .await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn start_pull_request_in_browser(
    request: ResolveRemoteBranchReviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<(), IpcError> {
    let url = crate::repository_provider_link_commands::start_pull_request_url_impl(
        store.inner(),
        &provider,
        request,
    )
    .await?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_REVIEW_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_review(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewDetail, IpcError> {
    core::get_provider_review_impl(&**state, repository, number).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_ci_insights(
    state: State<'_, Arc<ProviderService>>,
    cache: State<'_, Arc<store::StoreHandle>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<CiInsights, IpcError> {
    ci_insights_result(
        gitvane_core::ci_insights::collect(&state, cache.inner().as_ref(), repository, number)
            .await,
    )
}

pub fn ci_insights_result(result: Result<CiInsights, Error>) -> Result<CiInsights, IpcError> {
    match result {
        Ok(report) => Ok(report),
        Err(error) => {
            let reason = match InsightUnavailability::from_error(&error) {
                Some(InsightUnavailability::Repository) => {
                    CiInsightsUnavailableReason::RepositoryUnavailable
                }
                Some(InsightUnavailability::RemoteSession) => {
                    CiInsightsUnavailableReason::RemoteSession
                }
                None => return Err(error.into()),
            };
            Ok(CiInsights::Unavailable { reason })
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn load_provider_review_page(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
    expected_head: String,
    section: ProviderReviewSection,
    cursor: String,
) -> Result<ProviderReviewPage, IpcError> {
    core::load_provider_review_page_impl(
        &**state,
        repository,
        number,
        expected_head,
        section,
        cursor,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn submit_provider_review(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderReviewSubmit,
) -> Result<ProviderReviewReceipt, IpcError> {
    core::submit_provider_review_impl(&**state, request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_job_log(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderJobLogRequest,
) -> Result<ProviderJobLog, IpcError> {
    core::get_provider_job_log_impl(&**state, request).await.map_err(IpcError::from)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

#[cfg(test)]
#[path = "../tests/unit/provider_durability.rs"]
mod durability_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_fact_refresh.rs"]
mod fact_refresh_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_oauth_sessions.rs"]
mod oauth_session_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_startup.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_validator_seeding.rs"]
mod validator_seeding_tests;

#[cfg(test)]
#[path = "../tests/unit/review_draft_commands.rs"]
mod review_draft_command_tests;

#[cfg(test)]
#[path = "../tests/unit/remote_branch_review.rs"]
mod remote_branch_review_tests;
