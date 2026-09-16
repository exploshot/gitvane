mod sql_support;

use diesel_migrations::MigrationHarness;
use store::{RecordId, RepositoryProviderLinkOutcome};

use crate::sql_support::{
    insert_provider_account_before_login, insert_provider_repository_before_full_path, open_in,
    provider_account, provider_repository, repository, revert_through, scratch, seeded_id,
    user_table_names, BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    REPOSITORY_ID_SEED,
};

const REPOSITORY_PROVIDER_LINK_VERSION: &str = "00000000000010";
const REPOSITORY_PROVIDER_LINK_TABLE: &str = "repository_provider_link";

#[test]
fn upgrading_past_the_repository_provider_link_migration_keeps_prior_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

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

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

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
    let restored_accounts = store::find_provider_accounts_by_host(
        &mut connection,
        &store::ProviderHost::parse("github.com").expect("fixture provider host"),
    )
    .expect("provider account lookup by host");
    assert_eq!(restored_accounts.len(), 1);
    assert_eq!(restored_accounts[0].id, provider_account_id);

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
