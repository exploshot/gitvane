use store::{
    PROVIDER_ACCOUNT_LIST_LIMIT, PROVIDER_ACCOUNT_TABLE, ProviderAccountRegistration, RecordId,
};

use crate::sql_support::{open_store, provider_account, scratch};

const OVERFLOW_ROWS: usize = 1;
const UPSERT_OPERATION: &str = "provider_account_upsert";
const ACCOUNT_LIMIT_DETAIL: &str = "provider account count exceeds configured limit";

fn account_at(index: usize) -> store::ProviderAccountRecord {
    let mut account = provider_account();
    account.id = RecordId::generate().expect("account record id");
    account.remote_account_id = format!("account-{index}");
    account
}

fn registration_of(account: store::ProviderAccountRecord) -> ProviderAccountRegistration {
    ProviderAccountRegistration {
        provider_kind: account.provider_kind,
        deployment: account.deployment,
        host: account.host,
        origin: account.origin,
        remote_account_id: account.remote_account_id,
        credential_reference: account.credential_reference,
        login: account.login,
    }
}

#[tokio::test]
async fn provider_account_upsert_enforces_limit_and_allows_updates_at_capacity() {
    let directory = scratch();
    let store = open_store(directory.path());
    let limit = usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit");

    for index in 0..limit {
        store.upsert_provider_account(account_at(index)).await.expect("account below limit");
    }

    let accounts = store.list_provider_accounts().await.expect("accounts at limit");
    assert_eq!(accounts.len(), limit, "the insertion limit must be populated");
    let existing = accounts.first().expect("the account set is populated").clone();
    store.upsert_provider_account(existing).await.expect("updating an account at capacity");

    let overflow = account_at(limit + OVERFLOW_ROWS);
    assert!(
        store.upsert_provider_account(overflow).await.is_err(),
        "a distinct account beyond the limit must fail"
    );
    assert_eq!(store.list_provider_accounts().await.expect("accounts remain bounded").len(), limit);
}

#[tokio::test]
async fn provider_account_registration_enforces_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    let limit = usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit");

    for index in 0..limit {
        store
            .register_provider_account(registration_of(account_at(index)))
            .await
            .expect("account registration below limit");
    }

    let error = store
        .register_provider_account(registration_of(account_at(limit)))
        .await
        .expect_err("account registration beyond limit must fail");
    assert!(matches!(
        error,
        shared_errors::Error::Store {
            operation: UPSERT_OPERATION,
            table,
            detail,
        } if table == PROVIDER_ACCOUNT_TABLE && detail == ACCOUNT_LIMIT_DETAIL
    ));

    let accounts = store.list_provider_accounts().await.expect("accounts remain bounded");
    assert_eq!(accounts.len(), limit, "the account set remains populated at capacity");
}
