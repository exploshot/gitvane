use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{MIGRATIONS, ProviderRepositoryRecord, RecordId};

use crate::sql_support::{
    STACK_BINDING_SOURCE_REPOSITORY_VERSION, applied_migration_versions,
    insert_provider_account_before_origin, migration_number, open_in, provider_account,
    provider_repository, revert_after, revert_through, scratch, seeded_id,
};

const CASE_VERSION: &str = "00000000000033";
const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const RECORDED_RESOLUTION_VERSION: &str = "00000000000037";
const STEP_DISPATCH_VERSION: &str = "00000000000032";
const RESTORE_EDGE_VERSION: &str = "00000000000038";
const DROPPED_ENTITY_VERSION: &str = "00000000000039";
const CACHE_REVISION_VERSION: &str = "00000000000040";
const DURABLE_PAYLOAD_LIMIT_VERSION: &str = "00000000000041";
const PROJECTION_GENERATION_VERSION: &str = "00000000000042";
const LATEST_VERSION: &str = "00000000000084";
const MIGRATION_COUNT: usize = 82;
const SECOND_REPOSITORY_SEED: &str = "d5";
const SECOND_REMOTE_ID: &str = "99002";
const MIXED_PATH: &str = "GitVane/GitVane";
const LOWER_PATH: &str = "gitvane/gitvane";
const ROW_COUNT: usize = 2;

fn insert_raw_repository(
    connection: &mut SqliteConnection,
    id: RecordId,
    account_id: &RecordId,
    remote_id: &str,
    full_path: &str,
) {
    use store::sql_schema::provider_repository::dsl;

    diesel::insert_into(dsl::provider_repository)
        .values((
            dsl::id.eq(id),
            dsl::provider_account_id.eq(account_id),
            dsl::remote_repository_id.eq(remote_id),
            dsl::display_name.eq(full_path),
            dsl::full_path.eq(full_path),
        ))
        .execute(connection)
        .expect("legacy provider repository inserted");
}

fn stored_paths(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::provider_repository::dsl;

    dsl::provider_repository
        .order(dsl::remote_repository_id.asc())
        .select(dsl::full_path)
        .load(connection)
        .expect("stored full paths")
}

#[test]
fn migration_preserves_existing_full_paths_and_lookup_matches_mixed_case() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_through(&mut connection, CASE_VERSION);
    let account = provider_account();
    insert_provider_account_before_origin(&mut connection, &account)
        .expect("provider account written");
    let repository = provider_repository();
    insert_raw_repository(
        &mut connection,
        repository.id.clone(),
        &account.id,
        &repository.remote_repository_id,
        MIXED_PATH,
    );
    assert_eq!(stored_paths(&mut connection), vec![MIXED_PATH.to_string()]);
    drop(connection);

    let mut upgraded = open_in(directory.path());
    let paths = stored_paths(&mut upgraded);
    assert_eq!(paths.len(), 1, "the migration needs a legacy row");
    assert_eq!(paths, vec![MIXED_PATH.to_string()]);
    let resolved =
        store::find_provider_repository_by_full_path(&mut upgraded, &account.id, LOWER_PATH)
            .expect("mixed-case lookup")
            .expect("canonical repository found");
    assert_eq!(resolved.id, repository.id);
    assert_eq!(resolved.full_path, MIXED_PATH);

    revert_through(&mut upgraded, CASE_VERSION);
    assert_eq!(stored_paths(&mut upgraded), paths, "the down must preserve the row");
}

#[test]
fn migration_preserves_case_collisions_without_choosing_an_owner() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_through(&mut connection, CASE_VERSION);
    let account = provider_account();
    insert_provider_account_before_origin(&mut connection, &account)
        .expect("provider account written");
    let first = provider_repository();
    insert_raw_repository(
        &mut connection,
        first.id.clone(),
        &account.id,
        &first.remote_repository_id,
        MIXED_PATH,
    );
    insert_raw_repository(
        &mut connection,
        seeded_id(SECOND_REPOSITORY_SEED),
        &account.id,
        SECOND_REMOTE_ID,
        LOWER_PATH,
    );
    let before = stored_paths(&mut connection);
    assert_eq!(before.len(), ROW_COUNT, "both colliding rows must predate migration");
    drop(connection);

    let mut upgraded = open_in(directory.path());
    let after = stored_paths(&mut upgraded);
    assert_eq!(after.len(), before.len(), "migration must preserve both rows");
    assert_eq!(after, before, "collision rows keep their canonical paths");
    let resolved =
        store::find_provider_repository_by_full_path(&mut upgraded, &account.id, MIXED_PATH)
            .expect("ambiguous path lookup");
    assert!(resolved.is_none(), "a colliding path must not pick either owner");
    let matches = store::find_provider_repositories_by_accounts_and_full_path(
        &mut upgraded,
        std::slice::from_ref(&account.id),
        LOWER_PATH,
    )
    .expect("case-insensitive batch lookup");
    assert_eq!(matches.len(), before.len(), "both collision rows must remain visible");
    let reverse = store::find_linked_repositories_by_accounts_and_full_path(
        &mut upgraded,
        &[account.id],
        LOWER_PATH,
    );
    assert!(reverse.is_err(), "reverse lookup must refuse a colliding account");
}

#[test]
fn writes_keep_case_and_reject_a_differently_cased_duplicate() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("provider account written");
    let first =
        ProviderRepositoryRecord { full_path: MIXED_PATH.to_string(), ..provider_repository() };
    store::upsert_provider_repository(&mut connection, &first)
        .expect("first provider repository written");
    let paths = stored_paths(&mut connection);
    assert_eq!(paths.len(), 1, "the test needs an owning row");
    assert_eq!(paths[0], MIXED_PATH);

    let second = ProviderRepositoryRecord {
        id: seeded_id(SECOND_REPOSITORY_SEED),
        remote_repository_id: SECOND_REMOTE_ID.to_string(),
        full_path: LOWER_PATH.to_string(),
        ..first
    };
    let refused = store::upsert_provider_repository(&mut connection, &second);
    assert!(refused.is_err(), "case-insensitive duplicate must be refused");
    assert_eq!(stored_paths(&mut connection), paths);
}

#[test]
fn provider_repository_case_precedes_the_latest_gap_free_migration_and_reverts_cleanly() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected_versions: Vec<String> = (1..MIGRATION_COUNT)
        .map(|version| format!("{version:014}"))
        .chain([LATEST_VERSION.to_owned()])
        .collect();
    assert_eq!(versions, expected_versions);
    assert_eq!(
        versions[migration_number(PROJECTION_GENERATION_VERSION) - 1],
        PROJECTION_GENERATION_VERSION
    );
    assert_eq!(
        versions[migration_number(DURABLE_PAYLOAD_LIMIT_VERSION) - 1],
        DURABLE_PAYLOAD_LIMIT_VERSION
    );
    assert_eq!(versions[migration_number(CACHE_REVISION_VERSION) - 1], CACHE_REVISION_VERSION);
    assert_eq!(versions[migration_number(DROPPED_ENTITY_VERSION) - 1], DROPPED_ENTITY_VERSION);
    assert_eq!(versions[migration_number(RESTORE_EDGE_VERSION) - 1], RESTORE_EDGE_VERSION);
    assert_eq!(
        versions[migration_number(RECORDED_RESOLUTION_VERSION) - 1],
        RECORDED_RESOLUTION_VERSION
    );
    assert_eq!(
        versions[migration_number(STACK_BINDING_SOURCE_REPOSITORY_VERSION) - 1],
        STACK_BINDING_SOURCE_REPOSITORY_VERSION
    );
    assert_eq!(
        versions[migration_number(STRUCTURAL_RESOLUTION_VERSION) - 1],
        STRUCTURAL_RESOLUTION_VERSION
    );
    assert_eq!(versions[migration_number(FROZEN_BRANCHES_VERSION) - 1], FROZEN_BRANCHES_VERSION);
    assert_eq!(versions[migration_number(CASE_VERSION) - 1], CASE_VERSION);

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), MIGRATION_COUNT);
    assert_eq!(applied.last().map(String::as_str), Some(LATEST_VERSION));
    revert_after(&mut connection, CASE_VERSION);
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert provider repository case");
    assert_eq!(reverted.to_string(), CASE_VERSION);
    let after_revert = applied_migration_versions(&mut connection);
    assert_eq!(after_revert.len(), migration_number(CASE_VERSION) - 1);
    assert_eq!(after_revert.last().map(String::as_str), Some(STEP_DISPATCH_VERSION));
    let reapplied =
        connection.run_next_migration(MIGRATIONS).expect("re-apply provider repository case");
    assert_eq!(reapplied.to_string(), CASE_VERSION);
}
