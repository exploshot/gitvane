use gitvane_core::issue_trackers::{detected_prefixes, resolve_bindings};
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

#[test]
fn detects_project_keys_in_branches_and_commit_subjects() {
    let subjects = ["feature/NGG-978-issues", "fix NGG-973 and ABC_2-42", "not A-0suffix"];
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
