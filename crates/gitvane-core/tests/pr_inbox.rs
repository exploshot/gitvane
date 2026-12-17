use providers::transport::SpendCaller;
use shared_types::pr_query::PrQueryState;
use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{DashboardPullRequestNotice, status_notice};
use gitvane_core::provider_service::{InboxAccountId, ProviderService};
use gitvane_core::pull_request_inbox::{
    MAX_PR_INBOX_RATE_LIMIT_WAIT_SECONDS, PR_INBOX_BUCKETS, list_pull_request_inbox_service_scoped,
    list_pull_request_inbox_with, rate_limit_wait_seconds,
};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    MIN_PR_INBOX_LIST_LIMIT, PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket,
    PrInboxFilter, PrInboxListRequest, PrInboxStaleReason,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, PullRequestInboxBucket,
    PullRequestInboxState, PullRequestInboxStatus, PullRequestSyncFailure, RecordId, SqlStore,
    StoredDeployment, StoredProviderKind, open_app_sql_store,
};

const STORE_DIRECTORY: &str = "app";
const PROVIDER_HOST: &str = "github.com";
const PROVIDER_ORIGIN: &str = "https://github.com:443";
const FIRST_REMOTE_ACCOUNT: &str = "inbox-first";
const SECOND_REMOTE_ACCOUNT: &str = "inbox-second";
const FIRST_CREDENTIAL: &str = "keychain:github.com/inbox-first";
const SECOND_CREDENTIAL: &str = "keychain:github.com/inbox-second";
const FIRST_CONNECTION: &str = "first";
const SECOND_CONNECTION: &str = "second";
const WAIT_NOW_SECONDS: i64 = 1_700_000_000;
const SHORT_RESET_OFFSET_SECONDS: i64 = 90;
const LONG_RESET_OFFSET_SECONDS: i64 = 1_800;
const BEYOND_CAP_OFFSET_SECONDS: i64 = MAX_PR_INBOX_RATE_LIMIT_WAIT_SECONDS * 4;
const PAST_RESET_OFFSET_SECONDS: i64 = 600;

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
        limit: MIN_PR_INBOX_LIST_LIMIT,
        provider_account_id: None,
        connection_id: None,
        state: PrQueryState::Open,
    }
}

#[tokio::test]
async fn list_queries_only_requested_account_states() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store");
    let first = register_account(&store, FIRST_REMOTE_ACCOUNT, FIRST_CREDENTIAL).await;
    let second = register_account(&store, SECOND_REMOTE_ACCOUNT, SECOND_CREDENTIAL).await;
    assert_ne!(first, second);
    let first_account = InboxAccountId {
        connection_id: FIRST_CONNECTION.to_owned(),
        provider_account_id: first.clone(),
    };
    let second_account = InboxAccountId {
        connection_id: SECOND_CONNECTION.to_owned(),
        provider_account_id: second.clone(),
    };

    let first_page =
        list_pull_request_inbox_with(&store, &[first_account], &[], request(), &SystemClock)
            .await
            .expect("first account listing");
    let second_page =
        list_pull_request_inbox_with(&store, &[second_account], &[], request(), &SystemClock)
            .await
            .expect("second account listing");

    assert_eq!(first_page.accounts.len(), PR_INBOX_BUCKETS.len());
    assert_eq!(second_page.accounts.len(), PR_INBOX_BUCKETS.len());
    assert!(!first_page.accounts.is_empty(), "first account population");
    assert!(!second_page.accounts.is_empty(), "second account population");
    assert!(first_page.accounts.iter().all(|status| {
        status.connection_id == FIRST_CONNECTION
            && status.provider_account_id.as_deref() == Some(first.as_str())
    }));
    assert!(second_page.accounts.iter().all(|status| {
        status.connection_id == SECOND_CONNECTION
            && status.provider_account_id.as_deref() == Some(second.as_str())
    }));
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

fn inbox_state(
    bucket: PullRequestInboxBucket,
    status: PullRequestInboxStatus,
    failure: Option<PullRequestSyncFailure>,
) -> PullRequestInboxState {
    PullRequestInboxState {
        provider_account_id: RecordId::generate().expect("account id"),
        bucket,
        sweep_generation: 1,
        status,
        failure,
        last_attempt_at: WAIT_NOW_SECONDS,
        last_complete_at: None,
    }
}

fn rate_limited_state(
    bucket: PullRequestInboxBucket,
    reset_at: Option<i64>,
) -> PullRequestInboxState {
    inbox_state(
        bucket,
        PullRequestInboxStatus::Failed,
        Some(PullRequestSyncFailure::RateLimited { reset_at }),
    )
}

fn expected_wait(offset_seconds: i64) -> u32 {
    u32::try_from(offset_seconds).expect("wait fits u32")
}

#[test]
fn rate_limit_wait_runs_until_the_provider_reset() {
    let states = [rate_limited_state(
        PullRequestInboxBucket::Authored,
        Some(WAIT_NOW_SECONDS + LONG_RESET_OFFSET_SECONDS),
    )];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), 1);
    assert_eq!(wait, expected_wait(LONG_RESET_OFFSET_SECONDS));
}

#[test]
fn rate_limit_wait_takes_the_latest_reset_across_buckets() {
    let states = [
        rate_limited_state(
            PullRequestInboxBucket::Authored,
            Some(WAIT_NOW_SECONDS + SHORT_RESET_OFFSET_SECONDS),
        ),
        rate_limited_state(
            PullRequestInboxBucket::ReviewRequested,
            Some(WAIT_NOW_SECONDS + LONG_RESET_OFFSET_SECONDS),
        ),
    ];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), PR_INBOX_BUCKETS.len());
    assert_eq!(wait, expected_wait(LONG_RESET_OFFSET_SECONDS));
}

#[test]
fn rate_limit_wait_is_capped_at_the_maximum() {
    let states = [rate_limited_state(
        PullRequestInboxBucket::Authored,
        Some(WAIT_NOW_SECONDS + BEYOND_CAP_OFFSET_SECONDS),
    )];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), 1);
    assert_eq!(i64::from(wait), MAX_PR_INBOX_RATE_LIMIT_WAIT_SECONDS);
}

#[test]
fn rate_limit_wait_is_zero_for_a_reset_in_the_past() {
    let states = [rate_limited_state(
        PullRequestInboxBucket::Authored,
        Some(WAIT_NOW_SECONDS - PAST_RESET_OFFSET_SECONDS),
    )];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), 1);
    assert_eq!(wait, 0);
}

#[test]
fn rate_limit_wait_is_zero_without_a_reset_time() {
    let states = [rate_limited_state(PullRequestInboxBucket::Authored, None)];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), 1);
    assert_eq!(wait, 0);
}

#[test]
fn rate_limit_wait_ignores_states_that_are_not_rate_limited_failures() {
    let states = [
        inbox_state(PullRequestInboxBucket::Authored, PullRequestInboxStatus::Complete, None),
        inbox_state(
            PullRequestInboxBucket::ReviewRequested,
            PullRequestInboxStatus::Failed,
            Some(PullRequestSyncFailure::Offline),
        ),
    ];

    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert_eq!(states.len(), PR_INBOX_BUCKETS.len());
    assert_eq!(wait, 0);
}

#[test]
fn rate_limit_wait_is_zero_without_any_state() {
    assert_eq!(rate_limit_wait_seconds(&[], WAIT_NOW_SECONDS).expect("wait"), 0);
}

// see NGG-4175: a rate-limited GraphQL inbox page must not raise a warning,
// and the next attempt must land at or after the provider's reset time.
#[test]
fn rate_limited_inbox_page_is_quiet_and_waits_for_the_reset() {
    let reset_at = WAIT_NOW_SECONDS + LONG_RESET_OFFSET_SECONDS;
    let status = PrInboxAccountStatus {
        connection_id: FIRST_CONNECTION.to_owned(),
        provider_account_id: Some(format!("{FIRST_CONNECTION}-record")),
        bucket: Some(PrInboxBucket::Authored),
        state: PrInboxAccountState::Failed {
            reason: PrInboxStaleReason::RateLimited { reset_at: Some(reset_at) },
        },
        last_complete_at: None,
        team_membership: None,
    };

    let notice = status_notice(PrInboxBucket::Authored, &status)
        .expect("a rate-limited account status carries a notice");

    assert_eq!(notice, DashboardPullRequestNotice::RateLimited { reset_at: Some(reset_at) });
    assert!(
        notice.is_informational(),
        "a rate-limited inbox page must be quiet, never a warning message"
    );

    let states = [rate_limited_state(PullRequestInboxBucket::Authored, Some(reset_at))];
    let wait = rate_limit_wait_seconds(&states, WAIT_NOW_SECONDS).expect("wait");

    assert!(
        WAIT_NOW_SECONDS + i64::from(wait) >= reset_at,
        "next attempt must land at or after the provider reset"
    );
}
