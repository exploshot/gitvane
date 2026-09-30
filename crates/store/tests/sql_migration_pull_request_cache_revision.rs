use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{PullRequestSyncScope, MIGRATIONS};

use crate::sql_support::{
    open_in, revert_after, scratch, seed_chain, seeded_id, seeded_oid, user_table_names,
    PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
};

const VERSION: &str = "00000000000040";
const TABLE: &str = "pull_request_cache_revision";

#[test]
fn existing_pull_requests_gain_a_revision_row_and_the_migration_reverts() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert cache revision");
    assert_eq!(reverted.to_string(), VERSION);
    assert!(user_table_names(&mut connection).iter().all(|name| name != TABLE));

    seed_chain(&mut connection, &seeded_oid("aa"));
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply cache revision");
    assert_eq!(applied.to_string(), VERSION);
    assert!(user_table_names(&mut connection).iter().any(|name| name == TABLE));

    use store::sql_schema::pull_request_cache_revision::dsl as revision_dsl;
    let revision: i64 = revision_dsl::pull_request_cache_revision
        .find(&scope.provider_repository_id)
        .select(revision_dsl::revision)
        .first(&mut connection)
        .expect("backfilled revision");
    assert_eq!(revision, 0);
    let pull_request_count: i64 = store::sql_schema::pull_request::table
        .count()
        .get_result(&mut connection)
        .expect("pull requests survive cache revision migration");
    assert!(pull_request_count > 0);

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert cache revision");
    assert_eq!(reverted.to_string(), VERSION);
    assert!(user_table_names(&mut connection).iter().all(|name| name != TABLE));
    let pull_request_count: i64 = store::sql_schema::pull_request::table
        .count()
        .get_result(&mut connection)
        .expect("pull requests survive downgrade");
    assert!(pull_request_count > 0);
}
