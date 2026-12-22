use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use providers::contract::time::{Clock, SystemClock};
use providers::transport::headers::MAX_POLL_INTERVAL_SECONDS;
use providers::transport::run_background_pass;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderAccount, ProviderRepository};
use shared_types::pull_request_ipc::{PrSyncStatus, PrSyncSummary};

use crate::provider_adapter::{
    Adapter, CONFLICT_DETAIL_RETRY_SECONDS, sync_pull_requests_for_adapter_with_progress,
};

const INVALID_RETRY_TIME: &str = "conflict retry deadline is not representable";
pub const TARGET_LISTING_RETRY_SECONDS: u64 = 30;
const INITIAL_SYNC_FAILURE_RETRY_SECONDS: u64 = 60;
const MAX_SYNC_FAILURE_RETRY_SECONDS: u64 = 900;
pub const MAX_FAILURE_REASON_CHARS: usize = 200;
const REDACTED_REASON_CHARACTER: char = '?';

fn bounded_reason(text: &str) -> String {
    text.chars()
        .take(MAX_FAILURE_REASON_CHARS)
        .map(|character| if character.is_control() { REDACTED_REASON_CHARACTER } else { character })
        .collect()
}

pub fn validation_reason(error: &Error) -> Option<String> {
    match error {
        Error::Dispatch { source, .. } => validation_reason(source),
        Error::ProviderReconnectRequired { .. } => {
            Some(bounded_reason(shared_errors::PROVIDER_RECONNECT_REASON))
        }
        Error::Provider { detail, .. }
        | Error::FeedbackDeliveryUncertain { detail }
        | Error::RateLimited { detail, .. } => Some(bounded_reason(detail)),
        error => error.validation_reason().map(bounded_reason),
    }
}

pub type FactRefreshEmitter = Arc<dyn Fn(PrFactRefreshEvent) -> Result<()> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrFactRefreshEvent {
    pub provider_account_id: String,
    pub outcome: PrFactRefreshOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PrFactRefreshOutcome {
    Succeeded { skipped: usize, repository: Option<String> },
    SyncFailed { error_code: Option<String>, reason: Option<String>, repository: Option<String> },
    TargetListingFailed,
}

pub(crate) fn read_only_repository(
    account: &ProviderAccount,
    remote_id: String,
    full_path: String,
) -> ProviderRepository {
    ProviderRepository {
        connection_id: account.connection_id.clone(),
        remote_id,
        web_url: format!("{}/{}", account.web_origin.trim_end_matches('/'), full_path),
        full_path,
        can_write: false,
    }
}

impl PrFactRefreshOutcome {
    pub fn from_sync_summary(summary: &PrSyncSummary) -> Self {
        match summary {
            PrSyncSummary::Synced { status: PrSyncStatus::Complete, skipped, .. } => {
                Self::Succeeded { skipped: *skipped, repository: None }
            }
            PrSyncSummary::Synced { .. } | PrSyncSummary::Unsupported => {
                Self::SyncFailed { error_code: None, reason: None, repository: None }
            }
        }
    }

    pub fn with_repository(self, repository: String) -> Self {
        match self {
            Self::SyncFailed { error_code, reason, .. } => {
                Self::SyncFailed { error_code, reason, repository: Some(repository) }
            }
            Self::Succeeded { skipped, .. } => {
                Self::Succeeded { skipped, repository: Some(repository) }
            }
            Self::TargetListingFailed => self,
        }
    }
}

pub trait FactRefreshConnection: Send + Sync + 'static {
    fn account(&self) -> &ProviderAccount;
    fn adapter(&self) -> &Adapter;
}

#[derive(Clone, Copy)]
enum FactRefreshRunState {
    Running,
    RerunRequested,
    Cancelled,
}

#[derive(Clone, Copy)]
enum FactRefreshResult {
    Completed { should_backoff: bool, sync_failed: bool },
    TargetListingFailed,
    Cancelled,
}

struct RefreshCancellation {
    cancelled: AtomicBool,
    wake: tokio::sync::Notify,
}

impl RefreshCancellation {
    fn new() -> Self {
        Self { cancelled: AtomicBool::new(false), wake: tokio::sync::Notify::new() }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    async fn cancelled(&self) {
        while !self.is_cancelled() {
            self.wake.notified().await;
        }
    }
}

struct QueuedConnection<C> {
    state: FactRefreshRunState,
    connection: Arc<C>,
    wake: Arc<tokio::sync::Notify>,
    cancellation: Arc<RefreshCancellation>,
}

pub struct FactRefreshQueue<C: FactRefreshConnection> {
    sql: Arc<store::SqlStore>,
    pending: tokio::sync::Mutex<HashMap<String, QueuedConnection<C>>>,
}

impl<C: FactRefreshConnection> FactRefreshQueue<C> {
    pub fn new(sql: Arc<store::SqlStore>) -> Self {
        Self { sql, pending: tokio::sync::Mutex::new(HashMap::new()) }
    }

    pub async fn enqueue(
        self: &Arc<Self>,
        provider_account_id: String,
        connection: Arc<C>,
        emit: FactRefreshEmitter,
    ) {
        let mut pending = self.pending.lock().await;
        if let Some(queued) = pending.get_mut(&provider_account_id) {
            if matches!(queued.state, FactRefreshRunState::Cancelled) {
                queued.cancellation = Arc::new(RefreshCancellation::new());
            }
            queued.state = FactRefreshRunState::RerunRequested;
            queued.connection = connection;
            queued.wake.notify_one();
            return;
        }
        pending.insert(
            provider_account_id.clone(),
            QueuedConnection {
                state: FactRefreshRunState::Running,
                connection,
                wake: Arc::new(tokio::sync::Notify::new()),
                cancellation: Arc::new(RefreshCancellation::new()),
            },
        );
        let queue = Arc::clone(self);
        tokio::spawn(async move {
            let mut failure_backoff: Option<u64> = None;
            loop {
                let connection = {
                    let mut pending = queue.pending.lock().await;
                    if pending.get(&provider_account_id).is_some_and(|queued| {
                        matches!(queued.state, FactRefreshRunState::Cancelled)
                    }) {
                        pending.remove(&provider_account_id);
                    }
                    pending.get(&provider_account_id).map(|queued| {
                        (Arc::clone(&queued.connection), Arc::clone(&queued.cancellation))
                    })
                };
                let Some((connection, cancellation)) = connection else {
                    break;
                };
                let refresh =
                    queue.refresh(&provider_account_id, &connection, &emit, &cancellation);
                let refresh_result = match run_background_pass(refresh).await {
                    Ok(result) => result,
                    Err(error) => {
                        eprintln!("PR fact refresh event failed: {error}");
                        let mut pending = queue.pending.lock().await;
                        match pending.get_mut(&provider_account_id) {
                            Some(queued)
                                if matches!(queued.state, FactRefreshRunState::RerunRequested) =>
                            {
                                queued.state = FactRefreshRunState::Running;
                                queued.wake = Arc::new(tokio::sync::Notify::new());
                                continue;
                            }
                            _ => {
                                pending.remove(&provider_account_id);
                                break;
                            }
                        }
                    }
                };
                if cancellation.is_cancelled()
                    || matches!(refresh_result, FactRefreshResult::Cancelled)
                {
                    let mut pending = queue.pending.lock().await;
                    match pending.get_mut(&provider_account_id) {
                        Some(queued)
                            if matches!(queued.state, FactRefreshRunState::RerunRequested) =>
                        {
                            queued.state = FactRefreshRunState::Running;
                            queued.wake = Arc::new(tokio::sync::Notify::new());
                            continue;
                        }
                        _ => {
                            pending.remove(&provider_account_id);
                            break;
                        }
                    }
                }
                failure_backoff = match refresh_result {
                    FactRefreshResult::Completed { sync_failed: true, .. } => {
                        Some(match failure_backoff {
                            Some(previous) => previous
                                .saturating_add(previous)
                                .min(MAX_SYNC_FAILURE_RETRY_SECONDS),
                            None => INITIAL_SYNC_FAILURE_RETRY_SECONDS,
                        })
                    }
                    _ => None,
                };
                let retry_delay = match queue
                    .retry_delay(&provider_account_id, refresh_result, failure_backoff)
                    .await
                {
                    Ok(delay) => delay,
                    Err(error) => {
                        eprintln!("PR fact refresh retry deadline failed: {error}");
                        if let Err(error) = emit(PrFactRefreshEvent {
                            provider_account_id: provider_account_id.clone(),
                            outcome: PrFactRefreshOutcome::TargetListingFailed,
                        }) {
                            eprintln!("PR fact refresh event failed: {error}");
                        }
                        let mut pending = queue.pending.lock().await;
                        if let Some(queued) = pending.get_mut(&provider_account_id)
                            && matches!(queued.state, FactRefreshRunState::RerunRequested)
                        {
                            queued.state = FactRefreshRunState::Running;
                            queued.wake = Arc::new(tokio::sync::Notify::new());
                            continue;
                        }
                        pending.remove(&provider_account_id);
                        break;
                    }
                };
                let mut pending = queue.pending.lock().await;
                if pending
                    .get(&provider_account_id)
                    .is_some_and(|queued| matches!(queued.state, FactRefreshRunState::Cancelled))
                {
                    pending.remove(&provider_account_id);
                    break;
                }
                let wake = match pending.get_mut(&provider_account_id) {
                    Some(queued) if matches!(queued.state, FactRefreshRunState::RerunRequested) => {
                        queued.state = FactRefreshRunState::Running;
                        queued.wake = Arc::new(tokio::sync::Notify::new());
                        continue;
                    }
                    Some(queued) => Arc::clone(&queued.wake),
                    None => break,
                };
                match retry_delay {
                    Some(delay) => {
                        drop(pending);
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {}
                            () = wake.notified() => {}
                        }
                        let mut pending = queue.pending.lock().await;
                        if pending.get(&provider_account_id).is_some_and(|queued| {
                            matches!(queued.state, FactRefreshRunState::Cancelled)
                        }) {
                            pending.remove(&provider_account_id);
                            break;
                        }
                        match pending.get_mut(&provider_account_id) {
                            Some(queued) => {
                                queued.state = FactRefreshRunState::Running;
                                queued.wake = Arc::new(tokio::sync::Notify::new());
                            }
                            None => break,
                        }
                    }
                    None => {
                        pending.remove(&provider_account_id);
                        break;
                    }
                }
            }
        });
    }

    pub async fn cancel(&self, provider_account_id: &str) {
        if let Some(queued) = self.pending.lock().await.get_mut(provider_account_id) {
            queued.state = FactRefreshRunState::Cancelled;
            queued.cancellation.cancel();
            queued.wake.notify_one();
        }
    }

    async fn retry_delay(
        &self,
        provider_account_id: &str,
        refresh_result: FactRefreshResult,
        failure_backoff: Option<u64>,
    ) -> Result<Option<Duration>> {
        if matches!(refresh_result, FactRefreshResult::TargetListingFailed) {
            return Ok(Some(Duration::from_secs(TARGET_LISTING_RETRY_SECONDS)));
        }
        let conflict_delay = self.conflict_retry_delay(provider_account_id, refresh_result).await?;
        let failure_delay = failure_backoff.map(Duration::from_secs);
        Ok(match (conflict_delay, failure_delay) {
            (Some(conflict), Some(failure)) if !conflict.is_zero() => Some(conflict.min(failure)),
            (_, Some(failure)) => Some(failure),
            (conflict, None) => conflict,
        })
    }

    async fn conflict_retry_delay(
        &self,
        provider_account_id: &str,
        refresh_result: FactRefreshResult,
    ) -> Result<Option<Duration>> {
        let account_id = store::RecordId::parse(provider_account_id)?;
        let deadline = self.sql.next_conflict_retry_after(account_id).await?;
        let Some(deadline) = deadline else { return Ok(None) };
        let now = SystemClock.unix_seconds()?;
        let seconds = if deadline > now {
            deadline
                .checked_sub(now)
                .ok_or_else(|| Error::Validation { reason: INVALID_RETRY_TIME.to_owned() })?
        } else if matches!(
            refresh_result,
            FactRefreshResult::Completed { should_backoff: true, .. }
        ) {
            CONFLICT_DETAIL_RETRY_SECONDS
        } else {
            return Ok(Some(Duration::ZERO));
        };
        let seconds = u64::try_from(seconds)
            .map_err(|_| Error::Validation { reason: INVALID_RETRY_TIME.to_owned() })?;
        Ok(Some(Duration::from_secs(seconds.min(MAX_POLL_INTERVAL_SECONDS))))
    }

    async fn refresh(
        &self,
        provider_account_id: &str,
        connection: &C,
        emit: &FactRefreshEmitter,
        cancellation: &RefreshCancellation,
    ) -> Result<FactRefreshResult> {
        let mut cursor = None;
        let mut should_backoff = false;
        let mut sync_failed = false;
        loop {
            if cancellation.is_cancelled() {
                return Ok(FactRefreshResult::Cancelled);
            }
            let page = match self.sql.list_pull_request_cache_targets(cursor).await {
                Ok(page) => page,
                Err(error) => {
                    if cancellation.is_cancelled() {
                        return Ok(FactRefreshResult::Cancelled);
                    }
                    eprintln!("PR fact refresh target listing failed: {error}");
                    emit(PrFactRefreshEvent {
                        provider_account_id: provider_account_id.to_owned(),
                        outcome: PrFactRefreshOutcome::TargetListingFailed,
                    })?;
                    return Ok(FactRefreshResult::TargetListingFailed);
                }
            };
            if cancellation.is_cancelled() {
                return Ok(FactRefreshResult::Cancelled);
            }
            for target in page.targets {
                if cancellation.is_cancelled() {
                    return Ok(FactRefreshResult::Cancelled);
                }
                if !target.needs_fact_refresh
                    || target.provider_account_id.as_str() != provider_account_id
                {
                    continue;
                }
                should_backoff = true;
                let repository = read_only_repository(
                    connection.account(),
                    target.remote_repository_id,
                    target.full_path,
                );
                let sync = sync_pull_requests_for_adapter_with_progress(
                    &self.sql,
                    connection.adapter(),
                    connection.account(),
                    &repository,
                    &SystemClock,
                    None,
                    true,
                );
                let result = tokio::select! {
                    _ = cancellation.cancelled() => return Ok(FactRefreshResult::Cancelled),
                    result = sync => result,
                };
                if cancellation.is_cancelled() {
                    return Ok(FactRefreshResult::Cancelled);
                }
                let outcome = match result {
                    Ok(summary) => PrFactRefreshOutcome::from_sync_summary(&summary),
                    Err(error) => PrFactRefreshOutcome::SyncFailed {
                        error_code: Some(error.code().to_owned()),
                        reason: validation_reason(&error),
                        repository: None,
                    },
                }
                .with_repository(repository.full_path);
                sync_failed |= matches!(outcome, PrFactRefreshOutcome::SyncFailed { .. });
                emit(PrFactRefreshEvent {
                    provider_account_id: provider_account_id.to_owned(),
                    outcome,
                })?;
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(FactRefreshResult::Completed { should_backoff, sync_failed }),
            }
        }
    }
}
