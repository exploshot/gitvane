use std::collections::HashMap;

use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use workspace_runtime::recent_repositories::{REMOTE_SESSION_EXPIRED_TEXT, classify, describe};

const HOST: &str = "build-host";
const REMOTE_PATH: &str = "/home/dev/projects/sample-workspace";
const SESSION_HEX_LENGTH: usize = 64;

fn entry(path: String) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path, opened_at: 1, availability: None, remote: None }
}

fn classified(paths: Vec<String>) -> Vec<RecentRepositoryEntry> {
    let mut entries = paths.into_iter().map(entry).collect::<Vec<_>>();
    classify(&mut entries, &HashMap::new()).expect("classify recent repositories");
    entries
}

fn session_endpoint() -> String {
    let session = "e".repeat(SESSION_HEX_LENGTH);
    let incarnation = "3".repeat(SESSION_HEX_LENGTH);
    format!("remote://{SESSION_HEX_LENGTH}-{session}-{incarnation}/{}", "a".repeat(32))
}

fn labelled_uri() -> String {
    format!("remote://{HOST}{REMOTE_PATH}?user=exploshot&port=0&label=sample%2520workspace")
}

#[test]
fn recorded_remote_entry_carries_host_label_and_remote_path() {
    let entries = classified(vec![labelled_uri()]);
    let expected_population = 1;
    assert_eq!(entries.len(), expected_population);
    assert_eq!(entries[0].availability, None);
    assert_eq!(
        entries[0].remote,
        Some(RecentRemoteRepository {
            host: HOST.to_owned(),
            remote_path: REMOTE_PATH.to_owned(),
            label: "everest workspace".to_owned(),
        })
    );
    assert_eq!(describe(&entries[0]), format!("{HOST}:{REMOTE_PATH}"));
}

#[test]
fn shorthand_remote_entry_derives_its_label_from_the_path() {
    let entries = classified(vec![format!("remote://{HOST}/srv/git/everest.git")]);
    let remote = entries[0].remote.as_ref().expect("remote descriptor");
    assert_eq!(remote.label, "everest");
    assert_eq!(remote.remote_path, "/srv/git/everest.git");
}

#[test]
fn expired_session_endpoint_is_a_typed_unavailable_state_without_a_descriptor() {
    let entries = classified(vec![session_endpoint()]);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteSessionExpired));
    assert_eq!(entries[0].remote, None);
    assert_eq!(describe(&entries[0]), REMOTE_SESSION_EXPIRED_TEXT);
    assert!(!describe(&entries[0]).contains(&"e".repeat(SESSION_HEX_LENGTH)));
}

#[test]
fn host_that_resembles_a_session_authority_stays_a_host() {
    let entries = classified(vec!["remote://64-core/repository".to_owned()]);
    assert_eq!(entries[0].availability, None);
    assert_eq!(entries[0].remote.as_ref().map(|remote| remote.host.as_str()), Some("64-core"));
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
