use shared_errors::Error;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{list_recent_repositories, replace_recent_repositories};

use crate::sql_support::scratch;

const PATH_A: &str = "/work/alpha";
const PATH_B: &str = "/work/beta";
const FIXTURE_FLOOR: usize = 1;

fn open_in(directory: &std::path::Path) -> Engine {
    Engine::open(&directory.join("engine.redb"), DEFAULT_COMMIT_LIMITS).expect("open engine")
}

fn entry(path: &str, opened_at: i64) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_string(), opened_at, availability: None, remote: None }
}

#[test]
fn recent_repository_history_keeps_a_deleted_path_for_unavailable_display() {
    let directory = scratch();
    let repository = directory.path().join("deleted-repository");
    std::fs::create_dir(&repository).unwrap();
    let path = repository.to_str().unwrap();
    let connection = open_in(directory.path());
    let saved = vec![entry(path, 1)];
    replace_recent_repositories(&connection, RecentRepositoryProfile::Release, &saved).unwrap();
    std::fs::remove_dir(&repository).unwrap();

    let loaded = list_recent_repositories(&connection, RecentRepositoryProfile::Release)
        .expect("missing path must remain in recent history");
    assert_eq!(loaded.len(), saved.len());
    assert_eq!(loaded, saved);
    assert_eq!(loaded[0].availability, None);
}

#[test]
fn profiles_are_isolated_and_invalid_replace_preserves_rows() {
    let directory = scratch();
    let connection = open_in(directory.path());
    let release = vec![entry(PATH_A, 1)];
    let development = vec![entry(PATH_B, 2)];
    assert!(release.len() >= FIXTURE_FLOOR);
    assert!(development.len() >= FIXTURE_FLOOR);
    replace_recent_repositories(&connection, RecentRepositoryProfile::Release, &release)
        .expect("seed release");
    replace_recent_repositories(&connection, RecentRepositoryProfile::Development, &development)
        .expect("seed development");

    let failure = replace_recent_repositories(
        &connection,
        RecentRepositoryProfile::Release,
        &[entry(PATH_B, -1)],
    );
    assert!(matches!(failure, Err(Error::Validation { .. })));
    let reloaded = list_recent_repositories(&connection, RecentRepositoryProfile::Release)
        .expect("reload release");
    assert!(reloaded.len() >= FIXTURE_FLOOR);
    assert_eq!(reloaded, release);
    let other = list_recent_repositories(&connection, RecentRepositoryProfile::Development)
        .expect("reload development");
    assert!(other.len() >= FIXTURE_FLOOR);
    assert_eq!(other, development);
}
