use std::sync::Arc;

use gitvane_core::provider_service::{InboxAccountId, ProviderService};
use gitvane_core::pull_request_inbox::{
    PR_INBOX_BUCKETS, list_pull_request_inbox_service_scoped, list_pull_request_inbox_with,
};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    MIN_PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter, PrInboxListRequest,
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
const SECOND_CONNECTION: &str = "second";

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
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store))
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
