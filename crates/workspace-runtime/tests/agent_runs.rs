#![cfg(unix)]

use git_fixtures::commit_blob_tree;

use std::os::unix::fs::PermissionsExt;
#[path = "../../store/tests/support/engine_format.rs"]
mod engine_format;
#[path = "agent_runs/flow_local_tasks.rs"]
mod flow_local_tasks;
#[path = "agent_runs/guest_binding.rs"]
mod guest_binding;
#[path = "agent_runs/overview.rs"]
mod overview;
#[path = "agent_runs/run_guards.rs"]
mod run_guards;

use crate::raw_records::write_blob;
use agents::guest_mcp::effective_configuration_digest;

use agents::LeaseService;
use agents::SystemLeaseClock;
use engine_git::AGENT_WORKTREE_DIRECTORY;

use shared_errors::AgentRunError;
use shared_errors::AgentToolingRejection;
use shared_errors::Error;
use shared_errors::InvalidRequestSite;

use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_runtime::AgentRunInput;
use shared_types::agent_runtime::AgentRunRequest;
use shared_types::agent_runtime::BoundedText;
use shared_types::agent_runtime::IsolationClass;
use shared_types::agent_runtime::RunKind;

use shared_types::agent_tooling::GitVaneTool;
use shared_types::agent_tooling::McpServerActivation;

use shared_types::agent_tooling::ToolApproval;
use shared_types::agent_tooling::ToolApprovalScope;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewTask, ReviewPass, ReviewSkip, ReviewTrigger,
};
use shared_types::flow::FlowExecutionState;

use shared_types::flow::FlowPackage;

use shared_types::multiplan::ProviderPrIdentity;
use shared_types::repository_configuration::ConfigurationScope;
use shared_types::repository_configuration::McpDecision;
use shared_types::repository_configuration::McpPolicy;
use shared_types::repository_configuration::McpSecretReference;
use shared_types::repository_configuration::McpServerDefinition;
use shared_types::repository_configuration::McpServerTransport;
use shared_types::repository_configuration::RepositoryConfiguration;
use shared_types::repository_configuration::ResolutionContext;
use shared_types::repository_configuration::SCOPE_KEY_SEPARATOR;
use shared_types::repository_configuration::resolve_configuration;

use std::ffi::OsString;
use std::future::Future;

use std::path::PathBuf;
use std::pin::Pin;

use std::sync::Arc;

use store::open_app_sql_store;

use workspace_runtime::agent_run_launch::RunLaunchConfig;

use workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::agent_runs::validate_active_server_definitions;

use workspace_runtime::agent_tooling::AgentToolingService;
use workspace_runtime::agent_tooling::StoreToolConfiguration;
use workspace_runtime::agent_tooling::WorkspaceToolingSource;
use workspace_runtime::automatic_review::{
    ReviewClaim, ReviewSubject, claim_review, reviews_started_today, set_repository_review_settings,
};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::jobs::GitScheduler;

use workspace_runtime::repository_scope::GrantSource;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const AGENT_WORKERS: usize = 4;
const COMMIT_ID_LENGTH: usize = 40;
const REVIEW_DAY: &str = "2026-12-25";

const ACTIVATED_SERVER_ID: &str = "activated-server";
const ACTIVATION_TIMESTAMP_MS: i64 = 1;
const EXPECTED_ADMITTED_SERVERS: usize = 1;

const CONFIGURATION_ENCODING_VERSION: u8 = 2;
const ACTIVATED_SERVER_EXECUTABLE: &str = "gitvane-mcp-server";

const DEFINITION_REPOSITORY_IDENTITY: &str = "directory:1:2";

const PRIVATE_ARGUMENT: &str = "private-payload";
const SECRET_REFERENCE: &str = "keychain:mcp_token";

const TASK_REF: &str = "fixture-task";
const FLOW_TARGET_BRANCH: &str = "HEAD";

const PROCESS_PROGRAM: &str = "/bin/sh";
const PROCESS_ARGUMENT: &str = "read -r task || :; trap 'exit 0' TERM; while :; do sleep 1; done";

const THIRD_PARTY_TASK_REF: &str = "provider-pr-review-123";

const PATH_VARIABLE: &str = "PATH";

const DEFINITION_EXECUTABLE: &str = "./server";
const DEFINITION_FILE: &str = "server";
const DEFINITION_CALLER: &str = "caller";
const DEFINITION_RUN: &str = "run";
const DEFINITION_ORIGINAL_BYTES: &[u8] = b"original";
const DEFINITION_CHANGED_BYTES: &[u8] = b"changed";
const DEFINITION_EXECUTABLE_MODE: u32 = 0o755;

struct Fixture {
    _scratch: tempfile::TempDir,
    path: PathBuf,
    scope: Arc<RepositoryScope>,
    services: RunServices,
    store: Arc<store::SqlStore>,
}

async fn fixture() -> Fixture {
    let config = RunLaunchConfig::default();
    fixture_with_launch(config).await
}

async fn live_fixture() -> Fixture {
    fixture_with_launch(process_config(PROCESS_ARGUMENT)).await
}

fn process_config(argument: &str) -> RunLaunchConfig {
    let mut config = RunLaunchConfig::default();
    config
        .insert(
            workspace_runtime::agent_run_launch::LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(PROCESS_PROGRAM),
            vec![OsString::from("-c"), OsString::from(argument)],
            vec![(
                OsString::from(PATH_VARIABLE),
                std::env::var_os(PATH_VARIABLE).expect("runner PATH"),
            )],
        )
        .expect("trusted launch profile");
    config
}

async fn fixture_with_launch(launch: RunLaunchConfig) -> Fixture {
    fixture_with_launch_and_capacity(launch, DEFAULT_RUN_CAPACITY).await
}

async fn fixture_with_launch_and_capacity(launch: RunLaunchConfig, capacity: usize) -> Fixture {
    let fixture = unreconciled_fixture(launch, capacity);
    fixture.services.reconcile().await.expect("startup reconciliation");
    fixture
}

fn unreconciled_fixture(launch: RunLaunchConfig, capacity: usize) -> Fixture {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    let repository = git2::Repository::init(&path).expect("repository");
    let signature = git_fixtures::signature("Fixture", "fixture@example.invalid");
    commit_blob_tree(&repository, Some("HEAD"), &[], &[], "fixture", &signature);
    let path = path.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let services = RunServices::new(
        Arc::clone(&scope),
        Arc::clone(&store),
        scheduler.clone(),
        leases,
        capacity,
        launch,
    )
    .expect("run services")
    .with_history_root(scratch.path().to_path_buf());
    services
        .set_repository_choice(
            path.to_str().expect("path UTF-8"),
            shared_types::RepositoryAgentChoice::InMicroVm,
        )
        .expect("repository choice");
    Fixture { _scratch: scratch, path, scope, services, store }
}

fn agent_root(repository_path: &std::path::Path) -> PathBuf {
    git2::Repository::open(repository_path)
        .expect("repository")
        .commondir()
        .canonicalize()
        .expect("common directory")
        .join(AGENT_WORKTREE_DIRECTORY)
}

fn request(path: &std::path::Path) -> AgentRunRequest {
    AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("UTF-8 repository").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input"),
    )
    .expect("valid run request")
}

#[test]
fn launch_rejects_definition_from_another_worktree_or_changed_executable() {
    let scratch = tempfile::tempdir().expect("temporary directory");
    let caller = scratch.path().join(DEFINITION_CALLER);
    let run = scratch.path().join(DEFINITION_RUN);
    std::fs::create_dir(&caller).expect("caller directory");
    std::fs::create_dir(&run).expect("run directory");
    for (path, bytes) in [(&caller, DEFINITION_ORIGINAL_BYTES), (&run, DEFINITION_CHANGED_BYTES)] {
        let executable = path.join(DEFINITION_FILE);
        std::fs::write(&executable, bytes).expect("executable bytes");
        std::fs::set_permissions(
            &executable,
            std::fs::Permissions::from_mode(DEFINITION_EXECUTABLE_MODE),
        )
        .expect("executable permissions");
    }
    let definition = McpServerDefinition {
        id: ACTIVATED_SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: DEFINITION_EXECUTABLE.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    };
    let configuration = RepositoryConfiguration::new_with_servers(
        ConfigurationScope::Repository,
        Vec::new(),
        Vec::new(),
        McpPolicy::default(),
        vec![definition.clone()],
    )
    .expect("repository configuration");
    let effective = resolve_configuration(&[configuration], &ResolutionContext::default())
        .expect("effective configuration");
    let activation = McpServerActivation::new(
        DEFINITION_REPOSITORY_IDENTITY.to_owned(),
        ACTIVATED_SERVER_ID.to_owned(),
        definition.definition_digest(&caller).expect("caller definition digest"),
        true,
        ACTIVATION_TIMESTAMP_MS,
    )
    .expect("activation");
    assert!(
        validate_active_server_definitions(&effective, std::slice::from_ref(&activation), &caller)
            .is_ok()
    );
    assert!(matches!(
        validate_active_server_definitions(&effective, std::slice::from_ref(&activation), &run),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ServerActivationRejected })
    ));
    std::fs::write(caller.join(DEFINITION_FILE), DEFINITION_CHANGED_BYTES)
        .expect("changed executable");
    assert!(matches!(
        validate_active_server_definitions(&effective, &[activation], &caller),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ServerActivationRejected })
    ));
}

async fn store_guest_mcp_configuration_with_definition(
    fixture: &Fixture,
    policy: McpPolicy,
    approved_tools: &[GitVaneTool],
    definition: McpServerDefinition,
) -> String {
    let admission = fixture.scope.admit(&fixture.path).expect("repository admission");
    let repository_identity =
        repository_identity_from_directory(admission.common()).expect("repository identity");
    let configuration = RepositoryConfiguration::new_with_servers(
        ConfigurationScope::Repository,
        Vec::new(),
        Vec::new(),
        policy,
        vec![definition.clone()],
    )
    .expect("repository configuration");
    let mut payload = vec![CONFIGURATION_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&configuration).expect("configuration payload"));
    let key = repository_configuration_key(repository_identity.as_str());
    write_blob(
        &fixture.store,
        &store::engine::REPOSITORY_CONFIGURATION,
        &store::engine::RecordKey::new().text(repository_identity.as_str()).text(&key),
        &key,
        &payload,
    )
    .expect("stored configuration");
    let definition_digest = definition.definition_digest(&fixture.path).expect("definition digest");
    let activation: McpServerActivation = serde_json::from_value(serde_json::json!({
        "repositoryIdentity": repository_identity.as_str(),
        "serverId": ACTIVATED_SERVER_ID,
        "definitionDigest": definition_digest,
        "active": true,
        "updatedAtMs": ACTIVATION_TIMESTAMP_MS,
    }))
    .expect("activation");
    store::set_server_activation(fixture.store.as_ref(), &activation)
        .await
        .expect("stored activation");
    let effective = resolve_configuration(&[configuration], &ResolutionContext::default())
        .expect("effective configuration");
    let configuration_digest =
        effective_configuration_digest(&effective).expect("configuration digest");
    store::set_tool_approval_policy_digest(
        fixture.store.as_ref(),
        repository_identity.as_str(),
        &configuration_digest,
    )
    .await
    .expect("policy digest");
    assert!(!approved_tools.is_empty());
    store::set_tool_approval_scope(fixture.store.as_ref(), ToolApprovalScope::Global)
        .await
        .expect("global approval scope");
    for tool in approved_tools {
        let approval = ToolApproval::new(
            ToolApprovalScope::Global,
            None,
            None,
            configuration_digest.clone(),
            *tool,
        )
        .expect("approval");
        store::put_tool_approval(fixture.store.as_ref(), repository_identity.as_str(), &approval)
            .await
            .expect("stored approval");
    }
    configuration_digest
}

fn repository_configuration_key(repository_identity: &str) -> String {
    format!(
        "{repository_identity}{SCOPE_KEY_SEPARATOR}{}",
        ConfigurationScope::Repository.scope_key()
    )
}

#[tokio::test]
async fn tooling_status_exposes_only_display_safe_definition_fields() {
    let fixture = fixture_with_launch(process_config(PROCESS_ARGUMENT)).await;
    let definition = McpServerDefinition {
        id: ACTIVATED_SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: ACTIVATED_SERVER_EXECUTABLE.to_owned(),
        args: vec![PRIVATE_ARGUMENT.to_owned()],
        env_refs: vec![
            McpSecretReference::try_from(SECRET_REFERENCE.to_owned()).expect("secret reference"),
        ],
        workdir: None,
    };
    store_guest_mcp_configuration_with_definition(
        &fixture,
        McpPolicy { default_decision: McpDecision::Deny, entries: Vec::new() },
        &[GitVaneTool::RepositoryStatus],
        definition,
    )
    .await;
    let source = WorkspaceToolingSource::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        Arc::new(StoreToolConfiguration::new(Arc::clone(&fixture.store))),
    );
    let tooling =
        AgentToolingService::new(Arc::clone(&fixture.scope), Arc::clone(&fixture.store), source);
    let path = fixture.path.to_str().expect("repository path");
    let status = tooling.get_tooling_configuration_status(path, None).await.expect("status");
    assert_eq!(status.servers.len(), EXPECTED_ADMITTED_SERVERS);
    let display = status.servers[0].definition.as_ref().expect("display definition");
    assert_eq!(display.id, ACTIVATED_SERVER_ID);
    assert_eq!(display.transport, McpServerTransport::GuestStdio);
    assert_eq!(display.executable, ACTIVATED_SERVER_EXECUTABLE);
    let serialized = serde_json::to_string(&status).expect("serialized status");
    assert!(!serialized.contains(PRIVATE_ARGUMENT));
    assert!(!serialized.contains(SECRET_REFERENCE));
}

#[tokio::test]
async fn spoofed_local_task_with_third_party_provenance_is_refused_before_persistence() {
    let fixture = live_fixture().await;
    let mut request = request(&fixture.path);
    request.task_ref = THIRD_PARTY_TASK_REF.to_owned();
    let run_id = request.run_id;
    assert!(matches!(
        fixture.services.submit(request).await,
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
    assert!(matches!(
        fixture.store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
    ));
    assert!(!agent_root(&fixture.path).join(run_id.to_hex()).exists());
}

#[tokio::test]
async fn pr_review_and_conflict_direct_process_requests_are_refused_before_admission() {
    let fixture = live_fixture().await;
    let cases = [RunKind::Author, RunKind::Reviewer, RunKind::Conflict, RunKind::LocalTask];
    let sources = [THIRD_PARTY_TASK_REF, TASK_REF];
    let population = cases.len() * sources.len();
    let mut refused = 0;
    for kind in cases {
        for task_ref in sources {
            let mut submitted = request(&fixture.path);
            submitted.kind = kind;
            submitted.task_ref = task_ref.to_owned();
            let run_id = submitted.run_id;
            assert!(matches!(
                fixture.services.submit(submitted).await,
                Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
            ));
            assert!(matches!(
                fixture.store.get_agent_run(run_id).await,
                Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
            ));
            assert!(!agent_root(&fixture.path).join(run_id.to_hex()).exists());
            refused += 1;
        }
    }
    assert_eq!(refused, population);
}

#[tokio::test]
async fn nobody_but_the_review_engine_can_start_an_automatic_review_run() {
    let fixture = live_fixture().await;
    let task = AutomaticReviewTask {
        pass: ReviewPass::Find,
        base_oid: "1".repeat(COMMIT_ID_LENGTH),
        head_oid: "2".repeat(COMMIT_ID_LENGTH),
    };
    let mut submitted = request(&fixture.path);
    submitted.kind = RunKind::Reviewer;
    submitted.task_ref = task.task_ref();
    let run_id = submitted.run_id;
    assert!(matches!(
        fixture.services.submit_external(submitted).await,
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::RunRequestMismatch }
        })
    ));
    assert!(matches!(
        fixture.store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
    ));
}

#[tokio::test]
async fn an_automatic_review_waits_for_the_setting_and_keeps_forks_off_this_computer() {
    let fixture = live_fixture().await;
    let common = fixture.scope.admit(&fixture.path).expect("admission").common().to_path_buf();
    let path = fixture.path.to_str().expect("path UTF-8");
    let subject = ReviewSubject {
        repository_path: fixture.path.clone(),
        pull_request: ProviderPrIdentity {
            provider_account_id: "account".to_owned(),
            repository_remote_id: "repository".to_owned(),
            remote_pull_request_id: "1".to_owned(),
        },
        number: 1,
        title: "Change".to_owned(),
        description: String::new(),
        trigger: ReviewTrigger::ReviewRequested,
        from_fork: true,
        base_oid: "1".repeat(COMMIT_ID_LENGTH),
        head_oid: "2".repeat(COMMIT_ID_LENGTH),
    };
    let claim = || claim_review(&fixture.services, &subject, REVIEW_DAY);
    assert_eq!(claim().await.expect("off"), ReviewClaim::Unchanged);

    let settings =
        AutomaticReviewSettings { prepare_requested: true, ..AutomaticReviewSettings::off() };
    set_repository_review_settings(&fixture.store, &common, Some(settings)).expect("settings");
    fixture.services.confirm_fork_run(path, &subject.head_oid).expect("earlier confirmation");
    for (choice, skip) in [
        (shared_types::RepositoryAgentChoice::OnThisComputer, ReviewSkip::ForkNeedsIsolation),
        (shared_types::RepositoryAgentChoice::NotAllowed, ReviewSkip::AgentsNotAllowed),
        (shared_types::RepositoryAgentChoice::InMicroVm, ReviewSkip::NoAccount),
    ] {
        fixture.services.set_repository_choice(path, choice).expect("choice");
        assert_eq!(claim().await.expect("claim"), ReviewClaim::Skipped(skip));
    }
    assert_eq!(reviews_started_today(&fixture.store, &common, REVIEW_DAY).expect("count"), 0);
}

#[tokio::test]
async fn a_run_on_this_computer_checks_the_head_commit_without_reading_the_working_tree() {
    let fixture = live_fixture().await;
    let path = fixture.path.to_str().expect("path UTF-8");
    fixture
        .services
        .set_repository_choice(path, shared_types::RepositoryAgentChoice::OnThisComputer)
        .expect("repository choice");
    let repository = git2::Repository::open(&fixture.path).expect("repository");
    for remote in ["origin", "fork"] {
        repository.remote(remote, "https://example.invalid/repository.git").expect("remote");
    }
    let published = repository.head().and_then(|head| head.peel_to_commit()).expect("head").id();
    let signature = git_fixtures::signature("Fixture", "fixture@example.invalid");
    let foreign = commit_blob_tree(&repository, None, &[published], &[], "foreign", &signature);
    for (reference, target) in [
        ("refs/remotes/origin/main", published),
        ("refs/remotes/fork/main", foreign),
        ("refs/heads/work", foreign),
    ] {
        repository.reference(reference, target, true, "fixture").expect("reference");
    }
    repository.set_head("refs/heads/work").expect("work branch");
    std::fs::write(repository.path().join("index"), "unreadable").expect("unreadable index");
    let refused = fixture.services.submit(request(&fixture.path)).await;
    assert!(
        matches!(
            &refused,
            Err(Error::AgentRun {
                reason: AgentRunError::ForkConfirmationRequired { head_commit, .. },
            }) if *head_commit == foreign.to_string()
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_lease_ledger_held_by_an_older_version_refuses_the_run_before_its_checkout() {
    let fixture = live_fixture().await;
    let admission = fixture.scope.admit(&fixture.path).expect("admission");
    let ledger = admission.common().join(store::lease_ledger::LEASE_LEDGER_FILE_NAME);
    engine_format::set_format(&ledger, store::lease_ledger::LEASE_LEDGER_FORMAT.number - 1);
    let _held = redb::Database::builder()
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter)
        .open(&ledger)
        .expect("older holder");
    let mut older = std::process::Command::new("sleep").arg("60").spawn().expect("older program");
    let peers = ledger.with_extension("peers");
    std::fs::create_dir_all(&peers).expect("peers");
    let record = peers.join(format!("{}.json", older.id()));
    std::fs::write(&record, b"{}").expect("record");
    let lock = std::fs::File::create(record.with_extension("lock")).expect("lock file");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).expect("lock");
    let submitted = request(&fixture.path);
    let run_id = submitted.run_id;
    let refused = fixture.services.submit(submitted).await;
    older.kill().expect("kill");
    older.wait().expect("wait");
    assert!(
        matches!(&refused, Err(Error::StoreHeldByOtherVersion { holders }) if holders.contains("sleep")),
        "{refused:?}"
    );
    assert!(fixture.store.get_agent_run(run_id).await.is_err());
    assert!(!agent_root(&fixture.path).exists());
}
