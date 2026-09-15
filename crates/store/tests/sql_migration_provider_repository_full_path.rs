mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;

use crate::sql_support::{open_in, revert_through, scratch, seeded_id};

const FULL_PATH_VERSION: &str = "00000000000012";
const ACCOUNT_SEED: &str = "c3";
const FIRST_REPOSITORY_SEED: &str = "d4";
const SECOND_REPOSITORY_SEED: &str = "d5";
const THIRD_REPOSITORY_SEED: &str = "d6";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const GIT_HOST: &str = "github.com";
const FIRST_DISPLAY_NAME: &str = "exploshot/gitvane";
const SECOND_DISPLAY_NAME: &str = "exploshot/other-repo";
const FIRST_REMOTE_ID: &str = "99001";
const SECOND_REMOTE_ID: &str = "99002";
const LEGACY_ROWS: usize = 2;

fn insert_legacy_account(connection: &mut SqliteConnection) {
    diesel::sql_query(format!(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
         VALUES ('{}', 'github', 'cloud', '{GIT_HOST}', '4711', '{CREDENTIAL}')",
        seeded_id(ACCOUNT_SEED).as_str()
    ))
    .execute(connection)
    .expect("legacy provider account inserted");
}

fn insert_legacy_repository(
    connection: &mut SqliteConnection,
    seed: &str,
    remote_repository_id: &str,
    display_name: &str,
) {
    diesel::sql_query(format!(
        "INSERT INTO provider_repository \
         (id, provider_account_id, remote_repository_id, display_name) \
         VALUES ('{}', '{}', '{remote_repository_id}', '{display_name}')",
        seeded_id(seed).as_str(),
        seeded_id(ACCOUNT_SEED).as_str()
    ))
    .execute(connection)
    .expect("legacy provider repository inserted");
}

fn display_names_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::provider_repository::dsl;

    dsl::provider_repository
        .order(dsl::remote_repository_id.asc())
        .select(dsl::display_name)
        .load::<String>(connection)
        .expect("stored display names")
}

fn full_paths_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::provider_repository::dsl;

    dsl::provider_repository
        .order(dsl::remote_repository_id.asc())
        .select(dsl::full_path)
        .load::<String>(connection)
        .expect("stored full paths")
}

fn full_path_column_present(connection: &mut SqliteConnection) -> bool {
    use store::sql_schema::provider_repository::dsl;

    dsl::provider_repository.select(dsl::full_path).load::<String>(connection).is_ok()
}

// see NGG-344: rows written before the fix carry owner/name in display_name
// only, so the link resolver has no column it can key on.
#[test]
fn upgrading_past_the_full_path_migration_backfills_from_display_name() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, FULL_PATH_VERSION);
    assert!(
        !full_path_column_present(&mut connection),
        "the reverted schema must not already carry full_path"
    );

    insert_legacy_account(&mut connection);
    insert_legacy_repository(
        &mut connection,
        FIRST_REPOSITORY_SEED,
        FIRST_REMOTE_ID,
        FIRST_DISPLAY_NAME,
    );
    insert_legacy_repository(
        &mut connection,
        SECOND_REPOSITORY_SEED,
        SECOND_REMOTE_ID,
        SECOND_DISPLAY_NAME,
    );
    let before = display_names_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_ROWS, "the migration must have legacy rows to backfill");

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let after = full_paths_in_order(&mut connection);
    assert_eq!(after.len(), LEGACY_ROWS);
    assert_eq!(after, before, "every legacy full_path must come from its display_name");

    let account_id = seeded_id(ACCOUNT_SEED);
    let resolved = store::find_provider_repository_by_full_path(
        &mut connection,
        &account_id,
        FIRST_DISPLAY_NAME,
    )
    .expect("provider repository lookup by full path")
    .expect("the backfilled row must be reachable by full path");
    assert_eq!(resolved.id, seeded_id(FIRST_REPOSITORY_SEED));

    let duplicate = diesel::sql_query(format!(
        "INSERT INTO provider_repository \
         (id, provider_account_id, remote_repository_id, display_name, full_path) \
         VALUES ('{}', '{}', 'dup-remote', '{FIRST_DISPLAY_NAME}', '{FIRST_DISPLAY_NAME}')",
        seeded_id(THIRD_REPOSITORY_SEED).as_str(),
        account_id.as_str()
    ))
    .execute(&mut connection);
    assert!(duplicate.is_err(), "the migration must enforce one full_path per account");
}

// see NGG-344: two legacy rows can share a display_name; the migration must
// still be able to create the unique index over (account, full_path).
#[test]
fn upgrading_past_the_full_path_migration_disambiguates_duplicate_display_names() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, FULL_PATH_VERSION);
    insert_legacy_account(&mut connection);
    insert_legacy_repository(
        &mut connection,
        FIRST_REPOSITORY_SEED,
        FIRST_REMOTE_ID,
        FIRST_DISPLAY_NAME,
    );
    insert_legacy_repository(
        &mut connection,
        SECOND_REPOSITORY_SEED,
        SECOND_REMOTE_ID,
        FIRST_DISPLAY_NAME,
    );
    let before = display_names_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_ROWS, "the migration must have duplicate rows to separate");
    assert_eq!(before[0], before[1], "both legacy rows must share one display_name");

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let after = full_paths_in_order(&mut connection);
    assert_eq!(after.len(), LEGACY_ROWS);
    assert_ne!(after[0], after[1], "duplicate display names must not share a full_path");
    assert!(
        after.iter().all(|full_path| full_path.starts_with(FIRST_DISPLAY_NAME)),
        "each disambiguated full_path must retain its display name: {after:?}"
    );
    assert!(after.iter().any(|full_path| full_path.contains(FIRST_REMOTE_ID)));
    assert!(after.iter().any(|full_path| full_path.contains(SECOND_REMOTE_ID)));
}

#[test]
fn reverting_the_full_path_migration_drops_the_column_and_keeps_every_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, FULL_PATH_VERSION);
    insert_legacy_account(&mut connection);
    insert_legacy_repository(
        &mut connection,
        FIRST_REPOSITORY_SEED,
        FIRST_REMOTE_ID,
        FIRST_DISPLAY_NAME,
    );
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");
    assert!(full_path_column_present(&mut connection), "the migration must add the column");
    assert_eq!(full_paths_in_order(&mut connection), vec![FIRST_DISPLAY_NAME.to_string()]);

    revert_through(&mut connection, FULL_PATH_VERSION);

    assert!(!full_path_column_present(&mut connection), "the down must drop the column");
    assert_eq!(
        display_names_in_order(&mut connection),
        vec![FIRST_DISPLAY_NAME.to_string()],
        "reverting must not drop the row it backfilled from"
    );
}
