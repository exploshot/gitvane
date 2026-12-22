use shared_types::recent_repositories::{RecentRepositoryAvailability, RecentRepositoryEntry};
use std::collections::{HashMap, HashSet};
use workspace_runtime::recent_repositories::{RemoteRecentLocation, RemoteSessions, classify};

const HOST: &str = "build-host";
const REMOTE_PATH: &str = "/home/dev/projects/sample-workspace";
const SESSION_HEX_LENGTH: usize = 64;
const REMOTE_GRANT_LENGTH: usize = 32;

fn entry(path: String) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path, opened_at: 1, availability: None, remote: None }
}

fn classified_with_sessions(
    paths: Vec<String>,
    sessions: &RemoteSessions,
) -> Vec<RecentRepositoryEntry> {
    let mut entries = paths.into_iter().map(entry).collect::<Vec<_>>();
    classify(&mut entries, &HashMap::new(), sessions).expect("classify recent repositories");
    entries
}

fn classified(paths: Vec<String>) -> Vec<RecentRepositoryEntry> {
    classified_with_sessions(paths, &RemoteSessions::process_without_sessions())
}

fn session_endpoint() -> String {
    let session = "e".repeat(SESSION_HEX_LENGTH);
    let incarnation = "3".repeat(SESSION_HEX_LENGTH);
    format!(
        "remote://{SESSION_HEX_LENGTH}-{session}-{incarnation}/{}",
        "a".repeat(REMOTE_GRANT_LENGTH)
    )
}

fn labelled_uri() -> String {
    format!("remote://{HOST}{REMOTE_PATH}?user=exploshot&port=0&label=sample%2520workspace")
}

#[test]
fn malformed_label_escape_marks_only_that_entry_invalid() {
    let entries = classified(vec![
        format!("remote://{HOST}{REMOTE_PATH}?user=&port=0&label=%zz"),
        labelled_uri(),
    ]);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[0].remote, None);
    assert!(entries[1].remote.is_some());
}

#[test]
fn mixed_list_resolves_each_remote_entry_exactly_once() {
    let entries = classified(vec![labelled_uri(), session_endpoint(), session_endpoint()]);
    let described = entries.iter().filter(|entry| entry.remote.is_some()).count();
    let expired = entries
        .iter()
        .filter(|entry| {
            entry.availability == Some(RecentRepositoryAvailability::RemoteSessionExpired)
        })
        .count();
    assert_eq!((entries.len(), described, expired), (3, 1, 2));
}

fn unreachable_sessions(location: RemoteRecentLocation) -> RemoteSessions {
    RemoteSessions {
        live_endpoints: HashSet::new(),
        unreachable_locations: HashSet::from([location]),
    }
}

#[test]
fn lost_session_marks_only_the_matching_user_port_and_path() {
    let sessions =
        unreachable_sessions(RemoteRecentLocation::new(HOST, Some("exploshot"), 0, REMOTE_PATH));
    let other_user = format!("remote://{HOST}{REMOTE_PATH}?user=ada&port=0&label=sample");
    let other_port = format!("remote://{HOST}{REMOTE_PATH}?user=exploshot&port=2222&label=sample");
    let other_path = format!("remote://{HOST}/srv/git/other?user=exploshot&port=0&label=other");
    let entries = classified_with_sessions(
        vec![labelled_uri(), other_user, other_port, other_path],
        &sessions,
    );
    let unreachable = entries
        .iter()
        .filter(|entry| {
            entry.availability == Some(RecentRepositoryAvailability::RemoteHostUnreachable)
        })
        .count();
    assert_eq!((entries.len(), unreachable), (4, 1));
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteHostUnreachable));
}
