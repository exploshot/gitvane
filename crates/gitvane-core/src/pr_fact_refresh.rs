use std::collections::HashMap;
use std::sync::Arc;

use providers::contract::time::SystemClock;
use shared_errors::Result;
use shared_types::provider::{ProviderAccount, ProviderRepository};
use shared_types::pull_request_ipc::{PrSyncStatus, PrSyncSummary};

use crate::provider_adapter::{sync_pull_requests_for_adapter_full, Adapter};

pub type FactRefreshEmitter = Arc<dyn Fn(PrFactRefreshEvent) -> Result<()> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrFactRefreshEvent {
    pub provider_account_id: String,
    pub outcome: PrFactRefreshOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PrFactRefreshOutcome {
    Succeeded,
    SyncFailed,
    TargetListingFailed,
}

impl PrFactRefreshOutcome {
    pub fn from_sync_summary(summary: &PrSyncSummary) -> Self {
        match summary {
            PrSyncSummary::Synced { status: PrSyncStatus::Complete, .. } => Self::Succeeded,
            PrSyncSummary::Synced { .. } | PrSyncSummary::Unsupported => Self::SyncFailed,
        }
    }
}

pub trait FactRefreshConnection: Send + Sync + 'static {
    fn account(&self) -> &ProviderAccount;
    fn adapter(&self) -> &Adapter;
}

enum FactRefreshRunState {
    Running,
    RerunRequested,
}

struct QueuedConnection<C> {
    state: FactRefreshRunState,
    connection: Arc<C>,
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
            queued.state = FactRefreshRunState::RerunRequested;
            queued.connection = connection;
            return;
        }
        pending.insert(
            provider_account_id.clone(),
            QueuedConnection { state: FactRefreshRunState::Running, connection },
        );
        let queue = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let connection = {
                    let pending = queue.pending.lock().await;
                    pending.get(&provider_account_id).map(|queued| Arc::clone(&queued.connection))
                };
                let Some(connection) = connection else {
                    if let Err(error) = emit(PrFactRefreshEvent {
                        provider_account_id: provider_account_id.clone(),
                        outcome: PrFactRefreshOutcome::SyncFailed,
                    }) {
                        eprintln!("PR fact refresh queue failure event failed: {error}");
                    }
                    break;
                };
                if let Err(error) = queue.refresh(&provider_account_id, &connection, &emit).await {
                    eprintln!("PR fact refresh event failed: {error}");
                }
                let mut pending = queue.pending.lock().await;
                match pending.remove(&provider_account_id) {
                    Some(QueuedConnection {
                        state: FactRefreshRunState::RerunRequested,
                        connection,
                    }) => {
                        pending.insert(
                            provider_account_id.clone(),
                            QueuedConnection { state: FactRefreshRunState::Running, connection },
                        );
                    }
                    Some(QueuedConnection { state: FactRefreshRunState::Running, .. }) => break,
                    None => {
                        if let Err(error) = emit(PrFactRefreshEvent {
                            provider_account_id: provider_account_id.clone(),
                            outcome: PrFactRefreshOutcome::SyncFailed,
                        }) {
                            eprintln!("PR fact refresh queue failure event failed: {error}");
                        }
                        break;
                    }
                }
            }
        });
    }

    async fn refresh(
        &self,
        provider_account_id: &str,
        connection: &C,
        emit: &FactRefreshEmitter,
    ) -> Result<()> {
        let mut cursor = None;
        loop {
            let page = match self.sql.list_pull_request_cache_targets(cursor).await {
                Ok(page) => page,
                Err(_) => {
                    emit(PrFactRefreshEvent {
                        provider_account_id: provider_account_id.to_owned(),
                        outcome: PrFactRefreshOutcome::TargetListingFailed,
                    })?;
                    return Ok(());
                }
            };
            for target in page.targets {
                if !target.needs_fact_refresh
                    || target.provider_account_id.as_str() != provider_account_id
                {
                    continue;
                }
                let repository = ProviderRepository {
                    connection_id: connection.account().connection_id.clone(),
                    remote_id: target.remote_repository_id,
                    full_path: target.full_path,
                    web_url: connection.account().web_origin.clone(),
                    can_write: false,
                };
                let result = sync_pull_requests_for_adapter_full(
                    &self.sql,
                    connection.adapter(),
                    connection.account(),
                    &repository,
                    &SystemClock,
                )
                .await;
                let outcome = match result {
                    Ok(summary) => PrFactRefreshOutcome::from_sync_summary(&summary),
                    Err(_) => PrFactRefreshOutcome::SyncFailed,
                };
                emit(PrFactRefreshEvent {
                    provider_account_id: provider_account_id.to_owned(),
                    outcome,
                })?;
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(()),
            }
        }
    }
}
