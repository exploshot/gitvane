mod sql_support;

use diesel::prelude::*;
use store::{ProviderRepositoryRecord, RecordId};

use crate::sql_support::{
    open_in, provider_account, provider_repository, revert_through, scratch, seeded_id,
};

const CASE_VERSION: &str = "00000000000033";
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
fn migration_normalizes_existing_full_paths_and_lookup_matches_mixed_case() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_through(&mut connection, CASE_VERSION);
    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("provider account written");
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
    assert_eq!(paths.len(), 1, "the migration needs a legacy row to normalize");
    assert_eq!(paths, vec![LOWER_PATH.to_string()]);
    let resolved =
        store::find_provider_repository_by_full_path(&mut upgraded, &account.id, MIXED_PATH)
            .expect("mixed-case lookup")
            .expect("normalized repository found");
    assert_eq!(resolved.id, repository.id);

    revert_through(&mut upgraded, CASE_VERSION);
    assert_eq!(stored_paths(&mut upgraded), paths, "the down must preserve the row");
}

#[test]
fn migration_preserves_case_collisions_without_choosing_an_owner() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_through(&mut connection, CASE_VERSION);
    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("provider account written");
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
    assert!(after.iter().all(|path| path.starts_with(LOWER_PATH)));
    assert!(after.iter().all(|path| path != LOWER_PATH));
    assert_ne!(after[0], after[1]);
    let resolved =
        store::find_provider_repository_by_full_path(&mut upgraded, &account.id, MIXED_PATH)
            .expect("ambiguous path lookup");
    assert!(resolved.is_none(), "a colliding path must not pick either owner");
}

#[test]
fn writes_fold_case_and_reject_a_differently_cased_duplicate() {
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
    assert_eq!(paths[0], LOWER_PATH);

    let second = ProviderRepositoryRecord {
        id: seeded_id(SECOND_REPOSITORY_SEED),
        remote_repository_id: SECOND_REMOTE_ID.to_string(),
        full_path: LOWER_PATH.to_string(),
        ..first
    };
    let refused = store::upsert_provider_repository(&mut connection, &second);
    assert!(refused.is_err(), "case-folded duplicate must be refused");
    assert_eq!(stored_paths(&mut connection), paths);
}
