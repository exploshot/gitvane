use crate::error::IpcErrorCode;
use crate::error::refusal::{IpcRefusal, IpcStackRefusal};
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::provider_service::Connection;
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    StackId, StackNode, StackProvenance, StackSubmissionLayer, StackSubmissionRemoteTip,
};

use super::*;

const STACK_ID: &str = "submission-test-stack";
const ACCOUNT_ID: &str = "unconnected-account";
const REMOTE_ID: &str = "42";
const BRANCH: &str = "stack/one";
const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FORK_SOURCE_ID: &str = "99";
const BOUND_FORK_PUSH_URL: &str = "https://github.com:443/fixture/repository.git";
const BOUND_FORK_OBSERVATION_ROUNDS: usize = 2;
const FORK_OBSERVATION_REQUEST_COUNT: usize = 4;

fn classification_action() -> StackSubmissionAction {
    StackSubmissionAction::LeasePush {
        layer: StackSubmissionLayer {
            branch_name: BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    }
}

#[test]
fn dispatch_phase_classifies_pre_send_post_send_and_unknown_errors() {
    let action = classification_action();
    let pre_send = Error::Validation { reason: STEP_MISMATCH.to_string() }
        .with_dispatch_phase(DispatchPhase::PreSend);
    assert!(matches!(classify_action_error(pre_send, &action), ActionResult::Rejected(_)));

    let post_send = Error::Provider {
        provider: "github".to_string(),
        detail: SUBMISSION_UNCERTAIN.to_string(),
    }
    .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(classify_action_error(post_send, &action), ActionResult::Uncertain));

    let post_send_validation = Error::Validation { reason: STEP_MISMATCH.to_string() }
        .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(
        classify_action_error(post_send_validation, &action),
        ActionResult::Uncertain
    ));

    let refusal = Error::ProviderResponse {
        provider: "github".to_string(),
        status_code: 400,
        detail: SUBMISSION_REJECTED.to_string(),
    }
    .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(classify_action_error(refusal, &action), ActionResult::Rejected(_)));

    let timeout = Error::ProviderResponse {
        provider: "github".to_string(),
        status_code: PROVIDER_REQUEST_TIMEOUT,
        detail: SUBMISSION_UNCERTAIN.to_string(),
    }
    .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(classify_action_error(timeout, &action), ActionResult::Uncertain));

    let auth_during_push =
        Error::Authentication { host: "example.com".to_string(), username: None }
            .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(classify_action_error(auth_during_push, &action), ActionResult::Uncertain));

    let push_refusal = Error::PushRejected {
        remote_name: "origin".to_string(),
        rejections: vec![shared_errors::PushRejection {
            ref_name: BRANCH.to_string(),
            reason: SUBMISSION_REJECTED.to_string(),
        }],
    }
    .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(classify_action_error(push_refusal, &action), ActionResult::Rejected(_)));

    assert!(matches!(classify_action_error(step_mismatch(), &action), ActionResult::Rejected(_)));
    let binding = stack().nodes[0].provider_binding.clone().unwrap();
    let repositories = BoundRepositories::new();
    assert!(matches!(
        bound_for(&repositories, &binding),
        Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })
    ));
    let unknown = Error::Validation { reason: SUBMISSION_UNCERTAIN.to_string() };
    assert!(matches!(classify_action_error(unknown, &action), ActionResult::Uncertain));
    let unknown_answer = Error::ProviderResponse {
        provider: "github".to_string(),
        status_code: 400,
        detail: SUBMISSION_REJECTED.to_string(),
    };
    assert!(matches!(
        provider_outcome::<()>(Err(unknown_answer), &action),
        ActionResult::Uncertain
    ));
}

fn stack() -> Stack {
    Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: "fixture-repository".to_string(),
        trunk_branch: "main".to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: Some(StackProviderBinding {
                provider: ProviderKind::GitHub,
                account_id: ACCOUNT_ID.to_string(),
                remote_repository_id: REMOTE_ID.to_string(),
                source_repository_id: None,
                change_request_number: 1,
                last_seen_head_oid: OID.to_string(),
                target_branch: "main".to_string(),
                state: ProviderRequestState::Open,
            }),
        }],
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

#[tokio::test]
async fn missing_stack_during_binding_update_identifies_the_record() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let fixture_stack = stack();
    let binding = fixture_stack.nodes[0].provider_binding.clone();
    let layer = StackSubmissionLayer {
        branch_name: BRANCH.to_string(),
        tip_oid: OID.to_string(),
        provider_binding: binding,
    };
    let identity = fixture_stack.repository_identity.clone();
    let error = tokio::task::spawn_blocking(move || {
        record_pushed_binding(&store, &identity, &fixture_stack, &layer).unwrap_err()
    })
    .await
    .unwrap();
    assert_eq!(error.to_string(), format!("{STACK_NOT_FOUND}: {STACK_ID}"));
}

#[tokio::test]
async fn preview_refuses_a_binding_whose_account_is_not_connected() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let provider = ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap();
    let error = match bound_repositories(&store, &provider, &stack()).await {
        Ok(_) => panic!("unconnected account was accepted"),
        Err(error) => IpcError::from(error),
    };
    assert_eq!(error.code, IpcErrorCode::Stack);
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack {
            reason: IpcStackRefusal::StackSubmissionProviderAccountUnavailable,
        })
    );
}

#[tokio::test]
async fn confirm_terminalizes_an_orphaned_dispatching_step_as_uncertain_and_refuses_once() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let id = StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_string());
    let operation = StackOperation {
        id: id.clone(),
        stack_id: StackId::new(STACK_ID.to_string()),
        kind: StackOperationKind::Submit,
        state: StackOperationState::Running,
        steps: vec![StackOperationStep {
            ordinal: 0,
            branch_name: BRANCH.to_string(),
            action: StackStepAction::LeasePush {
                remote_name: "origin".to_string(),
                layer: StackSubmissionLayer {
                    branch_name: BRANCH.to_string(),
                    tip_oid: OID.to_string(),
                    provider_binding: None,
                },
                lease_fence: StackSubmissionRemoteTip::Absent,
            },
            state: StackStepState::Pending,
            resolution: None,
            resolution_detail: None,
        }],
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: 1,
        updated_at_unix_ms: 1,
    };
    let fixture_stack = stack();
    let check_store = Arc::clone(&store);
    let check_id = id.clone();
    let first = tokio::task::spawn_blocking(move || {
        let mut journal = SqlStackOperationJournal::new(
            Arc::clone(&check_store),
            fixture_stack.repository_identity.clone(),
        );
        journal.begin(&operation).unwrap();
        journal.set_step_state(&check_id, 0, StackStepState::Dispatching, 2).unwrap();
        let error =
            terminalize_orphan(&check_store, &fixture_stack.repository_identity, &fixture_stack)
                .unwrap_err();
        IpcError::from(error)
    })
    .await
    .unwrap();
    assert_eq!(first.code, IpcErrorCode::Stack);
    assert_eq!(
        first.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::StackSubmissionInterrupted })
    );
    let stored = store
        .find_stack_operation(
            store::RecordId::parse(id.as_str()).unwrap(),
            "fixture-repository".to_string(),
        )
        .await
        .unwrap()
        .unwrap();
    let terminal = stored_stack_operation_to_dto(stored).unwrap();
    assert!(matches!(terminal.state, StackOperationState::Failed { .. }));
    assert_eq!(terminal.steps.len(), 1);
    assert_eq!(terminal.steps[0].state, StackStepState::Uncertain);
    let retry_store = Arc::clone(&store);
    tokio::task::spawn_blocking(move || {
        terminalize_orphan(&retry_store, "fixture-repository", &stack()).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn confirm_after_restart_terminalizes_a_dispatching_submit_without_resending() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let repo_path = fixture.local.to_str().unwrap().to_string();
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: repo_path.clone(),
            stack_id: stack.id.clone(),
        },
    )
    .await
    .unwrap();
    let id = StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_string());
    let operation = operation_for(&preview, id.clone()).unwrap();
    let store_copy = Arc::clone(&store);
    let identity = stack.repository_identity.clone();
    tokio::task::spawn_blocking(move || {
        let mut journal = SqlStackOperationJournal::new(store_copy, identity);
        journal.begin(&operation).unwrap();
        journal.set_step_state(&id, 0, StackStepState::Dispatching, 2).unwrap();
    })
    .await
    .unwrap();
    let error = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        credentials,
        ConfirmStackSubmissionRequest { repo_path, preview },
        job(7),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::StackSubmissionInterrupted })
    );
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
}

struct NoNetworkCredentials;

impl CredentialSource for NoNetworkCredentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> shared_errors::Result<git_engine::GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

struct NoNetworkRepositories;

impl RepositoryCredentials for NoNetworkRepositories {
    fn for_repository(&self, _repository: &std::path::Path) -> Arc<dyn CredentialSource> {
        Arc::new(NoNetworkCredentials)
    }
}

fn git(path: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn git_fixture_commits_with_signing_enabled_in_repository_config() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    git(directory.path(), &["config", "user.name", "Fixture"]);
    git(directory.path(), &["config", "user.email", "fixture@example.test"]);
    git(directory.path(), &["config", "commit.gpgsign", "true"]);
    std::fs::write(directory.path().join("signed.txt"), "fixture").unwrap();
    git(directory.path(), &["add", "signed.txt"]);
    git(directory.path(), &["commit", "-m", "fixture"]);
    assert_eq!(git(directory.path(), &["log", "-1", "--format=%s"]), "fixture");
}

struct BareRemoteFixture {
    _directory: tempfile::TempDir,
    local: std::path::PathBuf,
    remote: std::path::PathBuf,
    layers: Vec<StackSubmissionLayer>,
}

impl BareRemoteFixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let local = directory.path().join("local");
        let remote = directory.path().join("remote.git");
        std::fs::create_dir(&local).unwrap();
        std::fs::create_dir(&remote).unwrap();
        git(&remote, &["init", "--bare"]);
        git(&local, &["init", "-b", "main"]);
        git(&local, &["config", "user.name", "Fixture"]);
        git(&local, &["config", "user.email", "fixture@example.test"]);
        std::fs::write(local.join("main.txt"), "main\n").unwrap();
        git(&local, &["add", "."]);
        git(&local, &["commit", "-m", "main"]);
        git(&local, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&local, &["push", "origin", "main"]);
        let mut layers = Vec::new();
        for name in ["stack/a", "stack/b", "stack/c"] {
            git(&local, &["checkout", "-b", name]);
            std::fs::write(local.join(format!("{}.txt", name.replace('/', "-"))), name).unwrap();
            git(&local, &["add", "."]);
            git(&local, &["commit", "-m", name]);
            layers.push(StackSubmissionLayer {
                branch_name: name.to_string(),
                tip_oid: git(&local, &["rev-parse", "HEAD"]),
                provider_binding: None,
            });
        }
        git(&local, &["checkout", "main"]);
        Self { _directory: directory, local, remote, layers }
    }

    fn remote_tip(&self, branch: &str) -> Option<String> {
        let output = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(&self.remote)
            .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .output()
            .unwrap();
        if output.status.success() {
            Some(String::from_utf8(output.stdout).unwrap().trim().to_string())
        } else {
            None
        }
    }

    fn advance_second_from_other_clone(&self) -> String {
        let other = self._directory.path().join("other");
        git(
            self._directory.path(),
            &["clone", self.remote.to_str().unwrap(), other.to_str().unwrap()],
        );
        git(&other, &["config", "user.name", "Other"]);
        git(&other, &["config", "user.email", "other@example.test"]);
        git(&other, &["checkout", "-b", "stack/b", "origin/main"]);
        std::fs::write(other.join("other.txt"), "other\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-m", "other advances second"]);
        let oid = git(&other, &["rev-parse", "HEAD"]);
        git(&other, &["push", "origin", "stack/b"]);
        oid
    }
}

fn empty_preview(
    layers: Vec<StackSubmissionLayer>,
    actions: Vec<StackSubmissionAction>,
) -> StackSubmissionPreview {
    StackSubmissionPreview {
        root_branch: None,
        repository_identity: "fixture-repository".to_string(),
        stack_id: StackId::new(STACK_ID.to_string()),
        stack_schema_version: shared_types::STACK_SCHEMA_VERSION,
        trunk_branch: "main".to_string(),
        remote_name: "origin".to_string(),
        layers_bottom_to_top: layers,
        observed_remote_tips: Vec::new(),
        provider_sync_steps: Vec::new(),
        planned_actions: actions,
        provider_projection: shared_types::StackProviderProjection {
            stack_id: StackId::new(STACK_ID.to_string()),
            native_child_by_branch: Default::default(),
            native_chains: Vec::new(),
            base_chains: Vec::new(),
            change_request_bases: Vec::new(),
            unprojected_edges: Vec::new(),
            rejected_overrides: Vec::new(),
        },
    }
}

fn lease_actions(layers: &[StackSubmissionLayer]) -> Vec<StackSubmissionAction> {
    layers
        .iter()
        .map(|layer| StackSubmissionAction::LeasePush {
            layer: layer.clone(),
            lease_fence: StackSubmissionRemoteTip::Absent,
        })
        .collect()
}

#[test]
fn remote_advanced_by_another_clone_stops_with_both_oids_and_no_further_writes() {
    let fixture = BareRemoteFixture::new();
    let other_oid = fixture.advance_second_from_other_clone();
    let actions = lease_actions(&fixture.layers);
    let preview = empty_preview(fixture.layers.clone(), actions.clone());
    let repositories = BoundRepositories::new();
    let context = ActionExecutionContext {
        repo_path: fixture.local.to_str().unwrap(),
        remote_name: "origin",
        preview: &preview,
        repositories: &repositories,
        credentials: &NoNetworkCredentials,
        report_warning: &|warning| dispatch::report_credential_warning(Some(warning)),
        record_created_binding: &|_, _| Ok(()),
    };
    let first = submission_run_action(&actions[0], None, &context).unwrap();
    assert!(matches!(first, ActionResult::Applied));
    let second = submission_run_action(&actions[1], None, &context).unwrap();
    match second {
        ActionResult::Rejected(rejection) => match *rejection {
            StackSubmissionRejection::LeasePush {
                layer,
                lease_fence: StackSubmissionRemoteTip::Absent,
                observed_remote_tip: StackSubmissionRemoteTip::AtOid { oid },
            } => {
                assert_eq!(layer.tip_oid, fixture.layers[1].tip_oid);
                assert_eq!(oid, other_oid);
            }
            _ => panic!("second layer was not rejected with the observed OID"),
        },
        _ => panic!("second layer was not rejected with the observed OID"),
    }
    assert_eq!(fixture.remote_tip("stack/a"), Some(fixture.layers[0].tip_oid.clone()));
    assert_eq!(fixture.remote_tip("stack/b"), Some(other_oid));
    assert_eq!(fixture.remote_tip("stack/c"), None);
}

#[tokio::test]
async fn second_of_three_lease_rejections_reports_the_first_pushed_and_the_third_unattempted() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: fixture.local.to_str().unwrap().to_string(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap();
    let other_oid = fixture.advance_second_from_other_clone();
    let receipt = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        credentials,
        ConfirmStackSubmissionRequest {
            repo_path: fixture.local.to_str().unwrap().to_string(),
            preview,
        },
        job(4),
    )
    .await
    .unwrap();
    match receipt.outcome {
        StackSubmissionOutcome::Rejected {
            first_rejection:
                StackSubmissionRejection::LeasePush {
                    layer,
                    lease_fence: StackSubmissionRemoteTip::Absent,
                    observed_remote_tip: StackSubmissionRemoteTip::AtOid { oid },
                },
            inconsistent_provider_bindings,
            unattempted_actions,
        } => {
            assert_eq!(layer.tip_oid, fixture.layers[1].tip_oid);
            assert_eq!(oid, other_oid);
            assert!(inconsistent_provider_bindings.is_empty());
            assert_eq!(unattempted_actions.len(), 1);
            assert!(
                matches!(&unattempted_actions[0], StackSubmissionAction::LeasePush { layer, .. }
                if layer.branch_name == fixture.layers[2].branch_name)
            );
        }
        _ => panic!("second layer refusal did not return the expected receipt"),
    }
    assert_eq!(fixture.remote_tip("stack/a"), Some(fixture.layers[0].tip_oid.clone()));
    assert_eq!(fixture.remote_tip("stack/b"), Some(other_oid));
    assert_eq!(fixture.remote_tip("stack/c"), None);
}

struct ScriptedProviderTransport {
    replies: std::sync::Mutex<std::collections::VecDeque<providers::transport::TransportResult>>,
    requests: std::sync::Mutex<Vec<(reqwest::Method, String)>>,
    probe: std::sync::Mutex<Option<JournalProbe>>,
    push_remote_switch: std::sync::Mutex<Option<(std::path::PathBuf, std::path::PathBuf)>>,
}

struct JournalProbe {
    store: Arc<store::SqlStore>,
    operation_id: StackOperationId,
    repository_identity: String,
    observed: Arc<std::sync::Mutex<Vec<StackStepState>>>,
}

impl Clone for JournalProbe {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            operation_id: self.operation_id.clone(),
            repository_identity: self.repository_identity.clone(),
            observed: Arc::clone(&self.observed),
        }
    }
}

impl ScriptedProviderTransport {
    fn new(replies: Vec<providers::transport::TransportResult>) -> Arc<Self> {
        Arc::new(Self {
            replies: std::sync::Mutex::new(replies.into()),
            requests: std::sync::Mutex::new(Vec::new()),
            probe: std::sync::Mutex::new(None),
            push_remote_switch: std::sync::Mutex::new(None),
        })
    }

    fn requests(&self) -> Vec<(reqwest::Method, String)> {
        self.requests.lock().unwrap().clone()
    }

    fn probe(&self, probe: JournalProbe) {
        *self.probe.lock().unwrap() = Some(probe);
    }

    fn switch_push_remote_on_next_request(
        &self,
        local: std::path::PathBuf,
        remote: std::path::PathBuf,
    ) {
        *self.push_remote_switch.lock().unwrap() = Some((local, remote));
    }
}

impl providers::transport::HttpTransport for ScriptedProviderTransport {
    fn send(&self, request: reqwest::Request) -> providers::transport::ResponseFuture<'_> {
        Box::pin(async move {
            if let Some((local, remote)) = self.push_remote_switch.lock().unwrap().take() {
                git(&local, &["remote", "set-url", "--push", "origin", remote.to_str().unwrap()]);
            }
            let probe = if request.method() == reqwest::Method::PATCH {
                self.probe.lock().unwrap().clone()
            } else {
                None
            };
            if let Some(probe) = probe {
                let stored = probe
                    .store
                    .find_stack_operation(
                        store::RecordId::parse(probe.operation_id.as_str()).unwrap(),
                        probe.repository_identity,
                    )
                    .await
                    .unwrap()
                    .unwrap();
                let operation = stored_stack_operation_to_dto(stored).unwrap();
                assert!(!operation.steps.is_empty());
                probe.observed.lock().unwrap().push(operation.steps[0].state);
            }
            self.requests
                .lock()
                .unwrap()
                .push((request.method().clone(), request.url().to_string()));
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn provider_response(value: serde_json::Value) -> providers::transport::TransportResult {
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn repository_response() -> providers::transport::TransportResult {
    provider_response(serde_json::json!({
        "id": 42,
        "full_name": "fixture/repository",
        "fork": false,
        "default_branch": "main",
        "html_url": "https://github.com/fixture/repository"
    }))
}

fn pull_response(base: &str) -> providers::transport::TransportResult {
    pull_response_for(base, OID, BRANCH)
}

fn fork_pull_response() -> providers::transport::TransportResult {
    fork_pull_response_for(OID, BRANCH)
}

fn fork_pull_response_for(head_oid: &str, branch: &str) -> providers::transport::TransportResult {
    provider_response(serde_json::json!({
        "id": 1, "number": 1, "title": "fixture", "body": "fixture",
        "state": "open", "draft": false, "user": { "login": "fixture" },
        "head": { "repo": { "id": 99, "full_name": "fork/repository" }, "ref": branch, "sha": head_oid },
        "base": { "repo": { "id": 42, "full_name": "fixture/repository" }, "ref": "main", "sha": OID },
        "html_url": "https://github.com/fixture/repository/pull/1",
        "created_at": "2026-09-20T12:00:00Z",
        "updated_at": "2026-09-20T12:00:00Z"
    }))
}

fn fork_observation_replies(
    head_oid: &str,
    branch: &str,
) -> Vec<providers::transport::TransportResult> {
    vec![
        repository_response(),
        fork_pull_response_for(head_oid, branch),
        repository_response(),
        provider_response(serde_json::json!([])),
    ]
}

fn deleted_fork_pull_response() -> providers::transport::TransportResult {
    provider_response(serde_json::json!({
        "id": 1, "number": 1, "title": "fixture", "body": "fixture",
        "state": "closed", "draft": false, "user": { "login": "fixture" },
        "head": { "repo": null, "ref": BRANCH, "sha": OID },
        "base": { "repo": { "id": 42, "full_name": "fixture/repository" }, "ref": "main", "sha": OID },
        "html_url": "https://github.com/fixture/repository/pull/1",
        "created_at": "2026-09-20T12:00:00Z",
        "updated_at": "2026-09-20T12:00:00Z"
    }))
}

fn second_fork_pull_response() -> providers::transport::TransportResult {
    provider_response(serde_json::json!({
        "id": 2, "number": 2, "title": "fixture", "body": "fixture",
        "state": "open", "draft": false, "user": { "login": "fixture" },
        "head": { "repo": { "id": 99, "full_name": "fork/repository" }, "ref": "stack/two", "sha": OID },
        "base": { "repo": { "id": 42, "full_name": "fixture/repository" }, "ref": "main", "sha": OID },
        "html_url": "https://github.com/fixture/repository/pull/2",
        "created_at": "2026-09-20T12:00:00Z",
        "updated_at": "2026-09-20T12:00:00Z"
    }))
}

fn pull_response_for(
    base: &str,
    head_oid: &str,
    branch: &str,
) -> providers::transport::TransportResult {
    provider_response(serde_json::json!({
        "id": 1, "number": 1, "title": "fixture", "body": "fixture",
        "state": "open", "draft": false, "user": { "login": "fixture" },
        "head": { "repo": { "id": 42, "full_name": "fixture/repository" }, "ref": branch, "sha": head_oid },
        "base": { "repo": { "id": 42, "full_name": "fixture/repository" }, "ref": base, "sha": OID },
        "html_url": "https://github.com/fixture/repository/pull/1",
        "created_at": "2026-09-20T12:00:00Z",
        "updated_at": "2026-09-20T12:00:00Z"
    }))
}

fn scripted_repositories_with_connection(
    transport: Arc<ScriptedProviderTransport>,
) -> (BoundRepositories, Arc<Connection>) {
    use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as DomainProviderKind,
    };
    use providers::github::GithubAdapter;
    use providers::transport::{ApiClient, origin::InstanceOrigin};
    use shared_types::provider::{ProviderAccount, ProviderDeployment};

    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let scope = AccountScope::new(
        ProviderInstance::new(DomainProviderKind::GitHub, Deployment::Cloud, api.clone(), web),
        AccountId::new("fixture-account").unwrap(),
    );
    let credential = BoundCredential::new(
        scope.clone(),
        api,
        AuthScheme::default_for(DomainProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let adapter = Adapter::GitHub(
        GithubAdapter::new(ApiClient::new(credential, transport).unwrap()).unwrap(),
    );
    let connection = Arc::new(Connection::new(
        ProviderAccount {
            connection_id: scope.id(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "fixture-account".to_string(),
            login: "fixture".to_string(),
            api_origin: "https://api.github.com".to_string(),
            web_origin: "https://github.com".to_string(),
            server_version: None,
        },
        adapter,
        true,
    ));
    let key = ProviderRepositoryKey {
        provider: ProviderKind::GitHub,
        remote_repository_id: REMOTE_ID.to_string(),
    };
    let identity = RepositoryIdentity::new(
        scope,
        RemoteRepositoryId::new(REMOTE_ID).unwrap(),
        RepositoryLocator::parse("fixture/repository").unwrap(),
    );
    let repositories = BTreeMap::from([(
        (ACCOUNT_ID.to_string(), key),
        BoundRepository {
            connection: connection.clone(),
            identity,
            host: "github.com".to_string(),
            full_path: "fixture/repository".to_string(),
        },
    )]);
    (repositories, connection)
}

fn scripted_repositories(transport: Arc<ScriptedProviderTransport>) -> BoundRepositories {
    scripted_repositories_with_connection(transport).0
}

#[test]
fn remote_selection_uses_origin_for_unbound_stacks() {
    let fixture = BareRemoteFixture::new();
    git(&fixture.local, &["remote", "add", "backup", "/tmp/backup.git"]);
    let selected = submission_push_remote(
        fixture.local.to_str().unwrap(),
        &fixture_stack(&fixture),
        &BTreeMap::new(),
    )
    .unwrap();
    assert_eq!(selected, "origin");
}

#[test]
fn bound_remote_selection_checks_the_push_endpoint_and_rejects_bad_siblings() {
    let fixture = BareRemoteFixture::new();
    let transport = ScriptedProviderTransport::new(Vec::new());
    let repositories = scripted_repositories(transport);
    git(
        &fixture.local,
        &["remote", "set-url", "origin", "https://github.com/fixture/repository.git"],
    );
    git(&fixture.local, &["remote", "add", "backup", "/tmp/backup.git"]);
    let stack = fixture_stack(&fixture);
    let error =
        submission_push_remote(fixture.local.to_str().unwrap(), &stack, &repositories).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
    git(
        &fixture.local,
        &["remote", "set-url", "backup", "https://github.com/other/repository.git"],
    );
    assert_eq!(
        submission_push_remote(fixture.local.to_str().unwrap(), &stack, &repositories).unwrap(),
        "origin"
    );
    git(
        &fixture.local,
        &["remote", "set-url", "--push", "origin", fixture.remote.to_str().unwrap()],
    );
    let error =
        submission_push_remote(fixture.local.to_str().unwrap(), &stack, &repositories).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn bound_remote_selection_propagates_malformed_push_url() {
    let fixture = BareRemoteFixture::new();
    let repositories = scripted_repositories(ScriptedProviderTransport::new(Vec::new()));
    git(
        &fixture.local,
        &["remote", "set-url", "origin", "https://github.com/fixture/repository.git"],
    );
    git(&fixture.local, &["remote", "add", "backup", "/tmp/backup.git"]);
    git(&fixture.local, &["remote", "set-url", "--push", "backup", "https://github.com/"]);
    let result = submission_push_remote(
        fixture.local.to_str().unwrap(),
        &fixture_stack(&fixture),
        &repositories,
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn observed_state_refuses_a_binding_whose_fork_origin_disagrees_with_the_provider() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        pull_response("main"),
        repository_response(),
        provider_response(serde_json::json!([])),
    ]);
    let repositories = scripted_repositories(Arc::clone(&transport));
    let mut fork_stack = stack();
    let binding = fork_stack.nodes[0].provider_binding.as_mut().unwrap();
    binding.source_repository_id = Some(FORK_SOURCE_ID.to_string());

    let error =
        submission_observed_and_enriched_stack(&fork_stack, &repositories).await.unwrap_err();

    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
    let requests = transport.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|(method, _)| *method == reqwest::Method::GET));
}

#[tokio::test]
async fn observed_fork_change_request_is_read_only_until_mutation_persists_it() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        fork_pull_response(),
        repository_response(),
        provider_response(serde_json::json!([])),
    ]);
    let repositories = scripted_repositories(Arc::clone(&transport));
    let fixture_stack = stack();
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&fixture_stack, 1, 1).unwrap())
        .await
        .unwrap();
    let (enriched, observed) =
        submission_observed_and_enriched_stack(&fixture_stack, &repositories).await.unwrap();
    assert_eq!(enriched.nodes.len(), 1);
    assert_eq!(observed.change_requests.len(), 1);
    assert_eq!(
        enriched.nodes[0].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
    let before_confirm = store
        .load_stack_with_import(STACK_ID.to_string(), fixture_stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before_confirm.stack.nodes.len(), 1);
    assert_eq!(
        before_confirm.stack.nodes[0].provider_binding.as_ref().unwrap().source_repository_id,
        None
    );
    gitvane_core::stack_submission_sources::persist_observed_sources(
        &store,
        &fixture_stack,
        &enriched,
        stack_with_import_to_dto,
        2,
    )
    .await
    .unwrap();
    let saved = store
        .load_stack_with_import(STACK_ID.to_string(), fixture_stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.stack.nodes.len(), 1);
    assert_eq!(
        saved.stack.nodes[0].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
    assert_eq!(transport.requests().len(), 4);
}

#[tokio::test]
async fn deleted_fork_source_does_not_block_the_other_stack_nodes() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        deleted_fork_pull_response(),
        repository_response(),
        second_fork_pull_response(),
        repository_response(),
        provider_response(serde_json::json!([])),
    ]);
    let repositories = scripted_repositories(Arc::clone(&transport));
    let mut fixture_stack = stack();
    let first_binding = fixture_stack.nodes[0].provider_binding.as_mut().unwrap();
    first_binding.state = ProviderRequestState::Closed;
    first_binding.source_repository_id = Some(FORK_SOURCE_ID.to_string());
    let mut second = fixture_stack.nodes[0].clone();
    second.branch_name = "stack/two".to_string();
    let second_binding = second.provider_binding.as_mut().unwrap();
    second_binding.change_request_number = 2;
    second_binding.state = ProviderRequestState::Open;
    second_binding.source_repository_id = None;
    fixture_stack.nodes.push(second);

    let (enriched, observed) =
        submission_observed_and_enriched_stack(&fixture_stack, &repositories).await.unwrap();

    assert_eq!(enriched.nodes.len(), 2);
    assert_eq!(observed.change_requests.len(), 2);
    assert_eq!(
        enriched.nodes[0].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
    assert_eq!(
        enriched.nodes[1].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
    assert_eq!(transport.requests().len(), 6);
}

#[tokio::test]
async fn gitlab_fork_source_project_persists_on_the_stack_binding() {
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as DomainKind,
        RepositoryIdentity, RepositoryLocator,
    };
    use providers::transport::origin::InstanceOrigin;

    let origin = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance =
        ProviderInstance::new(DomainKind::GitLab, Deployment::Cloud, origin.clone(), origin);
    let repository = RepositoryIdentity::new(
        AccountScope::new(instance.clone(), AccountId::new(ACCOUNT_ID).unwrap()),
        RemoteRepositoryId::new(REMOTE_ID).unwrap(),
        RepositoryLocator::parse("fixture/repository").unwrap(),
    );
    let request = providers::gitlab::parse_change_request(
        &serde_json::json!({
            "id": 1, "iid": 1, "title": "fixture", "description": "fixture",
            "state": "opened", "draft": false, "author": { "username": "fixture" },
            "source_project_id": 99, "target_project_id": 42,
            "source_branch": BRANCH, "target_branch": "main", "sha": OID,
            "web_url": "https://gitlab.com/fixture/repository/-/merge_requests/1",
            "created_at": "2026-09-20T12:00:00Z",
            "updated_at": "2026-09-20T12:00:00Z"
        }),
        &instance,
        &repository,
    )
    .unwrap();
    let mut fixture_stack = stack();
    fixture_stack.nodes[0].provider_binding.as_mut().unwrap().provider = ProviderKind::GitLab;
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&fixture_stack, 1, 1).unwrap())
        .await
        .unwrap();
    let mut missing_source = request.clone();
    missing_source.source.repository_id = None;
    let unavailable = gitvane_core::stack_submission_sources::enrich_observed_sources(
        &fixture_stack,
        &[(BRANCH.to_string(), missing_source)],
    )
    .unwrap();
    assert_eq!(unavailable.nodes.len(), 1);
    assert_eq!(unavailable.nodes[0].provider_binding.as_ref().unwrap().source_repository_id, None);
    let enriched = gitvane_core::stack_submission_sources::enrich_observed_sources(
        &fixture_stack,
        &[(BRANCH.to_string(), request)],
    )
    .unwrap();
    gitvane_core::stack_submission_sources::persist_observed_sources(
        &store,
        &fixture_stack,
        &enriched,
        stack_with_import_to_dto,
        2,
    )
    .await
    .unwrap();
    assert_eq!(enriched.nodes.len(), 1);
    let saved = store
        .load_stack_with_import(STACK_ID.to_string(), fixture_stack.repository_identity)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.stack.nodes.len(), 1);
    assert_eq!(
        saved.stack.nodes[0].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
}

#[tokio::test]
async fn provider_readback_mismatch_is_uncertain_after_the_patch() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        pull_response("main"),
        repository_response(),
        provider_response(serde_json::json!({})),
        repository_response(),
        pull_response("main"),
    ]);
    let repositories = scripted_repositories(Arc::clone(&transport));
    let binding = stack().nodes[0].provider_binding.clone().unwrap();
    let action = StackSubmissionAction::RetargetBase {
        branch_name: BRANCH.to_string(),
        binding: binding.clone(),
        projected_base: shared_types::StackProjectedBase {
            branch_name: BRANCH.to_string(),
            target_branch: "stack/parent".to_string(),
        },
    };
    let preview = empty_preview(
        vec![StackSubmissionLayer {
            branch_name: BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: Some(binding.clone()),
        }],
        vec![action.clone()],
    );
    let result = tokio::task::spawn_blocking(move || {
        submission_run_action(
            &action,
            None,
            &ActionExecutionContext {
                repo_path: "unused",
                remote_name: "origin",
                preview: &preview,
                repositories: &repositories,
                credentials: &NoNetworkCredentials,
                report_warning: &|warning| dispatch::report_credential_warning(Some(warning)),
                record_created_binding: &|_, _| Ok(()),
            },
        )
        .unwrap()
    })
    .await
    .unwrap();
    assert!(matches!(result, ActionResult::Uncertain));
    let requests = transport.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests.iter().filter(|(method, _)| *method == reqwest::Method::PATCH).count(), 1);
}

#[test]
fn provider_refusals_and_unknown_delivery_have_distinct_receipts() {
    let action = StackSubmissionAction::LeasePush {
        layer: StackSubmissionLayer {
            branch_name: BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    };
    let rejected_errors = [
        Error::ProviderResponse {
            provider: "github".to_string(),
            status_code: 422,
            detail: "refused".to_string(),
        }
        .with_dispatch_phase(DispatchPhase::PostSend),
        Error::RateLimited {
            provider: "github".to_string(),
            detail: "limited".to_string(),
            reset_at: None,
        }
        .with_dispatch_phase(DispatchPhase::PostSend),
        Error::Validation { reason: "preflight".to_string() }
            .with_dispatch_phase(DispatchPhase::PreSend),
    ];
    assert!(!rejected_errors.is_empty());
    for error in rejected_errors {
        assert!(matches!(
            provider_outcome::<()>(Err(error), &action),
            ActionResult::Rejected(rejection)
                if matches!(*rejection, StackSubmissionRejection::Provider { .. })
        ));
    }
    let uncertain = Error::ProviderResponse {
        provider: "github".to_string(),
        status_code: 503,
        detail: "unavailable".to_string(),
    }
    .with_dispatch_phase(DispatchPhase::PostSend);
    assert!(matches!(provider_outcome::<()>(Err(uncertain), &action), ActionResult::Uncertain));
}

fn fixture_stack(fixture: &BareRemoteFixture) -> Stack {
    let main_oid = git(&fixture.local, &["rev-parse", "main"]);
    let identity = git_engine::repository_identity(fixture.local.to_str().unwrap()).unwrap();
    let parents = [main_oid, fixture.layers[0].tip_oid.clone(), fixture.layers[1].tip_oid.clone()];
    let parent_names = ["main", "stack/a", "stack/b"];
    let edges = fixture
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| shared_types::StackEdge {
            child_branch: layer.branch_name.clone(),
            parent_branch: parent_names[index].to_string(),
            fork_oid: parents[index].clone(),
            primary: true,
        })
        .collect();
    Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: identity.to_str().unwrap().to_string(),
        trunk_branch: "main".to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: fixture
            .layers
            .iter()
            .map(|layer| StackNode {
                branch_name: layer.branch_name.clone(),
                tip_oid: layer.tip_oid.clone(),
                provider_binding: None,
            })
            .collect(),
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

async fn prepared_fixture() -> (
    BareRemoteFixture,
    Arc<store::SqlStore>,
    Arc<ProviderService>,
    Arc<dyn RepositoryCredentials>,
    Stack,
) {
    let fixture = BareRemoteFixture::new();
    if crate::desktop_workers::current().is_err() {
        let _ = crate::desktop_workers::initialize();
    }
    crate::desktop_workers::current().unwrap();
    let admission = dispatch::repository_identity_from_directory(&fixture.local).unwrap();
    dispatch::grant_repository_to_scope(
        admission,
        &fixture.local,
        dispatch::GrantSource::UserDialog,
    )
    .unwrap();
    let stack = fixture_stack(&fixture);
    let store = Arc::new(store::open_app_sql_store(fixture._directory.path()).unwrap());
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 1).unwrap())
        .await
        .unwrap();
    let provider = Arc::new(ProviderService::new(Arc::clone(&store), Arc::clone(&store)).unwrap());
    let credentials: Arc<dyn RepositoryCredentials> = Arc::new(NoNetworkRepositories);
    (fixture, store, provider, credentials, stack)
}

async fn prepared_bound_fork_fixture() -> (
    BareRemoteFixture,
    Arc<store::SqlStore>,
    Arc<ProviderService>,
    Arc<dyn RepositoryCredentials>,
    Stack,
    Arc<ScriptedProviderTransport>,
) {
    let (fixture, store, provider, credentials, mut stack) = prepared_fixture().await;
    let bottom = &fixture.layers[0];
    let transport = ScriptedProviderTransport::new(
        (0..BOUND_FORK_OBSERVATION_ROUNDS)
            .flat_map(|_| fork_observation_replies(&bottom.tip_oid, &bottom.branch_name))
            .collect(),
    );
    let (_, connection) = scripted_repositories_with_connection(Arc::clone(&transport));
    let account_id = store::RecordId::generate().unwrap();
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").unwrap(),
            origin: format!("https://{}:443", "github.com"),
            remote_account_id: "fixture-account".to_string(),
            credential_reference: store::CredentialReference::parse("keychain:fixture").unwrap(),
            login: Some("fixture".to_string()),
        })
        .await
        .unwrap();
    store
        .upsert_provider_repository(store::ProviderRepositoryRecord {
            id: store::RecordId::generate().unwrap(),
            provider_account_id: account_id.clone(),
            remote_repository_id: REMOTE_ID.to_string(),
            display_name: "repository".to_string(),
            full_path: "fixture/repository".to_string(),
        })
        .await
        .unwrap();
    stack.nodes[0].provider_binding = Some(StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: account_id.as_str().to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        source_repository_id: None,
        change_request_number: 1,
        last_seen_head_oid: bottom.tip_oid.clone(),
        target_branch: "main".to_string(),
        state: ProviderRequestState::Open,
    });
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 2).unwrap())
        .await
        .unwrap();
    provider.install_test_connection(connection, account_id).await;
    git(&fixture.local, &["remote", "set-url", "--push", "origin", BOUND_FORK_PUSH_URL]);
    transport.switch_push_remote_on_next_request(fixture.local.clone(), fixture.remote.clone());
    (fixture, store, provider, credentials, stack, transport)
}

#[tokio::test]
async fn bound_fork_preview_does_not_persist_and_confirm_persists_observed_source() {
    let (fixture, store, provider, credentials, stack, transport) =
        prepared_bound_fork_fixture().await;
    let repo_path = fixture.local.to_str().unwrap().to_string();
    let before_preview = store
        .load_stack_with_import(STACK_ID.to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: repo_path.clone(),
            stack_id: stack.id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(transport.requests().len(), FORK_OBSERVATION_REQUEST_COUNT);
    assert!(!fixture.layers.is_empty());
    assert_eq!(preview.layers_bottom_to_top.len(), fixture.layers.len());
    assert_eq!(
        preview.layers_bottom_to_top[0]
            .provider_binding
            .as_ref()
            .unwrap()
            .source_repository_id
            .as_deref(),
        Some(FORK_SOURCE_ID)
    );
    assert_eq!(preview.planned_actions.len(), fixture.layers.len());
    let after_preview = store
        .load_stack_with_import(STACK_ID.to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_preview, before_preview);
    assert_eq!(after_preview.stack.nodes.len(), fixture.layers.len());
    assert_eq!(
        after_preview.stack.nodes[0].provider_binding.as_ref().unwrap().source_repository_id,
        None
    );
    git(&fixture.local, &["remote", "set-url", "--push", "origin", BOUND_FORK_PUSH_URL]);
    transport.switch_push_remote_on_next_request(fixture.local.clone(), fixture.remote.clone());
    let receipt = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        credentials,
        ConfirmStackSubmissionRequest { repo_path, preview },
        job(8),
    )
    .await
    .unwrap();
    assert_eq!(receipt.outcome, StackSubmissionOutcome::Completed);
    let saved = store
        .load_stack_with_import(STACK_ID.to_string(), stack.repository_identity)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.stack.nodes.len(), fixture.layers.len());
    assert_eq!(
        saved.stack.nodes[0].provider_binding.as_ref().unwrap().source_repository_id.as_deref(),
        Some(FORK_SOURCE_ID)
    );
    assert_eq!(
        transport.requests().len(),
        FORK_OBSERVATION_REQUEST_COUNT * BOUND_FORK_OBSERVATION_ROUNDS
    );
}

fn job(sequence: u32) -> JobId {
    JobId { query_key: format!("ngg-235-stack-submission-{sequence}"), sequence }
}

#[tokio::test]
async fn preview_performs_no_push_and_no_provider_write() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: fixture.local.to_str().unwrap().to_string(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap();
    assert_eq!(preview.planned_actions.len(), 3);
    assert!(
        preview
            .planned_actions
            .iter()
            .all(|action| matches!(action, StackSubmissionAction::LeasePush { .. }))
    );
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
}

#[tokio::test]
async fn reconfirm_after_store_reopen_does_not_push_a_layer_twice() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let repo_path = fixture.local.to_str().unwrap().to_string();
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: repo_path.clone(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap();
    let first = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        Arc::clone(&credentials),
        ConfirmStackSubmissionRequest { repo_path: repo_path.clone(), preview: preview.clone() },
        job(5),
    )
    .await
    .unwrap();
    assert_eq!(first.outcome, StackSubmissionOutcome::Completed);
    drop(store);
    let reopened = Arc::new(store::open_app_sql_store(fixture._directory.path()).unwrap());
    let provider =
        Arc::new(ProviderService::new(Arc::clone(&reopened), Arc::clone(&reopened)).unwrap());
    let second = confirm_stack_submission_impl(
        None,
        Arc::clone(&reopened),
        provider,
        credentials,
        ConfirmStackSubmissionRequest { repo_path, preview },
        job(6),
    )
    .await
    .unwrap();
    assert_eq!(second.outcome, StackSubmissionOutcome::Completed);
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), Some(layer.tip_oid.clone()));
    }
}

#[tokio::test]
async fn successful_bound_lease_persists_the_new_provider_head() {
    let (fixture, store, _provider, _credentials, mut stack) = prepared_fixture().await;
    let top = fixture.layers[2].clone();
    let binding = StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT_ID.to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        source_repository_id: None,
        change_request_number: 1,
        last_seen_head_oid: OID.to_string(),
        target_branch: "main".to_string(),
        state: ProviderRequestState::Open,
    };
    stack.nodes[2].provider_binding = Some(binding.clone());
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 2).unwrap())
        .await
        .unwrap();
    let layer = StackSubmissionLayer { provider_binding: Some(binding), ..top.clone() };
    let store_copy = Arc::clone(&store);
    let identity = stack.repository_identity.clone();
    tokio::task::spawn_blocking(move || {
        record_pushed_binding(&store_copy, &identity, &stack, &layer).unwrap();
    })
    .await
    .unwrap();
    let stored = store
        .load_stack(STACK_ID.to_string(), fixture_stack(&fixture).repository_identity)
        .await
        .unwrap()
        .unwrap();
    let binding = stored.nodes[2].provider_binding.as_ref().unwrap();
    assert_eq!(binding.last_seen_head_oid.as_str(), top.tip_oid);
}

#[tokio::test]
async fn confirm_refuses_a_stale_preview_without_any_write() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: fixture.local.to_str().unwrap().to_string(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap();
    git(&fixture.local, &["checkout", "stack/a"]);
    std::fs::write(fixture.local.join("stale.txt"), "stale\n").unwrap();
    git(&fixture.local, &["add", "."]);
    git(&fixture.local, &["commit", "-m", "stale preview"]);
    git(&fixture.local, &["checkout", "main"]);
    let error = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        credentials,
        ConfirmStackSubmissionRequest {
            repo_path: fixture.local.to_str().unwrap().to_string(),
            preview,
        },
        job(1),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Stack);
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::StackSubmissionPreviewStale })
    );
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
}

#[tokio::test]
async fn bound_submission_refuses_a_local_push_remote_before_dispatch() {
    let (fixture, store, provider, credentials, mut stack) = prepared_fixture().await;
    let top = fixture.layers[2].clone();
    let transport = ScriptedProviderTransport::new(Vec::new());
    let (_, connection) = scripted_repositories_with_connection(Arc::clone(&transport));
    let account_id = store::RecordId::generate().unwrap();
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").unwrap(),
            origin: format!("https://{}:443", "github.com"),
            remote_account_id: "fixture-account".to_string(),
            credential_reference: store::CredentialReference::parse("keychain:fixture").unwrap(),
            login: Some("fixture".to_string()),
        })
        .await
        .unwrap();
    store
        .upsert_provider_repository(store::ProviderRepositoryRecord {
            id: store::RecordId::generate().unwrap(),
            provider_account_id: account_id.clone(),
            remote_repository_id: REMOTE_ID.to_string(),
            display_name: "repository".to_string(),
            full_path: "fixture/repository".to_string(),
        })
        .await
        .unwrap();
    stack.nodes[2].provider_binding = Some(StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: account_id.as_str().to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        source_repository_id: None,
        change_request_number: 1,
        last_seen_head_oid: top.tip_oid,
        target_branch: "main".to_string(),
        state: ProviderRequestState::Open,
    });
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 2).unwrap())
        .await
        .unwrap();
    provider.install_test_connection(connection, account_id).await;
    let error = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: fixture.local.to_str().unwrap().to_string(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Validation);
    assert!(transport.requests().is_empty());
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
}

fn provider_status(status: reqwest::StatusCode) -> providers::transport::TransportResult {
    Ok(providers::transport::HttpResponse {
        status,
        headers: reqwest::header::HeaderMap::new(),
        body: b"{}".to_vec(),
    })
}

fn retarget_action() -> (StackSubmissionAction, StackSubmissionPreview) {
    let binding = stack().nodes[0].provider_binding.clone().unwrap();
    let action = StackSubmissionAction::RetargetBase {
        branch_name: BRANCH.to_string(),
        binding: binding.clone(),
        projected_base: shared_types::StackProjectedBase {
            branch_name: BRANCH.to_string(),
            target_branch: "stack/parent".to_string(),
        },
    };
    let preview = empty_preview(
        vec![StackSubmissionLayer {
            branch_name: BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: Some(binding),
        }],
        vec![action.clone()],
    );
    (action, preview)
}

async fn journaled_provider_action(
    transport: Arc<ScriptedProviderTransport>,
) -> (ActionResult, StackOperation, Vec<StackStepState>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let (action, preview) = retarget_action();
    let repositories = scripted_repositories(Arc::clone(&transport));
    let operation_id =
        StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_string());
    let operation = operation_for(&preview, operation_id.clone()).unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    transport.probe(JournalProbe {
        store: Arc::clone(&store),
        operation_id: operation_id.clone(),
        repository_identity: preview.repository_identity.clone(),
        observed: Arc::clone(&observed),
    });
    let execute_store = Arc::clone(&store);
    let stored_operation_id = operation_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut journal =
            SqlStackOperationJournal::new(execute_store, preview.repository_identity.clone());
        journal.begin(&operation).unwrap();
        let result = execute_submission_action(
            &mut journal,
            &operation_id,
            0,
            &action,
            None,
            &ActionExecutionContext {
                repo_path: "unused",
                remote_name: "origin",
                preview: &preview,
                repositories: &repositories,
                credentials: &NoNetworkCredentials,
                report_warning: &|warning| eprintln!("{warning}"),
                record_created_binding: &|_, _| Ok(()),
            },
        )
        .unwrap();
        if matches!(&result, ActionResult::Uncertain) {
            journal
                .transition(
                    &operation_id,
                    &StackOperationState::Failed { detail: SUBMISSION_UNCERTAIN.to_string() },
                    now_unix_ms().unwrap(),
                )
                .unwrap();
        }
        result
    })
    .await
    .unwrap();
    let stored = store
        .find_stack_operation(
            store::RecordId::parse(stored_operation_id.as_str()).unwrap(),
            "fixture-repository".to_string(),
        )
        .await
        .unwrap()
        .unwrap();
    let operation = stored_stack_operation_to_dto(stored).unwrap();
    let states = observed.lock().unwrap().clone();
    (result, operation, states)
}

#[tokio::test]
async fn provider_uncertain_write_journals_uncertain_and_stops() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        pull_response("main"),
        repository_response(),
        provider_status(reqwest::StatusCode::BAD_GATEWAY),
    ]);
    let (result, operation, states) = journaled_provider_action(Arc::clone(&transport)).await;
    assert!(matches!(result, ActionResult::Uncertain));
    assert_eq!(states, vec![StackStepState::Dispatching]);
    assert_eq!(operation.steps.len(), 1);
    assert_eq!(operation.steps[0].state, StackStepState::Uncertain);
    assert!(matches!(operation.state, StackOperationState::Failed { .. }));
    let requests = transport.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests.iter().filter(|(method, _)| *method == reqwest::Method::PATCH).count(), 1);
}

#[tokio::test]
async fn every_write_is_journaled_dispatching_before_it_is_sent() {
    let transport = ScriptedProviderTransport::new(vec![
        repository_response(),
        pull_response("main"),
        repository_response(),
        provider_response(serde_json::json!({})),
        repository_response(),
        pull_response("stack/parent"),
    ]);
    let (result, operation, states) = journaled_provider_action(Arc::clone(&transport)).await;
    assert!(matches!(result, ActionResult::Applied));
    assert_eq!(states, vec![StackStepState::Dispatching]);
    assert_eq!(operation.steps.len(), 1);
    assert_eq!(operation.steps[0].state, StackStepState::Applied);
    assert_eq!(
        transport.requests().iter().filter(|(method, _)| *method == reqwest::Method::PATCH).count(),
        1
    );
}

#[cfg(unix)]
const LEASE_CHILD_PATH: &str = "NGG235_SUBMISSION_LEASE_CHILD_PATH";
#[cfg(unix)]
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";

#[cfg(unix)]
struct LeaseChild(std::process::Child);

#[cfg(unix)]
impl Drop for LeaseChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
fn hold_child_lease(path: &std::path::Path) {
    use agents::{
        LeaseId, RepositoryLeaseAcquire, RepositoryLeaseBackend, RepositoryLeaseHolder,
        RepositoryLeasePermit,
    };
    use std::io::{Read, Write};
    use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
    use workspace_runtime::repository_scope::RepositoryScope;

    let scope = Arc::new(RepositoryScope::default());
    let identity = dispatch::repository_identity_from_directory(path).unwrap();
    scope.grant_repository_identity(identity, path, dispatch::GrantSource::UserDialog).unwrap();
    let backend =
        RepositoryLocalLeaseBackend::new(Arc::clone(&scope), Arc::new(scope.admit(path).unwrap()))
            .unwrap();
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(LEASE_ID).unwrap(),
        "fixture".to_string(),
        "submission".to_string(),
    )
    .unwrap();
    let request = RepositoryLeaseAcquire::new(
        git_engine::repository_identity(path.to_str().unwrap()).unwrap(),
        path.to_path_buf(),
        holder,
    )
    .unwrap();
    let permit = backend.try_acquire(request).unwrap();
    println!("ready");
    std::io::stdout().flush().unwrap();
    let mut release = [0];
    std::io::stdin().read_exact(&mut release).unwrap();
    permit.release().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn confirm_refuses_while_another_process_holds_the_repository_lease() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    if let Some(path) = std::env::var_os(LEASE_CHILD_PATH) {
        hold_child_lease(std::path::Path::new(&path));
        return;
    }
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            root_branch: None,
            repo_path: fixture.local.to_str().unwrap().to_string(),
            stack_id: stack.id,
        },
    )
    .await
    .unwrap();
    let path = fixture.local.canonicalize().unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .arg("confirm_refuses_while_another_process_holds_the_repository_lease")
        .arg("--nocapture")
        .env(LEASE_CHILD_PATH, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = LeaseChild(child);
    let stdout = child.0.stdout.take().unwrap();
    let mut reader = std::io::BufReader::new(stdout);
    let mut ready = String::new();
    while reader.read_line(&mut ready).unwrap() > 0 {
        if ready.contains("ready") {
            break;
        }
        ready.clear();
    }
    assert!(ready.contains("ready"));
    let error = confirm_stack_submission_impl(
        None,
        store,
        provider,
        credentials,
        ConfirmStackSubmissionRequest {
            repo_path: fixture.local.to_str().unwrap().to_string(),
            preview,
        },
        job(3),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::WorktreeOccupiedByAgent);
    assert!(!fixture.layers.is_empty());
    for layer in &fixture.layers {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
    child.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    assert!(child.0.wait().unwrap().success());
}

async fn uncertain_push_fixture()
-> (BareRemoteFixture, Arc<store::SqlStore>, Arc<dyn RepositoryCredentials>, StackOperationId) {
    let (fixture, store, _provider, credentials, stack) = prepared_fixture().await;
    assert!(fixture.layers.len() >= 2);
    git(&fixture.local, &["push", "origin", &fixture.layers[0].branch_name]);
    let id = StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_string());
    let operation = StackOperation {
        id: id.clone(),
        stack_id: stack.id,
        kind: StackOperationKind::Submit,
        state: StackOperationState::Running,
        steps: vec![
            StackOperationStep {
                ordinal: 0,
                branch_name: fixture.layers[0].branch_name.clone(),
                action: StackStepAction::LeasePush {
                    remote_name: "origin".to_string(),
                    layer: fixture.layers[0].clone(),
                    lease_fence: StackSubmissionRemoteTip::Absent,
                },
                state: StackStepState::Applied,
                resolution: None,
                resolution_detail: None,
            },
            StackOperationStep {
                ordinal: 1,
                branch_name: fixture.layers[1].branch_name.clone(),
                action: StackStepAction::LeasePush {
                    remote_name: "origin".to_string(),
                    layer: fixture.layers[1].clone(),
                    lease_fence: StackSubmissionRemoteTip::Absent,
                },
                state: StackStepState::Uncertain,
                resolution: None,
                resolution_detail: None,
            },
        ],
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: 1,
        updated_at_unix_ms: 1,
    };
    let record = gitvane_core::stack_convert::stack_operation_to_stored(
        &operation,
        stack.repository_identity.clone(),
    )
    .unwrap();
    store.begin_stack_operation(record).await.unwrap();
    store
        .transition_stack_operation_state(
            store::RecordId::parse(id.as_str()).unwrap(),
            stack.repository_identity,
            gitvane_core::stack_convert::stack_operation_state_to_stored(
                &StackOperationState::Failed { detail: "uncertain delivery".to_string() },
            ),
            2,
        )
        .await
        .unwrap();
    (fixture, store, credentials, id)
}

async fn recovered_push_state(
    fixture: &BareRemoteFixture,
    store: Arc<store::SqlStore>,
    credentials: Arc<dyn RepositoryCredentials>,
    id: &StackOperationId,
) -> StackOperation {
    crate::stack_commands::recover_uncertain_stack_submission_impl(
        None,
        store,
        credentials,
        fixture.local.to_str().unwrap().to_string(),
        id.as_str().to_string(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn uncertain_push_recovery_records_applied_and_is_idempotent() {
    let (fixture, store, credentials, id) = uncertain_push_fixture().await;
    git(&fixture.local, &["push", "origin", &fixture.layers[1].branch_name]);
    let recovered =
        recovered_push_state(&fixture, Arc::clone(&store), Arc::clone(&credentials), &id).await;
    assert_eq!(recovered.steps.len(), 2);
    assert_eq!(recovered.steps[0].state, StackStepState::Applied);
    assert_eq!(recovered.steps[1].state, StackStepState::Applied);
    let repeated = recovered_push_state(&fixture, store, credentials, &id).await;
    assert_eq!(repeated.steps.len(), 2);
    assert_eq!(repeated.steps[0].state, StackStepState::Applied);
    assert_eq!(repeated.steps[1].state, StackStepState::Applied);
}

#[tokio::test]
async fn uncertain_push_recovery_records_not_applied() {
    let (fixture, store, credentials, id) = uncertain_push_fixture().await;
    let recovered = recovered_push_state(&fixture, store, credentials, &id).await;
    assert_eq!(recovered.steps.len(), 2);
    assert_eq!(recovered.steps[0].state, StackStepState::Applied);
    assert_eq!(recovered.steps[1].state, StackStepState::NotApplied);
    assert_eq!(fixture.remote_tip(&fixture.layers[1].branch_name), None);
}

#[tokio::test]
async fn uncertain_push_recovery_records_diverged() {
    let (fixture, store, credentials, id) = uncertain_push_fixture().await;
    assert!(fixture.layers.len() >= 3);
    git(
        &fixture.local,
        &["push", "origin", &format!("{}:refs/heads/stack/b", fixture.layers[2].branch_name)],
    );
    let recovered = recovered_push_state(&fixture, store, credentials, &id).await;
    assert_eq!(recovered.steps.len(), 2);
    assert_eq!(recovered.steps[0].state, StackStepState::Applied);
    assert_eq!(recovered.steps[1].state, StackStepState::Diverged);
}

#[cfg(unix)]
#[tokio::test]
async fn uncertain_push_recovery_refuses_a_concurrent_repository_lease_holder() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    if let Some(path) = std::env::var_os(LEASE_CHILD_PATH) {
        hold_child_lease(std::path::Path::new(&path));
        return;
    }
    let (fixture, store, credentials, id) = uncertain_push_fixture().await;
    let path = fixture.local.canonicalize().unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .arg("uncertain_push_recovery_refuses_a_concurrent_repository_lease_holder")
        .arg("--nocapture")
        .env(LEASE_CHILD_PATH, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = LeaseChild(child);
    let stdout = child.0.stdout.take().unwrap();
    let mut reader = std::io::BufReader::new(stdout);
    let mut ready = String::new();
    while reader.read_line(&mut ready).unwrap() > 0 {
        if ready.contains("ready") {
            break;
        }
        ready.clear();
    }
    assert!(ready.contains("ready"));
    let error = crate::stack_commands::recover_uncertain_stack_submission_impl(
        None,
        Arc::clone(&store),
        credentials,
        fixture.local.to_str().unwrap().to_string(),
        id.as_str().to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::WorktreeOccupiedByAgent);
    let stored = store
        .find_stack_operation(
            store::RecordId::parse(id.as_str()).unwrap(),
            git_engine::repository_identity(fixture.local.to_str().unwrap())
                .unwrap()
                .to_str()
                .unwrap()
                .to_string(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.steps.len(), 2);
    assert_eq!(stored.steps[0].state, store::StoredStackStepState::Applied);
    assert_eq!(stored.steps[1].state, store::StoredStackStepState::Uncertain);
    child.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    assert!(child.0.wait().unwrap().success());
}

#[test]
fn continue_restack_refuses_a_submit_operation() {
    let fixture = BareRemoteFixture::new();
    let stack = fixture_stack(&fixture);
    let repository = git_engine::StackRepository::open(
        fixture.local.to_str().unwrap(),
        git_engine::STACK_ANCESTRY_MAX_COMMITS,
    )
    .unwrap();
    let validated = git_engine::validate_stack(&stack, &repository).unwrap();
    let preview = empty_preview(fixture.layers.clone(), lease_actions(&fixture.layers));
    let operation_id =
        StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_string());
    let operation = operation_for(&preview, operation_id).unwrap();
    let store = Arc::new(store::open_app_sql_store(fixture._directory.path()).unwrap());
    let mut journal = SqlStackOperationJournal::new(store, stack.repository_identity);
    let worktree_root = fixture._directory.path().join("restack-worktrees");
    let context = git_engine::StackRestackContext {
        repo_path: fixture.local.to_str().unwrap(),
        worktree_root: &worktree_root,
        now_unix_ms: now_unix_ms().unwrap(),
        synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    };
    let error = git_engine::continue_restack(
        context,
        &validated,
        &operation,
        &fixture.layers[0].branch_name,
        &mut journal,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
}

#[tokio::test]
async fn subtree_submission_only_pushes_descendants_and_preserves_the_stored_stack() {
    let (fixture, store, provider, credentials, stack) = prepared_fixture().await;
    assert_eq!(fixture.layers.len(), 3);
    let ancestor = &fixture.layers[0];
    git(&fixture.local, &["push", "origin", &ancestor.branch_name]);
    assert_eq!(fixture.remote_tip(&ancestor.branch_name), Some(ancestor.tip_oid.clone()));
    let root_branch = fixture.layers[1].branch_name.clone();
    let repo_path = fixture.local.to_str().unwrap().to_string();
    let preview = preview_stack_submission_impl(
        &store,
        &provider,
        &credentials,
        StackSubmissionPreviewRequest {
            repo_path: repo_path.clone(),
            stack_id: stack.id.clone(),
            root_branch: Some(root_branch.clone()),
        },
    )
    .await
    .unwrap();
    assert_eq!(preview.root_branch, Some(root_branch));
    assert_eq!(preview.layers_bottom_to_top.len(), 2);
    assert_eq!(preview.planned_actions.len(), 2);
    let mut widened = preview.clone();
    widened.root_branch = None;
    let error = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        Arc::clone(&provider),
        Arc::clone(&credentials),
        ConfirmStackSubmissionRequest { repo_path: repo_path.clone(), preview: widened },
        job(10),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::StackSubmissionPreviewStale })
    );
    assert_eq!(fixture.remote_tip(&ancestor.branch_name), Some(ancestor.tip_oid.clone()));
    for layer in &fixture.layers[1..] {
        assert_eq!(fixture.remote_tip(&layer.branch_name), None);
    }
    let receipt = confirm_stack_submission_impl(
        None,
        Arc::clone(&store),
        provider,
        credentials,
        ConfirmStackSubmissionRequest { repo_path, preview },
        job(9),
    )
    .await
    .unwrap();
    assert_eq!(receipt.outcome, StackSubmissionOutcome::Completed);
    assert_eq!(fixture.remote_tip(&ancestor.branch_name), Some(ancestor.tip_oid.clone()));
    for layer in &fixture.layers[1..] {
        assert_eq!(fixture.remote_tip(&layer.branch_name), Some(layer.tip_oid.clone()));
    }
    let saved = store
        .load_stack_with_import(stack.id.as_str().to_string(), stack.repository_identity)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.stack.nodes.len(), fixture.layers.len());
    assert_eq!(saved.stack.edges.len(), stack.edges.len());
}
