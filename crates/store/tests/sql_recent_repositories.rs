use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::Error;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES};
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use store::{
    RECENT_REPOSITORY_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES, list_recent_repositories,
    load_recent_repositories, replace_recent_repositories,
};

use crate::sql_support::{open_in, scratch};

const PATH_A: &str = "/work/alpha";
const PATH_B: &str = "/work/beta";
const FIXTURE_FLOOR: usize = 1;
const RESTORED_ROW_COUNT: usize = 100;
const INSERT_RECENT_REPOSITORY: &str =
    "INSERT INTO recent_repository (profile, path, opened_at) VALUES (?, ?, ?)";
const INSERT_INVALID_RECENT_REPOSITORY: &str =
    "INSERT INTO recent_repository (profile, path, opened_at) VALUES (?, CAST(x'80' AS TEXT), ?)";
const COUNT_RECENT_IMPORTS: &str =
    "SELECT COUNT(*) AS count FROM recent_repository_import WHERE profile = ?";

#[derive(diesel::QueryableByName)]
struct RowCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn entry(path: &str, opened_at: i64) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_string(), opened_at, availability: None, remote: None }
}

#[test]
fn recent_history_persists_a_remote_uri_with_maximum_path_host_and_user() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let path = format!("/{}", "p".repeat(MAX_SSH_ABSOLUTE_PATH_BYTES - 1));
    let uri = format!(
        "remote://{}{path}?user={}&port={}&label=remote",
        "h".repeat(HOST_BYTES),
        "u".repeat(USER_BYTES),
        u16::MAX,
    );
    assert_eq!(path.len(), MAX_SSH_ABSOLUTE_PATH_BYTES);
    assert!(uri.len() > MAX_SSH_ABSOLUTE_PATH_BYTES);
    assert!(uri.len() <= RECENT_REPOSITORY_PATH_MAX_BYTES);
    let saved = vec![entry(&uri, 1)];
    assert_eq!(saved.len(), 1);
    replace_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &saved)
        .expect("save remote recent");
    drop(connection);

    let mut reopened = open_in(directory.path());
    let loaded = list_recent_repositories(&mut reopened, RecentRepositoryProfile::Release)
        .expect("reopen remote recent history");
    assert_eq!(loaded.len(), saved.len());
    assert_eq!(loaded, saved);
}

fn import_count(connection: &mut diesel::SqliteConnection) -> i64 {
    let count: RowCount = diesel::sql_query(COUNT_RECENT_IMPORTS)
        .bind::<Text, _>(RecentRepositoryProfile::Release.as_str())
        .get_result(connection)
        .expect("import marker count");
    count.count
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
fn cli_list_before_gui_load_preserves_legacy_import() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let cli_entries = list_recent_repositories(&mut connection, RecentRepositoryProfile::Release)
        .expect("CLI list");
    assert!(cli_entries.is_empty());
    assert_eq!(import_count(&mut connection), 0);
    let legacy = vec![entry(PATH_A, 1), entry(PATH_B, 2)];
    assert!(legacy.len() >= FIXTURE_FLOOR);
    let gui_entries =
        load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &legacy)
            .expect("GUI legacy import");
    assert_eq!(gui_entries.len(), legacy.len());
    assert_eq!(gui_entries, vec![entry(PATH_B, 2), entry(PATH_A, 1)]);
    assert_eq!(import_count(&mut connection), 1);
}

#[test]
fn cli_replace_before_gui_load_preserves_persisted_entries() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let saved = vec![entry(PATH_B, 2)];
    assert!(saved.len() >= FIXTURE_FLOOR);
    replace_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &saved)
        .expect("CLI set");
    assert_eq!(import_count(&mut connection), 0);
    let legacy = vec![entry(PATH_A, 1)];
    assert!(legacy.len() >= FIXTURE_FLOOR);
    let gui_entries =
        load_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &legacy)
            .expect("GUI load after CLI set");
    assert_eq!(gui_entries.len(), saved.len());
    assert_eq!(gui_entries, saved);
    assert_eq!(import_count(&mut connection), 1);
}

#[test]
fn cli_clear_before_gui_load_keeps_recent_history_empty() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    replace_recent_repositories(&mut connection, RecentRepositoryProfile::Release, &[])
        .expect("CLI clear");
    assert_eq!(import_count(&mut connection), 1);
    drop(connection);

    let mut reopened = open_in(directory.path());
    let gui_entries = load_recent_repositories(
        &mut reopened,
        RecentRepositoryProfile::Release,
        &[entry(PATH_A, 1)],
    )
    .expect("GUI load after CLI clear");
    assert!(gui_entries.is_empty());
    assert!(
        list_recent_repositories(&mut reopened, RecentRepositoryProfile::Release)
            .expect("list after reload")
            .is_empty()
    );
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
