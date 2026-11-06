use std::collections::HashMap;

use shared_types::recent_repositories::{RecentRepositoryAvailability, RecentRepositoryEntry};
use workspace_runtime::recent_repositories::RemoteSessions;

const HEAD_FILE: &str = "HEAD";

#[test]
fn recent_repository_availability_survives_missing_and_unopenable_paths() {
    let directory = tempfile::tempdir().unwrap();
    let available = directory.path().join("available");
    let missing = directory.path().join("missing");
    let corrupt = directory.path().join("corrupt");
    git2::Repository::init(&available).unwrap();
    git2::Repository::init(&corrupt).unwrap();
    std::fs::remove_file(corrupt.join(".git").join(HEAD_FILE)).unwrap();
    let mut entries = vec![available, missing, corrupt]
        .into_iter()
        .enumerate()
        .map(|(opened_at, path)| RecentRepositoryEntry {
            path: path.to_str().unwrap().to_owned(),
            opened_at: i64::try_from(opened_at).unwrap(),
            availability: None,
            remote: None,
        })
        .collect::<Vec<_>>();
    entries.push(RecentRepositoryEntry {
        path: "remote://host/repository".to_owned(),
        opened_at: 3,
        availability: None,
        remote: None,
    });

    ngg::recent_repository_commands::classify_recent_repository_availability(
        &mut entries,
        &HashMap::new(),
        &RemoteSessions::process_without_sessions(),
    )
    .expect("classify recent repositories");

    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::Available));
    assert_eq!(entries[1].availability, Some(RecentRepositoryAvailability::Missing));
    assert_eq!(entries[2].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[3].availability, None);
}

#[test]
fn malformed_recent_repository_endpoint_does_not_hide_a_valid_entry() {
    let directory = tempfile::tempdir().unwrap();
    let valid = directory.path().join("valid");
    git2::Repository::init(&valid).unwrap();
    let mut entries = [
        RecentRepositoryEntry {
            path: "unsupported://repository".to_owned(),
            opened_at: 0,
            availability: None,
            remote: None,
        },
        RecentRepositoryEntry {
            path: valid.to_str().unwrap().to_owned(),
            opened_at: 1,
            availability: None,
            remote: None,
        },
    ];
    ngg::recent_repository_commands::classify_recent_repository_availability(
        &mut entries,
        &HashMap::new(),
        &RemoteSessions::process_without_sessions(),
    )
    .expect("classify recent repositories");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[1].availability, Some(RecentRepositoryAvailability::Available));
}

#[test]
fn recorded_identity_change_is_distinct_from_missing_and_unreadable() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original");
    let occupant = directory.path().join("occupant");
    git2::Repository::init(&original).unwrap();
    git2::Repository::init(&occupant).unwrap();
    let stale = shared_types::RepositoryIdentity::from_directory(&original).unwrap();
    let path = occupant.to_str().unwrap().to_owned();
    let mut recorded = HashMap::new();
    recorded.insert(path.clone(), vec![stale.as_str().to_owned()]);
    let mut entries =
        [RecentRepositoryEntry { path, opened_at: 0, availability: None, remote: None }];

    ngg::recent_repository_commands::classify_recent_repository_availability(
        &mut entries,
        &recorded,
        &RemoteSessions::process_without_sessions(),
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(recorded.len(), 1);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::IdentityChanged));
}
