use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::Error;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use store::{RECENT_REPOSITORY_LIMIT, load_recent_repositories, replace_recent_repositories};

use crate::sql_support::{open_in, scratch};

const PATH_A: &str = "/work/alpha";
const PATH_B: &str = "/work/beta";
const FIXTURE_FLOOR: usize = 1;
const RESTORED_ROW_COUNT: usize = 100;
const INSERT_RECENT_REPOSITORY: &str =
    "INSERT INTO recent_repository (profile, path, opened_at) VALUES (?, ?, ?)";
const INSERT_INVALID_RECENT_REPOSITORY: &str =
    "INSERT INTO recent_repository (profile, path, opened_at) VALUES (?, CAST(x'80' AS TEXT), ?)";

#[derive(diesel::QueryableByName)]
struct RowCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn entry(path: &str, opened_at: i64) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_string(), opened_at, availability: None }
}

#[test]
fn recent_repository_history_keeps_a_deleted_path_for_unavailable_display() {
    let directory = scratch();
    let repository = directory.path().join("deleted-repository");
    std::fs::create_dir(&repository).unwrap();
    let path = repository.to_str().unwrap();
    let mut connection = open_in(directory.path());
    let saved = vec![entry(path, 1)];
    replace_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &saved).unwrap();
    std::fs::remove_dir(&repository).unwrap();

    let loaded = load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &[])
        .expect("missing path must remain in recent history");
    assert_eq!(loaded.len(), saved.len());
    assert_eq!(loaded, saved);
    assert_eq!(loaded[0].availability, None);
}

#[test]
fn legacy_history_imports_once_and_removal_survives_reopen() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let legacy = vec![entry(PATH_A, 1), entry(PATH_B, 2)];
    assert!(legacy.len() >= FIXTURE_FLOOR);
    let initial =
        load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &legacy)
            .expect("import legacy history");
    assert!(initial.len() >= FIXTURE_FLOOR);
    assert_eq!(initial, vec![entry(PATH_B, 2), entry(PATH_A, 1)]);
    replace_recent_repositories(
        &mut connection,
        RecentRepositoryProfile::Release,
        &[entry(PATH_B, 2)],
    )
    .expect("remove alpha");
    drop(connection);

    let mut reopened = open_in(directory.path());
    let loaded = load_recent_repositories(
        &mut reopened,
        RecentRepositoryProfile::Release,
        &[entry(PATH_A, -1)],
    )
    .expect("reload history without revalidating stale browser data");
    assert!(loaded.len() >= FIXTURE_FLOOR);
    assert_eq!(loaded, vec![entry(PATH_B, 2)]);
}

#[test]
fn profiles_are_isolated_and_invalid_replace_preserves_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let release = vec![entry(PATH_A, 1)];
    let development = vec![entry(PATH_B, 2)];
    assert!(release.len() >= FIXTURE_FLOOR);
    assert!(development.len() >= FIXTURE_FLOOR);
    load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &release)
        .expect("seed release");
    load_recent_repositories(&mut connection, RecentRepositoryProfile::Development, &development)
        .expect("seed development");

    let failure = replace_recent_repositories(
        &mut connection,
        RecentRepositoryProfile::Release,
        &[entry(PATH_B, -1)],
    );
    assert!(matches!(failure, Err(Error::Validation { .. })));
    let reloaded = load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &[])
        .expect("reload release");
    assert!(reloaded.len() >= FIXTURE_FLOOR);
    assert_eq!(reloaded, release);
    let other =
        load_recent_repositories(&mut connection, RecentRepositoryProfile::Development, &[])
            .expect("reload development");
    assert!(other.len() >= FIXTURE_FLOOR);
    assert_eq!(other, development);
}

#[test]
fn restored_history_rejects_overflow_before_reading_later_malformed_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let profile = RecentRepositoryProfile::Release;

    for index in 0..RESTORED_ROW_COUNT {
        let path = format!("/restored/{index}");
        let opened_at = i64::try_from(RESTORED_ROW_COUNT - index).expect("timestamp fits");
        diesel::sql_query(INSERT_RECENT_REPOSITORY)
            .bind::<Text, _>(profile.as_str())
            .bind::<Text, _>(&path)
            .bind::<BigInt, _>(opened_at)
            .execute(&mut connection)
            .expect("restored row inserted");
    }
    diesel::sql_query(INSERT_INVALID_RECENT_REPOSITORY)
        .bind::<Text, _>(profile.as_str())
        .bind::<BigInt, _>(0_i64)
        .execute(&mut connection)
        .expect("malformed later row inserted");

    let count: RowCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM recent_repository WHERE profile = ?")
            .bind::<Text, _>(profile.as_str())
            .get_result(&mut connection)
            .expect("restored rows counted");
    assert!(count.count > i64::try_from(RECENT_REPOSITORY_LIMIT + 1).expect("limit fits"));

    let result = load_recent_repositories(&mut connection, profile, &[]);
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "recent repository list exceeds its limit"
    ));
}
