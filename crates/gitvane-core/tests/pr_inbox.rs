use providers::transport::SpendCaller;
use shared_types::pr_query::PrQueryState;
use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{DashboardPullRequestNotice, status_notice};
use gitvane_core::provider_service::ProviderService;
use gitvane_core::pull_request_inbox::{
    ConnectionInboxSource, InboxAccount, InboxAccountId, PullRequestInboxGate,
    list_pull_request_inbox_service_scoped, poll_pull_request_inbox_with,
};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    MIN_PR_INBOX_LIST_LIMIT, PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket,
    PrInboxFilter, PrInboxListRequest, PrInboxStaleReason,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, SqlStore, StoredDeployment,
    StoredProviderKind, open_app_sql_store,
};

const STORE_DIRECTORY: &str = "app";
const PROVIDER_HOST: &str = "github.com";
const PROVIDER_ORIGIN: &str = "https://github.com:443";
const FIRST_REMOTE_ACCOUNT: &str = "inbox-first";
const SECOND_REMOTE_ACCOUNT: &str = "inbox-second";
const FIRST_CREDENTIAL: &str = "keychain:github.com/inbox-first";
const SECOND_CREDENTIAL: &str = "keychain:github.com/inbox-second";
const FIRST_CONNECTION: &str = "first";
const WAIT_NOW_SECONDS: i64 = 1_700_000_000;
const LONG_RESET_OFFSET_SECONDS: i64 = 1_800;

async fn register_account(
    store: &SqlStore,
    remote_account_id: &str,
    credential_reference: &str,
) -> RecordId {
    let id = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse(PROVIDER_HOST).expect("host"),
            origin: PROVIDER_ORIGIN.to_owned(),
            remote_account_id: remote_account_id.to_owned(),
            credential_reference: CredentialReference::parse(credential_reference)
                .expect("credential reference"),
            login: None,
        })
        .await
        .expect("account persisted");
    id
}

fn request() -> PrInboxListRequest {
    PrInboxListRequest {
        bucket: PrInboxBucket::Authored,
        filter: PrInboxFilter { query: None, include_drafts: true },
        offset: 0,
        limit: MIN_PR_INBOX_LIST_LIMIT,
        provider_account_id: None,
        connection_id: None,
        state: PrQueryState::Open,
    }
}

#[tokio::test]
async fn scoped_service_rejects_account_outside_connected_set() {
    let directory = tempfile::tempdir().expect("store directory");
    let store =
        Arc::new(open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store"));
    let first = register_account(&store, FIRST_REMOTE_ACCOUNT, FIRST_CREDENTIAL).await;
    let _second = register_account(&store, SECOND_REMOTE_ACCOUNT, SECOND_CREDENTIAL).await;
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("deferred provider service");

    let result = list_pull_request_inbox_service_scoped(
        &provider,
        &store,
        Some(first.as_str()),
        request(),
        &SystemClock,
    )
    .await;

    assert!(matches!(result, Err(Error::Validation { .. })));
}

struct PollClock;

impl Clock for PollClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        Ok(WAIT_NOW_SECONDS)
    }
}

struct InboxSink;

impl gitvane_core::pull_request_inbox::PrInboxChangeSink for InboxSink {
    fn inbox_changed(
        &self,
        _: shared_types::pull_request_inbox::PrInboxChangedEvent,
    ) -> shared_errors::Result<()> {
        panic!("a rate limited account must not announce inbox changes")
    }
}

// A rate-limited GraphQL inbox page must not raise a warning,
// and the next attempt must land at or after the provider's reset time.
#[tokio::test]
async fn rate_limited_inbox_page_is_quiet_and_waits_for_the_reset() {
    let reset_at = WAIT_NOW_SECONDS + LONG_RESET_OFFSET_SECONDS;
    let status = PrInboxAccountStatus {
        connection_id: FIRST_CONNECTION.to_owned(),
        provider_account_id: Some(format!("{FIRST_CONNECTION}-record")),
        bucket: Some(PrInboxBucket::Authored),
        state: PrInboxAccountState::Failed {
            reason: PrInboxStaleReason::RateLimited { reset_at: Some(reset_at) },
        },
        last_complete_at: None,
        failed_at: None,
        team_membership: None,
    };

    let notice = status_notice(PrInboxBucket::Authored, &status)
        .expect("a rate-limited account status carries a notice");

    assert_eq!(notice, DashboardPullRequestNotice::RateLimited { reset_at: Some(reset_at) });
    assert!(
        notice.is_informational(),
        "a rate-limited inbox page must be quiet, never a warning message"
    );

    let directory = tempfile::tempdir().expect("store directory");
    let store = open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("store");
    let account_id = register_account(&store, FIRST_REMOTE_ACCOUNT, FIRST_CREDENTIAL).await;
    let outcome = poll_pull_request_inbox_with(
        &store,
        &PullRequestInboxGate::default(),
        &[InboxAccount::<ConnectionInboxSource> {
            id: InboxAccountId {
                connection_id: FIRST_CONNECTION.to_owned(),
                provider_account_id: account_id,
            },
            source: Err(Error::RateLimited {
                provider: PROVIDER_HOST.to_owned(),
                kind: shared_errors::RateLimitKind::Primary,
                detail: "provider rate limit".to_owned(),
                reset_at: Some(reset_at),
            }),
        }],
        &InboxSink,
        &PollClock,
        true,
    )
    .await
    .expect("rate limited poll");

    assert!(
        WAIT_NOW_SECONDS + i64::from(outcome.next_poll_after_seconds) >= reset_at,
        "next attempt must land at or after the provider reset"
    );
}

struct QuietSink;

impl gitvane_core::pull_request_inbox::PrInboxChangeSink for QuietSink {
    fn inbox_changed(
        &self,
        _: shared_types::pull_request_inbox::PrInboxChangedEvent,
    ) -> shared_errors::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn an_unreadable_pull_request_list_keeps_its_cause() {
    const CAUSE: &str = "the stored cursor has an older format";
    let directory = tempfile::tempdir().expect("store directory");
    let store = open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("store");
    let account_id = register_account(&store, FIRST_REMOTE_ACCOUNT, FIRST_CREDENTIAL).await;
    poll_pull_request_inbox_with(
        &store,
        &PullRequestInboxGate::default(),
        &[InboxAccount::<ConnectionInboxSource> {
            id: InboxAccountId {
                connection_id: FIRST_CONNECTION.to_owned(),
                provider_account_id: account_id.clone(),
            },
            source: Err(Error::Validation { reason: CAUSE.to_owned() }),
        }],
        &QuietSink,
        &PollClock,
        true,
    )
    .await
    .expect("poll");

    let listing = store
        .list_pull_request_inbox(
            vec![account_id],
            PrInboxBucket::Authored.into(),
            PrQueryState::Open,
            request().filter,
            MIN_PR_INBOX_LIST_LIMIT,
        )
        .await
        .expect("listing");
    let failure = listing.states.iter().find_map(|state| state.failure.as_ref());
    assert!(
        matches!(failure, Some(store::PullRequestSyncFailure::Provider(cause))
            if cause.message().contains(CAUSE)),
        "{failure:?}"
    );
}
