use diesel::prelude::*;
use store::{RecordId, RepositoryProviderLinkOutcome};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED, REPOSITORY_ID_SEED,
    insert_provider_account_before_login, insert_provider_repository_before_full_path,
    open_before_durable, provider_account, provider_repository, repository, revert_through,
    scratch, seeded_id, user_table_names,
};

const REPOSITORY_PROVIDER_LINK_VERSION: &str = "00000000000010";
const REPOSITORY_PROVIDER_LINK_TABLE: &str = "repository_provider_link";

#[test]
fn upgrading_past_the_repository_provider_link_migration_keeps_prior_rows() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, REPOSITORY_PROVIDER_LINK_VERSION);

    let pre_upgrade_tables = user_table_names(&mut connection);
    assert!(
        !pre_upgrade_tables.iter().any(|name| name == REPOSITORY_PROVIDER_LINK_TABLE),
        "the reverted schema still carries {REPOSITORY_PROVIDER_LINK_TABLE}"
    );

    store::upsert_repository(&mut connection, &repository()).expect("seeded repository");
    insert_provider_account_before_login(&mut connection, &provider_account())
        .expect("seeded provider account");
    insert_provider_repository_before_full_path(&mut connection, &provider_repository())
        .expect("seeded provider repository");

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    let post_upgrade_tables = user_table_names(&mut connection);
    assert!(
        post_upgrade_tables.iter().any(|name| name == REPOSITORY_PROVIDER_LINK_TABLE),
        "upgrading did not create {REPOSITORY_PROVIDER_LINK_TABLE}"
    );

    let repository_id: RecordId = seeded_id(REPOSITORY_ID_SEED);
    let restored_repository = store::find_repository(&mut connection, &repository_id)
        .expect("repository lookup")
        .expect("repository row preserved across the upgrade");
    assert_eq!(restored_repository, repository());

    let provider_account_id: RecordId = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    use store::sql_schema::provider_account::dsl;

    let restored_accounts: Vec<RecordId> = dsl::provider_account
        .filter(dsl::host.eq("github.com"))
        .select(dsl::id)
        .load(&mut connection)
        .expect("provider account lookup by host");
    assert_eq!(restored_accounts.len(), 1);
    assert_eq!(restored_accounts[0], provider_account_id);

    let provider_repository_id: RecordId = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
    let restored_provider_repositories =
        store::list_provider_repositories(&mut connection, &provider_account_id)
            .expect("provider repository lookup")
            .repositories;
    assert_eq!(restored_provider_repositories.len(), 1);
    assert_eq!(restored_provider_repositories[0].id, provider_repository_id);

    let outcome = store::persist_repository_provider_link(
        &mut connection,
        &restored_repository,
        &provider_repository(),
        BASE_TIMESTAMP,
    )
    .expect("link writable after the upgrade");
    let RepositoryProviderLinkOutcome::Linked(link) = outcome else {
        panic!("expected Linked, got {outcome:?}")
    };

    let found_link = store::find_repository_provider_link_by_provider_repository(
        &mut connection,
        &provider_repository_id,
    )
    .expect("link lookup")
    .expect("link persisted after the upgrade");
    assert_eq!(found_link, link);
    assert_eq!(found_link.local_repository_id, repository_id);
    assert_eq!(found_link.provider_repository_id, provider_repository_id);
}
