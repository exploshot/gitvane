use std::collections::{HashMap, HashSet};

use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use workspace_runtime::recent_repositories::{
    REMOTE_SESSION_EXPIRED_TEXT, RemoteRecentLocation, RemoteSessions, classify, describe,
};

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

fn classified_with_live(
    paths: Vec<String>,
    live_endpoints: HashSet<String>,
) -> Vec<RecentRepositoryEntry> {
    let sessions = RemoteSessions {
        live_endpoints,
        live_locations: Default::default(),
        unreachable_locations: HashSet::new(),
    };
    classified_with_sessions(paths, &sessions)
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
fn recorded_remote_entry_carries_host_label_and_remote_path() {
    let entries = classified(vec![labelled_uri()]);
    let expected_population = 1;
    assert_eq!(entries.len(), expected_population);
    assert_eq!(entries[0].availability, None);
    assert_eq!(
        entries[0].remote,
        Some(RecentRemoteRepository {
            host: HOST.to_owned(),
            port: None,
            remote_path: REMOTE_PATH.to_owned(),
            label: "everest workspace".to_owned(),
            live_endpoint: None,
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

#[test]
fn live_session_endpoint_is_not_marked_expired_while_its_sibling_grant_is() {
    let live = session_endpoint();
    let entries =
        classified_with_live(vec![live.clone(), format!("{live}x")], HashSet::from([live.clone()]));
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].availability, None);
    assert_eq!(entries[0].remote, None);
    assert_eq!(entries[1].availability, Some(RecentRepositoryAvailability::RemoteSessionExpired));
}

#[test]
fn session_endpoint_absent_from_the_live_set_is_expired() {
    let other = format!("remote://{HOST}/repository");
    let entries = classified_with_live(vec![session_endpoint()], HashSet::from([other]));
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteSessionExpired));
}

#[test]
fn recorded_port_is_retained_and_shown_by_describe() {
    let entries = classified(vec![
        format!("remote://{HOST}{REMOTE_PATH}?user=&port=2222&label=sample"),
        format!("remote://{HOST}:2200{REMOTE_PATH}"),
        labelled_uri(),
    ]);
    let ports = entries
        .iter()
        .map(|entry| entry.remote.as_ref().and_then(|remote| remote.port))
        .collect::<Vec<_>>();
    assert_eq!(ports, vec![Some(2222), Some(2200), None]);
    assert_eq!(describe(&entries[0]), format!("{HOST}:2222:{REMOTE_PATH}"));
    assert_eq!(describe(&entries[1]), format!("{HOST}:2200:{REMOTE_PATH}"));
    assert_eq!(describe(&entries[2]), format!("{HOST}:{REMOTE_PATH}"));
}

#[test]
fn malformed_recorded_port_marks_only_that_entry_invalid() {
    let entries = classified(vec![
        format!("remote://{HOST}{REMOTE_PATH}?user=&port=99999&label=sample"),
        labelled_uri(),
    ]);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[0].remote, None);
    assert!(entries[1].remote.is_some());
}

#[test]
fn remote_path_without_a_repository_name_is_invalid_rather_than_labelled_by_host() {
    let entries = classified(vec![format!("remote://{HOST}/.git")]);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[0].remote, None);
}

fn unreachable_sessions(location: RemoteRecentLocation) -> RemoteSessions {
    RemoteSessions {
        live_endpoints: HashSet::new(),
        live_locations: Default::default(),
        unreachable_locations: HashSet::from([location]),
    }
}

#[test]
fn named_host_with_a_lost_session_is_a_typed_unreachable_state_that_keeps_its_descriptor() {
    let sessions =
        unreachable_sessions(RemoteRecentLocation::new(HOST, Some("exploshot"), 0, REMOTE_PATH));
    let entries = classified_with_sessions(vec![labelled_uri()], &sessions);
    let expected_population = 1;
    assert_eq!(entries.len(), expected_population);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteHostUnreachable));
    assert_eq!(entries[0].remote.as_ref().map(|remote| remote.host.as_str()), Some(HOST));
    assert_eq!(describe(&entries[0]), format!("{HOST}:{REMOTE_PATH}"));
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

#[test]
fn shorthand_remote_entry_matches_a_lost_session_without_a_user() {
    let sessions =
        unreachable_sessions(RemoteRecentLocation::new(HOST, None, 2200, "/srv/git/everest.git"));
    let entries = classified_with_sessions(
        vec![format!("remote://{HOST}:2200/srv/git/everest.git")],
        &sessions,
    );
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteHostUnreachable));
}

fn user_uri(encoded_user: &str) -> String {
    format!("remote://{HOST}{REMOTE_PATH}?user={encoded_user}&port=0&label=sample")
}

#[test]
fn lost_session_matches_a_user_recorded_with_form_encoded_space_and_at_sign() {
    let user = "ada lovelace@example.test";
    let sessions =
        unreachable_sessions(RemoteRecentLocation::new(HOST, Some(user), 0, REMOTE_PATH));
    let entries = classified_with_sessions(
        vec![user_uri("ada+lovelace%40example.test"), user_uri("ada%20lovelace%40example.test")],
        &sessions,
    );
    let expected_population = 2;
    assert_eq!(entries.len(), expected_population);
    assert!(entries.iter().all(|entry| {
        entry.availability == Some(RecentRepositoryAvailability::RemoteHostUnreachable)
    }));
}

#[test]
fn literal_plus_in_a_user_is_percent_encoded_and_stays_a_plus() {
    let sessions =
        unreachable_sessions(RemoteRecentLocation::new(HOST, Some("a+b"), 0, REMOTE_PATH));
    let entries = classified_with_sessions(vec![user_uri("a%2Bb"), user_uri("a+b")], &sessions);
    let availability = entries.iter().map(|entry| entry.availability).collect::<Vec<_>>();
    assert_eq!(availability, vec![Some(RecentRepositoryAvailability::RemoteHostUnreachable), None]);
}

#[test]
fn malformed_user_escape_marks_only_that_entry_invalid() {
    let entries = classified(vec![user_uri("%zz"), labelled_uri()]);
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::InvalidRepository));
    assert_eq!(entries[0].remote, None);
    assert!(entries[1].remote.is_some());
}
