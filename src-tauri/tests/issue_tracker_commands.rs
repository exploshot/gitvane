use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gitvane_core::issue_trackers::{JiraIssueAction, TrackerPersistence};
use ngg::error::{IpcError, IpcErrorCode};
use ngg::issue_tracker_commands::{
    JiraCommandBackend, TrackerConnectOutcome, TrackerCredentialState, comment_on_jira_issue,
    connect_jira_issue_tracker, get_jira_transitions, link_jira_pull_request,
    persist_connected_tracker, transition_jira_issue,
};
use shared_errors::Error;
use shared_types::{JiraTransition, TrackerConnection};
use tauri::Manager;

const ISSUE_TRACKER_COMMANDS_SOURCE: &str = include_str!("../src/issue_tracker_commands.rs");
const JIRA_COMMANDS_FIXTURE: &str = include_str!("fixtures/jira_commands.json");

fn jira_fixture() -> serde_json::Value {
    serde_json::from_str(JIRA_COMMANDS_FIXTURE).expect("Jira command fixture")
}

fn jira_connection(fixture: &serde_json::Value) -> TrackerConnection {
    serde_json::from_value(fixture["connection"].clone()).expect("Jira connection")
}

fn fixture_string(fixture: &serde_json::Value, key: &str) -> String {
    fixture[key].as_str().expect("fixture string").to_owned()
}

#[derive(Clone, Copy)]
enum JiraFixtureMode {
    Success,
    Failure,
}

struct JiraFixtureBackend {
    fixture: serde_json::Value,
    mode: JiraFixtureMode,
}

impl JiraCommandBackend for JiraFixtureBackend {
    fn connect(
        &self,
        connection: TrackerConnection,
        email: String,
        access_token: String,
    ) -> Pin<Box<dyn Future<Output = Result<TrackerPersistence, Error>> + Send + '_>> {
        Box::pin(async move {
            assert_eq!(connection, jira_connection(&self.fixture));
            assert_eq!(email, fixture_string(&self.fixture, "email"));
            assert_eq!(access_token, fixture_string(&self.fixture, "accessToken"));
            match self.mode {
                JiraFixtureMode::Success => Ok(TrackerPersistence::Connected(connection)),
                JiraFixtureMode::Failure => {
                    Err(Error::Authentication { host: connection.base_url, username: None })
                }
            }
        })
    }

    fn action(
        &self,
        repo_path: String,
        connection_id: String,
        issue_id: String,
        action: JiraIssueAction,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<JiraTransition>, IpcError>> + Send + '_>> {
        Box::pin(async move {
            assert_eq!(repo_path, fixture_string(&self.fixture, "repositoryPath"));
            assert_eq!(connection_id, jira_connection(&self.fixture).connection_id);
            assert_eq!(issue_id, fixture_string(&self.fixture, "issueId"));
            let transitions = match action {
                JiraIssueAction::Transitions => {
                    serde_json::from_value(self.fixture["transitions"].clone())
                        .expect("fixture transitions")
                }
                JiraIssueAction::Transition(id) => {
                    assert_eq!(id, fixture_string(&self.fixture, "transitionId"));
                    Vec::new()
                }
                JiraIssueAction::Comment(body) => {
                    assert_eq!(body, fixture_string(&self.fixture, "comment"));
                    Vec::new()
                }
                JiraIssueAction::RemotePrLink { url, title } => {
                    assert_eq!(url, fixture_string(&self.fixture, "pullRequestUrl"));
                    assert_eq!(title, fixture_string(&self.fixture, "pullRequestTitle"));
                    Vec::new()
                }
            };
            match self.mode {
                JiraFixtureMode::Success => Ok(transitions),
                JiraFixtureMode::Failure => Err(IpcError::from(Error::Validation {
                    reason: "fixture action rejected".to_owned(),
                })),
            }
        })
    }
}

#[tokio::test]
async fn jira_connection_command_preserves_fixture_success() {
    let fixture = jira_fixture();
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(JiraFixtureBackend {
        fixture: fixture.clone(),
        mode: JiraFixtureMode::Success,
    }) as Arc<dyn JiraCommandBackend>));
    let outcome = connect_jira_issue_tracker(
        jira_connection(&fixture),
        fixture_string(&fixture, "email"),
        fixture_string(&fixture, "accessToken"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect("connected Jira command");
    let TrackerConnectOutcome::Connected { connection } = outcome else {
        panic!("connected Jira outcome expected")
    };
    assert_eq!(connection, jira_connection(&fixture));
}

#[tokio::test]
async fn jira_connection_command_maps_fixture_authentication_error() {
    let fixture = jira_fixture();
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(JiraFixtureBackend {
        fixture: fixture.clone(),
        mode: JiraFixtureMode::Failure,
    }) as Arc<dyn JiraCommandBackend>));
    let error = connect_jira_issue_tracker(
        jira_connection(&fixture),
        fixture_string(&fixture, "email"),
        fixture_string(&fixture, "accessToken"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect_err("Jira authentication error");
    assert_eq!(error.code, IpcErrorCode::Credential);
}

#[tokio::test]
async fn jira_action_commands_preserve_fixture_success_and_arguments() {
    let fixture = jira_fixture();
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(JiraFixtureBackend {
        fixture: fixture.clone(),
        mode: JiraFixtureMode::Success,
    }) as Arc<dyn JiraCommandBackend>));
    let transitions: Vec<JiraTransition> =
        serde_json::from_value(fixture["transitions"].clone()).expect("fixture transitions");
    assert_eq!(transitions.len(), 2);
    let repo = fixture_string(&fixture, "repositoryPath");
    let connection = jira_connection(&fixture).connection_id;
    let issue = fixture_string(&fixture, "issueId");
    let result = get_jira_transitions(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect("Jira transitions");
    assert_eq!(result, transitions);
    transition_jira_issue(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        fixture_string(&fixture, "transitionId"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect("Jira transition write");
    comment_on_jira_issue(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        fixture_string(&fixture, "comment"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect("Jira comment write");
    link_jira_pull_request(
        repo,
        connection,
        issue,
        fixture_string(&fixture, "pullRequestUrl"),
        fixture_string(&fixture, "pullRequestTitle"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect("Jira pull request link write");
}

#[tokio::test]
async fn jira_action_commands_map_fixture_validation_errors() {
    let fixture = jira_fixture();
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(JiraFixtureBackend {
        fixture: fixture.clone(),
        mode: JiraFixtureMode::Failure,
    }) as Arc<dyn JiraCommandBackend>));
    let repo = fixture_string(&fixture, "repositoryPath");
    let connection = jira_connection(&fixture).connection_id;
    let issue = fixture_string(&fixture, "issueId");
    let transitions_error = get_jira_transitions(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect_err("Jira transitions error");
    assert_eq!(transitions_error.code, IpcErrorCode::Validation);
    let transition_error = transition_jira_issue(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        fixture_string(&fixture, "transitionId"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect_err("Jira transition error");
    assert_eq!(transition_error.code, IpcErrorCode::Validation);
    let comment_error = comment_on_jira_issue(
        repo.clone(),
        connection.clone(),
        issue.clone(),
        fixture_string(&fixture, "comment"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect_err("Jira comment error");
    assert_eq!(comment_error.code, IpcErrorCode::Validation);
    let link_error = link_jira_pull_request(
        repo,
        connection,
        issue,
        fixture_string(&fixture, "pullRequestUrl"),
        fixture_string(&fixture, "pullRequestTitle"),
        app.state::<Arc<dyn JiraCommandBackend>>(),
    )
    .await
    .expect_err("Jira pull request link error");
    assert_eq!(link_error.code, IpcErrorCode::Validation);
}

fn connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: "work".into(),
        base_url: "https://tracker.example/".into(),
        label: "Work".into(),
        source: Default::default(),
    }
}

#[test]
fn admitted_issue_tracker_reads_use_the_canonical_worktree_path() {
    assert!(
        ISSUE_TRACKER_COMMANDS_SOURCE
            .contains("run_repository_workdir_operation(repo_path, GitOperationKind::Read")
    );
    assert!(ISSUE_TRACKER_COMMANDS_SOURCE.contains("get_bindings_impl(&store, &canonical)"));
}

fn storage_failure() -> Error {
    Error::Store {
        operation: "put",
        table: "tracker_connections_v1".into(),
        detail: "disk full".into(),
    }
}

#[test]
fn new_connection_reports_both_persistence_and_cleanup_failure_with_recovery_identity() {
    let result = persist_connected_tracker(
        connection(),
        false,
        || Err(storage_failure()),
        || {
            Err(Error::Provider {
                provider: "YouTrack".into(),
                detail: "keychain unavailable".into(),
            })
        },
    )
    .unwrap();
    let TrackerConnectOutcome::Partial { connection, credentials, metadata_error, cleanup_error } =
        result
    else {
        panic!("partial setup expected")
    };
    assert_eq!(connection.connection_id, "work");
    assert_eq!(connection.base_url, "https://tracker.example/");
    assert!(matches!(credentials, TrackerCredentialState::CleanupUncertain));
    assert_eq!(metadata_error.code, IpcErrorCode::Store);
    assert!(metadata_error.message.contains("disk full"));
    let cleanup = cleanup_error.unwrap();
    assert_eq!(cleanup.code, IpcErrorCode::Provider);
    assert!(cleanup.message.contains("keychain unavailable"));
}

#[test]
fn existing_connection_reports_changed_credentials_without_removing_them() {
    let result = persist_connected_tracker(
        connection(),
        true,
        || Err(storage_failure()),
        || panic!("existing credentials must not be deleted"),
    )
    .unwrap();
    let TrackerConnectOutcome::Partial { credentials, metadata_error, cleanup_error, .. } = result
    else {
        panic!("partial update expected")
    };
    assert!(matches!(credentials, TrackerCredentialState::Saved));
    assert_eq!(metadata_error.code, IpcErrorCode::Store);
    assert!(cleanup_error.is_none());
}

#[test]
fn successful_rollback_returns_the_original_storage_error() {
    let error =
        persist_connected_tracker(connection(), false, || Err(storage_failure()), || Ok(()))
            .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Store);
    assert!(error.message.contains("disk full"));
}

#[test]
fn successful_persistence_does_not_remove_credentials() {
    let result = persist_connected_tracker(
        connection(),
        false,
        || Ok(()),
        || panic!("successful credentials must remain"),
    )
    .unwrap();
    assert!(
        matches!(result, TrackerConnectOutcome::Connected { connection: saved } if saved == connection())
    );
}

#[test]
fn partial_setup_serializes_the_recovery_fields_used_by_the_frontend() {
    let outcome =
        persist_connected_tracker(connection(), true, || Err(storage_failure()), || Ok(()))
            .unwrap();
    let wire = serde_json::to_value(outcome).unwrap();
    assert_eq!(wire["kind"], "partial");
    assert_eq!(wire["credentials"], "saved");
    assert_eq!(wire["connection"]["connectionId"], "work");
    assert_eq!(wire["metadataError"]["code"], "store");
    assert!(wire["cleanupError"].is_null());
    assert!(wire.get("metadata_error").is_none());
    assert!(wire.get("cleanup_error").is_none());
}
