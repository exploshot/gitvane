use shared_errors::Error;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES};
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, RECENT_REPOSITORIES, RecordKey, WriteSet};
use store::{
    RECENT_REPOSITORY_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES, StoredRecentRepository,
    list_recent_repositories, replace_recent_repositories,
};

use crate::sql_support::scratch;

const PATH_A: &str = "/work/alpha";
const PATH_B: &str = "/work/beta";
const FIXTURE_FLOOR: usize = 1;
const RESTORED_ROW_COUNT: usize = 100;

fn open_in(directory: &std::path::Path) -> Engine {
    Engine::open(&directory.join("engine.redb"), DEFAULT_COMMIT_LIMITS).expect("open engine")
}

fn entry(path: &str, opened_at: i64) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_string(), opened_at, availability: None, remote: None }
}

#[test]
fn recent_history_persists_a_remote_uri_with_maximum_path_host_and_user() {
    let directory = scratch();
    let connection = open_in(directory.path());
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
    replace_recent_repositories(&connection, RecentRepositoryProfile::Release, &saved)
        .expect("save remote recent");
    drop(connection);

    let reopened = open_in(directory.path());
    let loaded = list_recent_repositories(&reopened, RecentRepositoryProfile::Release)
        .expect("reopen remote recent history");
    assert_eq!(loaded.len(), saved.len());
    assert_eq!(loaded, saved);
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

#[test]
fn restored_history_rejects_overflow_before_reading_later_malformed_rows() {
    let directory = scratch();
    let connection = open_in(directory.path());
    let profile = RecentRepositoryProfile::Release;

    let mut writes = WriteSet::new();
    for index in 0..RESTORED_ROW_COUNT {
        let path = format!("/restored/{index}");
        let opened_at = i64::try_from(RESTORED_ROW_COUNT - index).expect("timestamp fits");
        writes
            .put(
                &RECENT_REPOSITORIES,
                &RecordKey::new().text(profile.as_str()).text(&path),
                &StoredRecentRepository::new(path, opened_at),
            )
            .expect("restored row staged");
    }
    writes
        .put(
            &RECENT_REPOSITORIES,
            &RecordKey::new().text(profile.as_str()).text(""),
            &StoredRecentRepository::new(String::new(), 0),
        )
        .expect("malformed later row staged");
    connection.submit(writes).expect("submit").wait().expect("restored rows written");

    let stored = connection
        .snapshot()
        .expect("snapshot")
        .scan_prefix(&RECENT_REPOSITORIES, &RecordKey::new().text(profile.as_str()))
        .expect("restored rows scanned")
        .len();
    assert!(stored > RECENT_REPOSITORY_LIMIT + 1);

    let result = list_recent_repositories(&connection, profile);
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == "recent repository list exceeds its limit"
    ));
}
