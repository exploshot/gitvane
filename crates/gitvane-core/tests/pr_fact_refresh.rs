use std::sync::Arc;
use std::time::Duration;

use gitvane_core::pr_fact_refresh::{
    FactRefreshConnection, FactRefreshEmitter, FactRefreshQueue, PrFactRefreshOutcome,
};
use gitvane_core::provider_adapter::Adapter;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, HttpResponse, HttpTransport, ResponseFuture};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind as SharedProviderKind,
};
use shared_types::pull_request_ipc::{PrSyncStatus, PrSyncSummary};

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

struct UnusedTransport;

impl HttpTransport for UnusedTransport {
    fn send(&self, _: reqwest::Request) -> ResponseFuture<'_> {
        Box::pin(async {
            Ok(HttpResponse {
                status: reqwest::StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: Vec::new(),
            })
        })
    }
}

struct RefreshConnection {
    account: ProviderAccount,
    adapter: Adapter,
}

impl FactRefreshConnection for RefreshConnection {
    fn account(&self) -> &ProviderAccount {
        &self.account
    }

    fn adapter(&self) -> &Adapter {
        &self.adapter
    }
}

fn connection() -> RefreshConnection {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    RefreshConnection {
        account: ProviderAccount {
            connection_id: scope.id().to_string(),
            kind: SharedProviderKind::GitLab,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_string(),
            login: "viewer".to_string(),
            api_origin: "https://gitlab.com/api/v4".to_string(),
            web_origin: "https://gitlab.com".to_string(),
            server_version: None,
        },
        adapter: Adapter::for_kind(
            ProviderKind::GitLab,
            ApiClient::new(credential, Arc::new(UnusedTransport)).unwrap(),
        )
        .unwrap(),
    }
}

#[test]
fn incomplete_or_unsupported_sync_is_not_reported_as_a_successful_fact_refresh() {
    let summary = |status| PrSyncSummary::Synced {
        pages_walked: 1,
        status,
        provider_account_id: "account".to_owned(),
        team_membership: shared_types::PrTeamMembershipStatus::Refreshed { teams: 0 },
    };
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&summary(PrSyncStatus::Complete)),
        PrFactRefreshOutcome::Succeeded
    );
    for status in [PrSyncStatus::Partial, PrSyncStatus::Failed] {
        assert_eq!(
            PrFactRefreshOutcome::from_sync_summary(&summary(status)),
            PrFactRefreshOutcome::SyncFailed
        );
    }
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&PrSyncSummary::Unsupported),
        PrFactRefreshOutcome::SyncFailed
    );
}

#[tokio::test]
async fn shared_queue_reports_target_listing_failure_without_a_tauri_service() {
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    let database = rusqlite::Connection::open(directory.path().join("state.sqlite3")).unwrap();
    database.execute("DROP TABLE provider_repository", []).unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_string() })
    });

    queue.enqueue("account".to_string(), Arc::new(connection()), emit).await;

    let event = tokio::time::timeout(EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    assert_eq!(event.provider_account_id, "account");
    assert_eq!(event.outcome, PrFactRefreshOutcome::TargetListingFailed);
}
