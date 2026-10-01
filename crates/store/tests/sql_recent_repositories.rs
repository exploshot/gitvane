use shared_errors::Error;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use store::{load_recent_repositories, replace_recent_repositories};

use crate::sql_support::{open_in, scratch};

const PATH_A: &str = "/work/alpha";
const PATH_B: &str = "/work/beta";
const FIXTURE_FLOOR: usize = 1;

fn entry(path: &str, opened_at: i64) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_string(), opened_at }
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
