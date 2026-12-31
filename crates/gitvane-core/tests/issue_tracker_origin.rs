use std::any::Any;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::{Arc, Once};
use std::thread;
use std::time::Duration;

use gitvane_core::issue_trackers::{
    JiraIssueAction, TrackerService, connect_impl, detected_prefixes, jira_action_admitted,
    require_known_projects, resolve_bindings, suggested_first,
};
use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use keyring::mock::MockCredential;
use providers::issue_tracker::{TrackerClient, ValidatedTrackerConnection};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use shared_types::{
    RepositoryTrackerBinding, TrackerConnection, TrackerIssueListFailure, TrackerProject,
    TrackerSource,
};

#[path = "gitlab_token_scope_map.rs"]
mod gitlab_token_scope_map;
#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;

static TRACKER_CREDENTIALS: Once = Once::new();
const LOCKED_CONNECTION_ID: &str = "locked-tracker";
const LOCKED_BASE_URL: &str = "https://locked.example/";
const HEALTHY_CONNECTION_ID: &str = "healthy-tracker";
const HEALTHY_BASE_URL: &str = "https://healthy.example/";
const HEALTHY_TOKEN: &[u8] = b"healthy-token";
const UNVERIFIED_PREFIX_MESSAGE: &str = "issue prefix is not configured for this repository";

struct TrackerCredentialFixture;

fn damaged_connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: "damaged-jira".to_owned(),
        base_url: "https://damaged.atlassian.net/".to_owned(),
        label: "Damaged".to_owned(),
        source: TrackerSource::Jira,
    }
}

impl CredentialBuilderApi for TrackerCredentialFixture {
    fn build(
        &self,
        _target: Option<&str>,
        _service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        let locked = TrackerConnection {
            connection_id: LOCKED_CONNECTION_ID.to_owned(),
            base_url: LOCKED_BASE_URL.to_owned(),
            label: "Locked".to_owned(),
            source: Default::default(),
        };
        let healthy = TrackerConnection {
            connection_id: HEALTHY_CONNECTION_ID.to_owned(),
            base_url: HEALTHY_BASE_URL.to_owned(),
            label: "Healthy".to_owned(),
            source: Default::default(),
        };
        let locked_account = ValidatedTrackerConnection::new(&locked).unwrap().credential_account();
        let healthy_account =
            ValidatedTrackerConnection::new(&healthy).unwrap().credential_account();
        let credential = MockCredential::default();
        if user == locked_account {
            credential.set_error(keyring::Error::Invalid(
                "credential locked".to_owned(),
                "credential locked".to_owned(),
            ));
        } else if user
            == ValidatedTrackerConnection::new(&damaged_connection()).unwrap().credential_account()
        {
            credential.set_secret(b"damaged")?;
        } else if user == healthy_account {
            credential.set_secret(HEALTHY_TOKEN)?;
        }
        Ok(Box::new(credential))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn install_tracker_credentials() {
    TRACKER_CREDENTIALS.call_once(|| {
        keyring::set_default_credential_builder(Box::new(TrackerCredentialFixture));
    });
}

#[tokio::test]
async fn origin_change_rejects_without_verifying_the_new_origin() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let existing = TrackerConnection {
        connection_id: "work".to_string(),
        base_url: "https://tracker.example/".to_string(),
        label: "Work".to_string(),
        source: Default::default(),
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
    let subjects = ["feature/proj-978-issues", "fix PROJ-973 and ABC_2-42", "not A-0suffix"];
    let found = detected_prefixes(subjects);
    assert!(subjects.len() >= 2);
    assert_eq!(found, vec!["PROJ".to_owned(), "ABC_2".to_owned()]);
}

#[test]
fn projects_named_in_the_repository_are_suggested_first() {
    let projects = ["zed", "Proj", "abc", "OTHER"].map(|key| TrackerProject {
        key: key.to_owned(),
        name: key.to_owned(),
        icon: None,
    });
    let detected = ["PROJ".to_owned(), "UNKNOWN".to_owned(), "ZED".to_owned()];
    let (ordered, suggested) = suggested_first(projects.to_vec(), &detected);
    let keys: Vec<_> = ordered.iter().map(|project| project.key.as_str()).collect();
    assert_eq!(keys, ["Proj", "zed", "abc", "OTHER"]);
    assert_eq!(suggested, 2);
    require_known_projects(&["abc".to_owned()], &ordered).unwrap();
    let refused = require_known_projects(&["abc".to_owned(), "NOPE".to_owned()], &ordered);
    assert!(matches!(refused, Err(Error::Validation { reason }) if reason.ends_with(": NOPE")));
}

#[test]
fn explicit_owner_keeps_its_prefix_and_adds_unclaimed_detection() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    }];
    let override_binding = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "work".to_owned(),
        prefixes: vec!["PROJ".to_owned()],
    };
    assert!(!connections.is_empty());
    let bindings = resolve_bindings(
        "/repo",
        vec![override_binding.clone()],
        &connections,
        &["PROJ".to_owned(), "OTHER".to_owned()],
    );
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["PROJ".to_owned(), "OTHER".to_owned()]);
    assert_eq!(bindings[0].connection_id, override_binding.connection_id);
}

#[tokio::test]
async fn failed_detected_project_lookup_reports_connection_without_a_manual_binding() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let connection = TrackerConnection {
        connection_id: "lookup-failure-test".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&store, &connection).unwrap();
    let candidate = RepositoryTrackerBinding {
        repository_path: root.path().to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["PROJ".to_owned()],
    };
    let repo_path = candidate.repository_path.clone();
    let verified = TrackerService::new(store)
        .verify_detected_bindings(&repo_path, vec![candidate], false)
        .await
        .unwrap();
    assert_eq!(verified.bindings.len(), 0);
    assert_eq!(verified.lookup_failures.len(), 1);
    assert_eq!(verified.lookup_failures[0].connection_id, connection.connection_id);
    assert_eq!(verified.lookup_failures[0].project_key, "PROJ");
    assert_eq!(verified.lookup_failures[0].reason, TrackerIssueListFailure::SignInRequired);
}

#[tokio::test]
async fn a_damaged_jira_credential_asks_for_a_new_sign_in() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let repo_path = root.path().to_str().unwrap().to_owned();
    let connection = damaged_connection();
    store::put_tracker_connection(&store, &connection).unwrap();
    let candidate = RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        connection_id: connection.connection_id,
        prefixes: vec!["PROJ".to_owned()],
    };

    let verified = TrackerService::new(store)
        .verify_detected_bindings(&repo_path, vec![candidate], true)
        .await
        .unwrap();

    assert_eq!(verified.lookup_failures.len(), 1);
    assert_eq!(verified.lookup_failures[0].reason, TrackerIssueListFailure::SignInRequired);
}

#[tokio::test]
async fn jira_actions_reject_unverified_detected_prefixes() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let repo_path = root.path().to_str().unwrap().to_owned();
    let connection = TrackerConnection {
        connection_id: "unverified-jira-action".to_owned(),
        base_url: "https://unverified.atlassian.net/".to_owned(),
        label: "Unverified Jira".to_owned(),
        source: TrackerSource::Jira,
    };
    store::put_tracker_connection(&store, &connection).unwrap();
    let candidate = RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["PROJ".to_owned()],
    };
    let actions = [
        JiraIssueAction::Transitions,
        JiraIssueAction::Transition("31".to_owned()),
        JiraIssueAction::Comment("Reviewed".to_owned()),
        JiraIssueAction::RemotePrLink {
            url: "https://example.com/pull/1".to_owned(),
            title: "Review".to_owned(),
        },
    ];
    assert_eq!(actions.len(), 4);
    let service = TrackerService::new(store);
    for action in actions {
        let candidate = candidate.clone();
        let result: Result<Vec<_>, Error> = jira_action_admitted(
            &service,
            repo_path.clone(),
            connection.connection_id.clone(),
            "PROJ-123".to_owned(),
            action,
            move |_, _| async move { Ok(vec![candidate]) },
        )
        .await;
        assert!(matches!(
            result,
            Err(Error::Validation { reason }) if reason == UNVERIFIED_PREFIX_MESSAGE
        ));
    }
}

#[tokio::test]
async fn invalid_tracker_credential_error_is_propagated() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let repo_path = root.path().to_str().unwrap().to_owned();
    let locked = TrackerConnection {
        connection_id: LOCKED_CONNECTION_ID.to_owned(),
        base_url: LOCKED_BASE_URL.to_owned(),
        label: "Locked".to_owned(),
        source: Default::default(),
    };
    let healthy = TrackerConnection {
        connection_id: HEALTHY_CONNECTION_ID.to_owned(),
        base_url: HEALTHY_BASE_URL.to_owned(),
        label: "Healthy".to_owned(),
        source: Default::default(),
    };
    assert!(TrackerClient::from_keychain(&healthy).unwrap().is_some());
    store::put_tracker_connection(&store, &locked).unwrap();
    store::put_tracker_connection(&store, &healthy).unwrap();
    let healthy_binding = RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        connection_id: healthy.connection_id.clone(),
        prefixes: vec!["HEALTHY".to_owned()],
    };
    store::put_repository_tracker_binding(&store, &healthy_binding).unwrap();
    let candidates = [locked, healthy].map(|connection| RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        prefixes: vec![if connection.connection_id == LOCKED_CONNECTION_ID {
            "PROJ".to_owned()
        } else {
            "HEALTHY".to_owned()
        }],
        connection_id: connection.connection_id,
    });
    assert_eq!(candidates.len(), 2);
    let result = TrackerService::new(store)
        .verify_detected_bindings(&repo_path, candidates.to_vec(), false)
        .await;
    assert!(matches!(
        result,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::Unrecognised
        })
    ));
}
