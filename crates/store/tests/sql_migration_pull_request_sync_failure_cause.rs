use diesel::prelude::*;

use crate::sql_support::{
    BASE_TIMESTAMP, insert_provider_account_before_origin, open_before_durable, provider_account,
    provider_repository, revert_through, scratch,
};

const MIGRATION_VERSION: &str = "00000000000022";
const LEGACY_CODE: &str = "legacy_provider";
const LEGACY_MESSAGE: &str = "Provider request failed before diagnostics were available";
const EXPECTED_ROWS_PER_TABLE: usize = 1;

#[derive(Debug, QueryableByName)]
struct CauseRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    failure_code: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Integer>)]
    failure_status: Option<i32>,
    #[diesel(sql_type = diesel::sql_types::Text)]
    failure_message: String,
}

fn causes(connection: &mut SqliteConnection, table: &str) -> Vec<CauseRow> {
    diesel::sql_query(format!(
        "SELECT failure_code, failure_status, failure_message FROM {table} WHERE failure = 'provider'"
    ))
    .load(connection)
    .expect("provider failure causes")
}

#[test]
fn migration_backfills_provider_causes_in_both_sync_state_tables() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    revert_through(&mut connection, MIGRATION_VERSION);

    let account = provider_account();
    let repository = provider_repository();
    insert_provider_account_before_origin(&mut connection, &account).expect("provider account");
    crate::sql_support::upsert_provider_repository_before_superseded(&mut connection, &repository)
        .expect("provider repository");
    diesel::sql_query(
        "INSERT INTO pull_request_sync_state \
         (provider_repository_id, generation, revision, status, next_cursor, last_attempt_at, \
         last_page_at, last_complete_at, failure) \
         VALUES (?1, 1, 0, 'failed', NULL, ?2, NULL, NULL, 'provider')",
    )
    .bind::<diesel::sql_types::Text, _>(repository.id.as_str())
    .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
    .execute(&mut connection)
    .expect("legacy repository sync failure");
    diesel::sql_query(
        "INSERT INTO pull_request_inbox_state \
         (provider_account_id, bucket, sweep_generation, status, failure, last_attempt_at, \
         last_complete_at) VALUES (?1, 'authored', 1, 'failed', 'provider', ?2, NULL)",
    )
    .bind::<diesel::sql_types::Text, _>(account.id.as_str())
    .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
    .execute(&mut connection)
    .expect("legacy inbox sync failure");

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    let repository_causes = causes(&mut connection, "pull_request_sync_state");
    assert_eq!(repository_causes.len(), EXPECTED_ROWS_PER_TABLE);
    let inbox_causes = causes(&mut connection, "pull_request_inbox_state");
    assert_eq!(inbox_causes.len(), EXPECTED_ROWS_PER_TABLE);
    for cause in repository_causes.iter().chain(&inbox_causes) {
        assert_eq!(cause.failure_code, LEGACY_CODE);
        assert_eq!(cause.failure_status, None);
        assert_eq!(cause.failure_message, LEGACY_MESSAGE);
    }
}
