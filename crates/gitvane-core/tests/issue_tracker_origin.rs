use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gitvane_core::issue_trackers::{
    connect_impl, detected_prefixes, resolve_bindings, verify_project_keys, TrackerService,
};
use providers::issue_tracker::TrackerProjectLookup;
use shared_errors::Error;
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueListFailure,
    TrackerProjectLookupFailure,
};

#[tokio::test]
async fn origin_change_rejects_without_verifying_the_new_origin() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let existing = TrackerConnection {
        connection_id: "work".to_string(),
        base_url: "https://tracker.example/".to_string(),
        label: "Work".to_string(),
    };
    store::put_tracker_connection(&store, &existing).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop_sender, stop_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut accepted = 0;
        while stop_receiver.try_recv().is_err() {
            match listener.accept() {
                Ok((socket, _)) => {
                    accepted += 1;
                    drop(socket);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("listener failed: {error}"),
            }
        }
        accepted
    });
    let changed = TrackerConnection { base_url: format!("https://{address}/"), ..existing };
    let result = connect_impl(&TrackerService::new(store), changed, "secret".to_string()).await;
    stop_sender.send(()).unwrap();
    let accepted = server.join().unwrap();
    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "remove the connection before changing its base URL"
    ));
    assert_eq!(accepted, 0);
}

#[test]
fn detects_project_keys_in_branches_and_commit_subjects() {
    let subjects = ["feature/ngg-978-issues", "fix NGG-973 and ABC_2-42", "not A-0suffix"];
    let found = detected_prefixes(subjects);
    assert!(subjects.len() >= 2);
    assert_eq!(found, vec!["ABC_2".to_owned(), "NGG".to_owned()]);
}

#[test]
fn connected_tracker_resolves_detected_keys_without_persisted_mapping() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
    }];
    let detected = vec!["NGG".to_owned()];
    assert!(!connections.is_empty());
    let bindings = resolve_bindings("/repo", Vec::new(), &connections, &detected);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, detected);
}

#[test]
fn explicit_owner_wins_over_automatic_resolution() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
    }];
    let override_binding = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "work".to_owned(),
        prefixes: vec!["NGG".to_owned()],
    };
    assert!(!connections.is_empty());
    let bindings = resolve_bindings(
        "/repo",
        vec![override_binding.clone()],
        &connections,
        &["NGG".to_owned(), "OTHER".to_owned()],
    );
    assert_eq!(bindings, vec![override_binding]);
}

#[test]
fn detected_project_is_considered_on_each_connected_tracker() {
    let connections = ["first", "second"].map(|id| TrackerConnection {
        connection_id: id.to_owned(),
        base_url: format!("https://{id}.example/"),
        label: id.to_owned(),
    });
    let bindings = resolve_bindings("/repo", Vec::new(), &connections, &["NGG".to_owned()]);
    assert_eq!(connections.len(), 2);
    assert_eq!(bindings.len(), 2);
    assert!(bindings
        .iter()
        .all(|binding| binding.prefixes.len() == 1 && binding.prefixes[0] == "NGG"));
}

#[tokio::test]
async fn failed_project_lookup_preserves_other_detected_keys_and_reports_the_failure() {
    let keys = ["ABC".to_owned(), "NGG".to_owned()];
    let expected = keys.len();
    let result = verify_project_keys(keys, |key| async move {
        if key == "ABC" {
            TrackerProjectLookup::Failed(TrackerIssueListFailure::Network)
        } else {
            TrackerProjectLookup::Found
        }
    })
    .await;
    assert_eq!(result.checked, expected);
    assert_eq!(result.prefixes, vec!["NGG"]);
    assert_eq!(
        result.failures,
        vec![TrackerProjectLookupFailure {
            project_key: "ABC".to_owned(),
            reason: TrackerIssueListFailure::Network,
        }]
    );
}
