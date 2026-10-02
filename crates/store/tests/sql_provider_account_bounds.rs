use diesel::prelude::*;
use store::{PROVIDER_ACCOUNT_LIST_LIMIT, RecordId, open_migrated, sql_database_path};

use crate::sql_support::{open_in, provider_account, scratch};

const OVERFLOW_ROWS: usize = 1;
const LEGACY_MULTIPLIER: usize = 2;

fn account_at(index: usize) -> store::ProviderAccountRecord {
    let mut account = provider_account();
    account.id = RecordId::generate().expect("account record id");
    account.remote_account_id = format!("account-{index}");
    account
}

#[test]
fn provider_account_upsert_enforces_limit_and_allows_updates_at_capacity() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let limit = usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit");

    for index in 0..limit {
        store::upsert_provider_account(&mut connection, &account_at(index))
            .expect("account below limit");
    }

    let accounts = store::list_provider_accounts(&mut connection).expect("accounts at limit");
    assert_eq!(accounts.len(), limit, "the insertion limit must be populated");
    let existing = accounts.first().expect("the account set is populated");
    store::upsert_provider_account(&mut connection, existing)
        .expect("updating an account at capacity");

    let overflow = account_at(limit + OVERFLOW_ROWS);
    assert!(
        store::upsert_provider_account(&mut connection, &overflow).is_err(),
        "a distinct account beyond the limit must fail"
    );
    assert_eq!(
        store::list_provider_accounts(&mut connection).expect("accounts remain bounded").len(),
        limit
    );
}

#[test]
fn opening_legacy_provider_accounts_scans_beyond_the_current_limit() {
    use store::sql_schema::provider_account::dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let row_count =
        usize::try_from(PROVIDER_ACCOUNT_LIST_LIMIT).expect("account limit") * LEGACY_MULTIPLIER;

    connection
        .transaction::<(), diesel::result::Error, _>(|connection| {
            for index in 0..row_count {
                let account = account_at(index);
                diesel::insert_into(dsl::provider_account)
                    .values((
                        dsl::id.eq(account.id),
                        dsl::provider_kind.eq(account.provider_kind),
                        dsl::deployment.eq(account.deployment),
                        dsl::host.eq(account.host),
                        dsl::origin.eq(account.origin),
                        dsl::remote_account_id.eq(account.remote_account_id),
                        dsl::credential_reference.eq(account.credential_reference),
                        dsl::login.eq(account.login),
                    ))
                    .execute(connection)?;
            }
            Ok(())
        })
        .expect("legacy account rows inserted");
    drop(connection);

    let mut reopened = open_migrated(&sql_database_path(directory.path()))
        .expect("legacy account conformance scan completes");
    let population: i64 =
        dsl::provider_account.count().get_result(&mut reopened).expect("legacy account population");
    assert_eq!(population, i64::try_from(row_count).expect("row count"));
}
