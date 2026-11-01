use crate::common;
use gitvane_cli::commands::agent_conflict::{
    DispatchResponse, respond_to_dispatch, wait_for_persisted_run_settlement,
    wait_for_run_settlement,
};
use gitvane_cli::target::Local;
use gitvane_core::conflict_host::{HostClient, HostServices, start as start_conflict_host};
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunFailure,
    RunGroupId, RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentProposal, ConflictResolution, ConflictResolutionChoice,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;
use store::AgentRunRecord;
use tokio::net::UnixListener;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const OPERATION_ID: &str = "missing-operation";
const BRANCH_NAME: &str = "feature/conflict";
const RUN_ID: &str = "09090909090909090909090909090909";
const CONFLICT_REFUSED_CODE: &str = "conflict_agent_refused";
const STACK_ID: &str = "conflict-stack";
const FEATURE_BRANCH: &str = "feature";
const SOURCE_CONTENT: &str = "trunk edit\n";
const NODE_CONTENT: &str = "node edit\n";
const RESOLVED_CONTENT: &str = "resolved\n";
const UNTRUSTED_PATH: &str = "../tracked.txt";
const RUN_GROUP: &str = "conflict-fixture";
const SETTLEMENT_SESSION_ID: &str = "settlement-session";
const RUN_TASK: &str = "conflict-fixture";
const RUN_INSTRUCTIONS: &str = "fixture";
const RUN_CREATED_AT: i64 = 1;
const RUN_FIRST_STEP: u64 = 1;
const DISCARD_SEED: u8 = 81;
const UNTRUSTED_SEED: u8 = 82;
const ACCEPT_SEED: u8 = 83;
const FOREIGN_RUN_SEED: u8 = 84;
const SETTLEMENT_RUN_SEED: u8 = 85;
const PAUSED_RUN_SEED: u8 = 86;
const BLOCKED_RUN_SEED: u8 = 87;
const SETTLEMENT_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const SETTLEMENT_DEADLINE: Duration = Duration::from_secs(10);
const DAEMON_TOKEN: [u8; 32] = [71; 32];
const DAEMON_GRANT: &str = "conflict-grant-001";
const DAEMON_HOST_GRANT: &str = "conflict-host-0001";
const DAEMON_LABEL: &str = "Conflict fixture";
const DAEMON_INSTANCE: &str = "conflict-instance-0001";
const DAEMON_VERSION: &str = "fixture-version";
const DAEMON_RUNTIME_MODE: u32 = 0o700;
const DAEMON_RUN_SEED: u8 = 88;
const HOST_ISOLATION_REQUEST: &str = "unavailable";
const HOST_ISOLATION_REQUIRED: &str = "micro VM resources";

struct ConflictHost {
    repository: PathBuf,
    run: AgentRun,
    dispatched: Arc<tokio::sync::Notify>,
}

impl ReadHandler for ConflictHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(DAEMON_HOST_GRANT.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(DAEMON_GRANT.to_owned())?,
                label: ProtocolText::try_from(DAEMON_LABEL.to_owned())?,
                repository_path: self.repository.to_str().unwrap().to_owned(),
            }],
        }))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(
        &self,
        request: &RpcRequest<Self::Operation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        assert_eq!(request.grant_id.as_str(), DAEMON_GRANT);
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> shared_errors::Result<Self::Output> {
        match request.params {
            RepositoryOperation::ConflictDispatch {
                operation_id,
                branch_name,
                account_id,
                model_id,
            } => {
                assert_eq!(operation_id, OPERATION_ID);
                assert_eq!(branch_name, BRANCH_NAME);
                assert_eq!(account_id, "account");
                if model_id == HOST_ISOLATION_REQUEST {
                    return Err(shared_errors::Error::AgentRun {
                        reason: shared_errors::AgentRunError::IsolationUnavailable {
                            required: HOST_ISOLATION_REQUIRED.to_owned(),
                            micro_vm_refusal: None,
                        },
                    });
                }
                assert_eq!(model_id, "model");
                self.dispatched.notify_one();
                Ok(RepositoryResult::ConflictDispatch(self.run.clone()))
            }
            _ => Err(shared_errors::Error::ConflictAgentRefused {
                reason: shared_errors::ConflictAgentRefusal::Unavailable,
            }),
        }
    }
}

fn command(fixture: &common::Fixture, arguments: &[&str], json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(&fixture.path);
    if json {
        command.arg("--json");
    }
    command
        .args(["agent", "conflict"])
        .args(arguments)
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .env("GITVANE_DAEMON_RUNTIME_BASE", fixture.temp.path().join("missing-runtime-base"))
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap()
}

fn reply(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn run_status(fixture: &common::Fixture, run_id: AgentRunId) -> AgentRun {
    let store = store::open_peer_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    store.get_agent_run(run_id).await.unwrap().run
}

fn stack_command(fixture: &common::Fixture, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .arg("stack")
        .args(arguments)
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .output()
        .unwrap()
}

async fn paused_fixture() -> (common::Fixture, String, ConflictAgentBundle) {
    let fixture = common::repository();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let trunk_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(FEATURE_BRANCH, &trunk_commit, false).unwrap();
    let base_tree = trunk_commit.tree().unwrap();
    let feature_blob = fixture.repo.blob(NODE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&base_tree)).unwrap();
    builder.insert(common::TRACKED, feature_blob, 0o100644).unwrap();
    let feature_tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let feature_ref = format!("refs/heads/{FEATURE_BRANCH}");
    let feature_tip = fixture
        .repo
        .commit(
            Some(&feature_ref),
            &signature,
            &signature,
            RUN_TASK,
            &feature_tree,
            &[&trunk_commit],
        )
        .unwrap();
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let payload = serde_json::json!({
        "id": STACK_ID,
        "repositoryIdentity": identity.to_str().unwrap(),
        "trunkBranch": trunk_branch,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": { "kind": "native" },
        "nodes": [{
            "branchName": FEATURE_BRANCH,
            "tipOid": feature_tip.to_string(),
            "providerBinding": null,
        }],
        "edges": [{
            "childBranch": FEATURE_BRANCH,
            "parentBranch": trunk_branch,
            "forkOid": fixture.head.to_string(),
            "primary": true,
        }],
        "nativeChainOverrides": [],
    })
    .to_string();
    drop(feature_tree);
    drop(builder);
    drop(base_tree);
    drop(trunk_commit);
    let created = stack_command(&fixture, &["create", "--payload", &payload]);
    assert!(created.status.success(), "{}", reply(&created));
    std::fs::write(fixture.path.join(common::TRACKED), SOURCE_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let trunk_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, RUN_TASK, &trunk_tree, &[&parent])
        .unwrap();
    drop(parent);
    drop(trunk_tree);
    drop(index);
    let restacked = stack_command(&fixture, &["restack", STACK_ID]);
    assert!(!restacked.status.success());
    assert_eq!(reply(&restacked)["code"], "stack_restack_conflict");
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1);
    let operation_id = operations[0].id.as_str().to_owned();
    common::close_gui_owner_async(&store, &fixture.temp.path().join("app-data")).await;
    drop(store);
    let bundle_output = command(&fixture, &["bundle", &operation_id, FEATURE_BRANCH], true);
    assert!(bundle_output.status.success(), "{}", reply(&bundle_output));
    let bundle: ConflictAgentBundle =
        serde_json::from_value(reply(&bundle_output)["result"].clone()).unwrap();
    assert_eq!(bundle.paths().len(), 1);
    (fixture, operation_id, bundle)
}

async fn recorded_proposal(
    fixture: &common::Fixture,
    bundle: &ConflictAgentBundle,
    seed: u8,
    resolution_path: &str,
) -> AgentRunId {
    let root = fixture.temp.path().join("app-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let run_id = AgentRunId::from_bytes([seed; 16]);
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let repository_id = identity.to_str().unwrap().to_owned();
    let input =
        AgentRunInput::new(BoundedText::new(RUN_INSTRUCTIONS.to_owned()).unwrap(), Vec::new())
            .unwrap()
            .with_conflict_bundle(bundle.clone());
    let mut record = AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(RUN_GROUP.to_owned()).unwrap(),
            repository_id: repository_id.clone(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Conflict,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: RUN_CREATED_AT,
            updated_at_ms: RUN_CREATED_AT,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: RUN_TASK.to_owned(),
        input: Some(input),
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    };
    store.insert_agent_run(record.clone()).await.unwrap();
    for (state, kind) in [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::Completed, RunStepKind::GuestExit),
    ] {
        let mut next = record.clone();
        next.run.state = state;
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        if state == RunState::Completed {
            next.ended_at_ms = Some(next.run.updated_at_ms);
        }
        let step = shared_types::agent_runtime::AgentRunStep {
            run_id,
            sequence: RUN_FIRST_STEP + next.run.revision,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: None,
        };
        store.transition_agent_run(run_id, record.run.revision, next.clone(), step).await.unwrap();
        record = next;
    }
    store::record_conflict_agent_run(&store, repository_id.clone(), run_id, bundle.clone())
        .await
        .unwrap();
    let proposal = ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: resolution_path.to_owned(),
            choice: ConflictResolutionChoice::Merged {
                content: RESOLVED_CONTENT.as_bytes().to_vec(),
            },
        }],
    };
    store::save_conflict_agent_draft(&store, repository_id, run_id, bundle.clone(), proposal)
        .await
        .unwrap();
    common::close_gui_owner_async(&store, &root).await;
    run_id
}

fn queued_record(fixture: &common::Fixture, seed: u8) -> AgentRunRecord {
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new(RUN_GROUP.to_owned()).unwrap(),
            repository_id: identity.to_str().unwrap().to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Conflict,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: RUN_CREATED_AT,
            updated_at_ms: RUN_CREATED_AT,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: RUN_TASK.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

#[test]
fn conflict_available_uses_bus_enabled_store_and_returns_typed_unavailable_lane() {
    let fixture = common::repository();
    let output = command(&fixture, &["available"], true);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let body = reply(&output);
    assert_eq!(body["command"], "agent.conflict.available");
    assert_eq!(body["result"], serde_json::json!({"status": "unavailable"}));
    assert!(fixture.temp.path().join("app-data").exists());
}

#[test]
fn conflict_available_reads_shared_provider_snapshot_for_persistent_host() {
    let source = include_str!("../src/commands/agent_conflict.rs");
    assert!(source.contains("services.conflict_model_family()?"));
    assert!(source.contains("model_providers::snapshot_with_probe("));
    assert!(source.contains("conflict_agent::eligible_conflict_lane(&snapshot, &family)"));
    assert!(source.contains("initialize_host_for_local(local).await?"));
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_conflict_dispatch_skips_stale_runtime_and_reports_paused_state() {
    let fixture = common::repository();
    std::fs::set_permissions(
        fixture.temp.path(),
        std::fs::Permissions::from_mode(DAEMON_RUNTIME_MODE),
    )
    .unwrap();
    let tracked = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&tracked).unwrap();
    let arguments = ["dispatch", OPERATION_ID, BRANCH_NAME, "account", "model"];
    let json = command(&fixture, &arguments, true);
    assert!(!json.status.success());
    let body = reply(&json);
    assert_eq!(body["code"], "remote_transport");
    assert_eq!(body["class"], "transport");
    let human = command(&fixture, &arguments, false);
    assert!(!human.status.success());
    assert!(
        String::from_utf8_lossy(&human.stderr).contains("no running daemon grants this repository")
    );
    assert_eq!(std::fs::read(&tracked).unwrap(), original);
    assert!(!fixture.temp.path().join("app-data").exists());

    let stale = fixture.temp.path().join("gv-0-stale");
    std::fs::create_dir(&stale).unwrap();
    std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(DAEMON_RUNTIME_MODE)).unwrap();
    let _stale_listener = UnixListener::bind(stale.join("gitvane.sock")).unwrap();
    let runtime = fixture.temp.path().join("gv-1-live");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(DAEMON_RUNTIME_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), DAEMON_TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let queued = queued_record(&fixture, DAEMON_RUN_SEED);
    let expected = queued.run.clone();
    store.insert_agent_run(queued.clone()).await.unwrap();
    let dispatched_signal = Arc::new(tokio::sync::Notify::new());
    let server = Arc::new(
        RemoteServer::new(
            ConflictHost {
                repository: fixture.path.clone(),
                run: expected.clone(),
                dispatched: Arc::clone(&dispatched_signal),
            },
            AuthSecret::from_bytes(DAEMON_TOKEN),
            RemoteIncarnationId::try_from(DAEMON_INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from(DAEMON_VERSION.to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    let repository_path = fixture.path.clone();
    let runtime_base = fixture.temp.path().to_path_buf();
    let data_directory = fixture.temp.path().join("app-data");
    let dispatched = std::thread::spawn(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(repository_path)
            .arg("--json")
            .args(["agent", "conflict"])
            .args(arguments)
            .env("GITVANE_DAEMON_RUNTIME_BASE", runtime_base)
            .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
            .env("GITVANE_DATA_DIR", data_directory)
            .output()
            .unwrap()
    });
    tokio::time::timeout(SETTLEMENT_DEADLINE, dispatched_signal.notified()).await.unwrap();
    tokio::time::sleep(SETTLEMENT_CHECK_INTERVAL).await;
    assert!(!dispatched.is_finished());
    transition_to_suspended(&store, queued, RunState::Paused, None).await;
    let dispatched = dispatched.join().unwrap();
    assert!(!dispatched.status.success());
    let result: AgentRun = serde_json::from_value(reply(&dispatched)["result"].clone()).unwrap();
    assert_eq!(result.run_id, expected.run_id);
    assert_eq!(result.state, RunState::Paused);
    let host_refusal = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args([
            "agent",
            "conflict",
            "dispatch",
            OPERATION_ID,
            BRANCH_NAME,
            "account",
            HOST_ISOLATION_REQUEST,
        ])
        .env("GITVANE_DAEMON_RUNTIME_BASE", fixture.temp.path())
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .output()
        .unwrap();
    assert!(!host_refusal.status.success());
    assert_eq!(reply(&host_refusal)["code"], "agent_run_isolation_unavailable");
    serving.abort();
    assert_eq!(std::fs::read(&tracked).unwrap(), original);
    assert!(fixture.temp.path().join("app-data").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_conflict_dispatch_returns_unavailable_after_daemon_disconnects() {
    let fixture = common::repository();
    std::fs::set_permissions(
        fixture.temp.path(),
        std::fs::Permissions::from_mode(DAEMON_RUNTIME_MODE),
    )
    .unwrap();
    let runtime = fixture.temp.path().join("gv-1-live");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(DAEMON_RUNTIME_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), DAEMON_TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let root = fixture.temp.path().join("app-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let record = queued_record(&fixture, DAEMON_RUN_SEED);
    store.insert_agent_run(record.clone()).await.unwrap();
    let dispatched_signal = Arc::new(tokio::sync::Notify::new());
    let server = RemoteServer::new(
        ConflictHost {
            repository: fixture.path.clone(),
            run: record.run,
            dispatched: Arc::clone(&dispatched_signal),
        },
        AuthSecret::from_bytes(DAEMON_TOKEN),
        RemoteIncarnationId::try_from(DAEMON_INSTANCE.to_owned()).unwrap(),
        ProtocolText::try_from(DAEMON_VERSION.to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        server.serve_private_stream(stream).await
    });
    let repository = fixture.path.clone();
    let runtime_base = fixture.temp.path().to_path_buf();
    let dispatched = std::thread::spawn(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(repository)
            .arg("--json")
            .args(["agent", "conflict", "dispatch", OPERATION_ID, BRANCH_NAME, "account", "model"])
            .env("GITVANE_DAEMON_RUNTIME_BASE", runtime_base)
            .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
            .env("GITVANE_DATA_DIR", root)
            .output()
            .unwrap()
    });
    tokio::time::timeout(SETTLEMENT_DEADLINE, dispatched_signal.notified()).await.unwrap();
    tokio::time::sleep(SETTLEMENT_CHECK_INTERVAL).await;
    assert!(!dispatched.is_finished());
    serving.abort();
    tokio::time::timeout(SETTLEMENT_DEADLINE, async {
        while !dispatched.is_finished() {
            tokio::time::sleep(SETTLEMENT_CHECK_INTERVAL).await;
        }
    })
    .await
    .unwrap();
    let output = dispatched.join().unwrap();
    assert!(!output.status.success());
    assert_eq!(reply(&output)["code"], "agent_run_isolation_unavailable");
    assert_eq!(reply(&output)["class"], "refused");
}

#[tokio::test]
async fn conflict_host_ignores_unfinished_run_from_another_repository() {
    let fixture = common::repository();
    let foreign = common::repository();
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let record = queued_record(&foreign, FOREIGN_RUN_SEED);
    let run_id = record.run.run_id;
    store.insert_agent_run(record).await.unwrap();

    let available = command(&fixture, &["available"], true);
    assert!(available.status.success(), "{}", reply(&available));
    assert_eq!(reply(&available)["result"]["status"], "unavailable");
    let dispatch =
        command(&fixture, &["dispatch", OPERATION_ID, BRANCH_NAME, "account", "model"], true);
    assert!(!dispatch.status.success());
    assert_eq!(reply(&dispatch)["code"], "remote_transport");
    assert_eq!(store.get_agent_run(run_id).await.unwrap().run.state, RunState::Queued);
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_conflict_dispatch_reaches_gui_host_without_daemon() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let resources = fixture.temp.path().join("mounted-appimage/usr/lib/GitVane");
    std::fs::create_dir_all(resources.join("guest-image")).unwrap();
    std::fs::write(resources.join("guest-image/manifest.json"), b"fixture").unwrap();
    let store = Arc::new(store::open_app_sql_store(&root).unwrap());
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let scope = local.scope();
    let leases = Arc::new(
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
        .unwrap(),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            Arc::clone(&scope),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            Arc::clone(&leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    let history = Arc::new(workspace_runtime::history_index::HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    ));
    let host = start_conflict_host(
        &tokio::runtime::Handle::current(),
        &root,
        Some(resources.clone()),
        HostServices { store, services, scope, leases, history },
    )
    .unwrap();
    let client = HostClient::discover(root.clone()).await.unwrap().unwrap();
    assert!(client.ping().await.is_ok());
    assert_eq!(client.resource_directory().await.unwrap(), Some(resources));
    let output =
        command(&fixture, &["dispatch", OPERATION_ID, BRANCH_NAME, "account", "model"], true);
    assert!(!output.status.success());
    assert_eq!(reply(&output)["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(reply(&output)["class"], "refused");
    drop(host);
    assert!(HostClient::discover(root).await.unwrap().is_none());
}

#[tokio::test]
async fn persistent_dispatch_returns_typed_unavailable_when_host_disappears() {
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let record = queued_record(&fixture, SETTLEMENT_RUN_SEED);
    let run_id = record.run.run_id;
    store.insert_agent_run(record).await.unwrap();
    let failure = tokio::time::timeout(
        SETTLEMENT_DEADLINE,
        wait_for_persisted_run_settlement(&store, &local, run_id, async {
            tokio::time::sleep(SETTLEMENT_CHECK_INTERVAL).await;
        }),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(failure.code(), "agent_run_isolation_unavailable");
    assert_eq!(failure.class().as_str(), "refused");
}

#[tokio::test]
async fn persistent_dispatch_waits_for_final_failure_and_keeps_host_alive() {
    let source = include_str!("../src/commands/agent_conflict.rs");
    let mcp_source = include_str!("../src/mcp.rs");
    assert!(mcp_source.contains("agent_conflict::DispatchResponse::Submitted"));
    assert!(source.contains("DispatchResponse::Settled"));
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let store = Arc::new(store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap());
    let mut record = queued_record(&fixture, SETTLEMENT_RUN_SEED);
    let run_id = record.run.run_id;
    store.insert_agent_run(record.clone()).await.unwrap();
    for (state, kind) in [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::WaitingForAccount, RunStepKind::Reconcile),
    ] {
        let mut next = record.clone();
        next.run.state = state;
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        if state == RunState::WaitingForAccount {
            next.run.waiting_reset_at_ms = Some(next.run.updated_at_ms);
            next.resume_session_id =
                Some(CliSessionId::new(SETTLEMENT_SESSION_ID.to_owned()).unwrap());
        }
        let step = shared_types::agent_runtime::AgentRunStep {
            run_id,
            sequence: RUN_FIRST_STEP + next.run.revision,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: None,
        };
        store.transition_agent_run(run_id, record.run.revision, next.clone(), step).await.unwrap();
        record = next;
    }
    let leases = Arc::new(
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
        .unwrap(),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            local.scope(),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    let weak = Arc::downgrade(&services);
    let waiting = services.get(run_id).await.unwrap();
    let submitted = tokio::time::timeout(
        SETTLEMENT_CHECK_INTERVAL,
        respond_to_dispatch(services.as_ref(), waiting, DispatchResponse::Submitted),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(submitted.result["state"], "waitingForAccount");
    assert_eq!(submitted.exit_code(), 0);
    assert_eq!(run_status(&fixture, run_id).await.state, RunState::WaitingForAccount);
    let mut waiter =
        tokio::spawn(
            async move { wait_for_run_settlement(services.as_ref(), run_id).await.unwrap() },
        );
    assert!(tokio::time::timeout(SETTLEMENT_CHECK_INTERVAL, &mut waiter).await.is_err());
    assert!(weak.upgrade().is_some());

    let mut failed = record.clone();
    failed.run.state = RunState::Failed;
    failed.run.failure = Some(RunFailure::RunnerFailed);
    failed.run.waiting_reset_at_ms = None;
    failed.run.revision += 1;
    failed.run.updated_at_ms += 1;
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    let step = shared_types::agent_runtime::AgentRunStep {
        run_id,
        sequence: RUN_FIRST_STEP + failed.run.revision,
        event_sequence: 0,
        attempt: failed.run.attempt,
        revision: failed.run.revision,
        run_state: RunState::Failed,
        kind: RunStepKind::Reconcile,
        state: RunStepState::Failed,
        started_at_ms: failed.run.updated_at_ms,
        finished_at_ms: Some(failed.run.updated_at_ms),
        failure: Some(RunFailure::RunnerFailed),
    };
    store.transition_agent_run(run_id, record.run.revision, failed, step).await.unwrap();
    let output = tokio::time::timeout(SETTLEMENT_DEADLINE, waiter).await.unwrap().unwrap();
    assert_eq!(output.result["state"], "failed");
    assert!(output.text.contains("Failed"));
    assert_ne!(output.exit_code(), 0);
    assert!(weak.upgrade().is_none());
    assert_eq!(run_status(&fixture, run_id).await.state, RunState::Failed);
}

async fn transition_to_suspended(
    store: &store::SqlStore,
    record: AgentRunRecord,
    state: RunState,
    failure: Option<RunFailure>,
) {
    let run_id = record.run.run_id;
    let transitions: &[(RunState, RunStepKind)] = if state == RunState::Paused {
        &[
            (RunState::Preparing, RunStepKind::Admission),
            (RunState::Running, RunStepKind::RunnerStart),
            (RunState::Pausing, RunStepKind::Pause),
            (RunState::Paused, RunStepKind::Pause),
        ]
    } else {
        &[(RunState::RecoveryBlocked, RunStepKind::Reconcile)]
    };
    let mut current = record;
    for &(next_state, kind) in transitions {
        let mut next = current.clone();
        next.run.state = next_state;
        next.run.failure = if next_state == state { failure.clone() } else { None };
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        let step = shared_types::agent_runtime::AgentRunStep {
            run_id,
            sequence: RUN_FIRST_STEP + next.run.revision,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: next_state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: next.run.failure.clone(),
        };
        store.transition_agent_run(run_id, current.run.revision, next.clone(), step).await.unwrap();
        current = next;
    }
}

async fn assert_suspended_settlement(state: RunState, seed: u8, failure: Option<RunFailure>) {
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let store = Arc::new(store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap());
    let record = queued_record(&fixture, seed);
    let run_id = record.run.run_id;
    store.insert_agent_run(record.clone()).await.unwrap();
    let leases = Arc::new(
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
        .unwrap(),
    );
    let services = RunServices::new_isolated_no_accounts(
        local.scope(),
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::default(),
    )
    .unwrap();
    transition_to_suspended(store.as_ref(), record, state, failure).await;
    let output =
        tokio::time::timeout(SETTLEMENT_DEADLINE, wait_for_run_settlement(&services, run_id))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(output.result["state"], serde_json::to_value(state).unwrap());
    assert_ne!(output.exit_code(), 0);
    let persistent = tokio::time::timeout(
        SETTLEMENT_DEADLINE,
        wait_for_persisted_run_settlement(store.as_ref(), &local, run_id, std::future::pending()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(persistent.result["state"], serde_json::to_value(state).unwrap());
    assert_ne!(persistent.exit_code(), 0);
}

#[tokio::test]
async fn persistent_conflict_dispatch_reports_paused_run() {
    assert_suspended_settlement(RunState::Paused, PAUSED_RUN_SEED, None).await;
}

#[tokio::test]
async fn persistent_conflict_dispatch_reports_recovery_blocked_run() {
    assert_suspended_settlement(
        RunState::RecoveryBlocked,
        BLOCKED_RUN_SEED,
        Some(RunFailure::StopUnconfirmed),
    )
    .await;
}

#[test]
fn conflict_accept_requires_explicit_acceptance_before_checkout_mutation() {
    let fixture = common::repository();
    let tracked = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&tracked).unwrap();
    let output = command(&fixture, &["accept", OPERATION_ID, BRANCH_NAME, RUN_ID], true);
    assert!(!output.status.success());
    let body = reply(&output);
    assert_eq!(body["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(body["class"], "refused");
    assert_eq!(std::fs::read(&tracked).unwrap(), original);
}

#[test]
fn conflict_bundle_missing_operation_reports_typed_unavailable_state() {
    let fixture = common::repository();
    let output = command(&fixture, &["bundle", OPERATION_ID, BRANCH_NAME], true);
    assert!(!output.status.success());
    let body = reply(&output);
    assert_eq!(body["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(body["class"], "refused");
}

#[tokio::test]
async fn paused_conflict_draft_discard_and_accept_keep_agent_output_out_of_active_checkout() {
    let (fixture, operation_id, bundle) = paused_fixture().await;
    let source = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&source).unwrap();
    let discarded = recorded_proposal(&fixture, &bundle, DISCARD_SEED, common::TRACKED).await;
    let draft = command(&fixture, &["draft", &operation_id, FEATURE_BRANCH], true);
    assert!(draft.status.success(), "{}", reply(&draft));
    assert_eq!(reply(&draft)["result"]["runId"], discarded.to_hex());
    let discarded_id = discarded.to_hex();
    let proposal =
        command(&fixture, &["proposal", &operation_id, FEATURE_BRANCH, &discarded_id], true);
    assert!(proposal.status.success(), "{}", reply(&proposal));
    assert_eq!(reply(&proposal)["result"]["resolutions"][0]["path"], common::TRACKED);
    let discard =
        command(&fixture, &["discard", &operation_id, FEATURE_BRANCH, &discarded_id], true);
    assert!(discard.status.success(), "{}", reply(&discard));
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, discarded).await.unwrap().is_none());
    common::close_gui_owner_async(&store, &fixture.temp.path().join("app-data")).await;
    drop(store);
    assert_eq!(std::fs::read(&source).unwrap(), original);

    let untrusted = recorded_proposal(&fixture, &bundle, UNTRUSTED_SEED, UNTRUSTED_PATH).await;
    let untrusted_id = untrusted.to_hex();
    let refused = command(
        &fixture,
        &["accept", &operation_id, FEATURE_BRANCH, &untrusted_id, "--accepted"],
        true,
    );
    assert!(!refused.status.success());
    assert_eq!(reply(&refused)["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, untrusted).await.unwrap().is_some());
    common::close_gui_owner_async(&store, &fixture.temp.path().join("app-data")).await;
    drop(store);

    let accepted = recorded_proposal(&fixture, &bundle, ACCEPT_SEED, common::TRACKED).await;
    let accepted_id = accepted.to_hex();
    let accepted_output = command(
        &fixture,
        &["accept", &operation_id, FEATURE_BRANCH, &accepted_id, "--accepted"],
        true,
    );
    assert!(accepted_output.status.success(), "{}", reply(&accepted_output));
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, accepted).await.unwrap().is_none());
    let operation = gitvane_core::stack_commands::get_stack_operation_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap(),
        operation_id,
    )
    .await
    .unwrap();
    let shared_types::StackOperationState::Paused { pauses } = operation.state else {
        panic!("expected paused operation");
    };
    assert_eq!(pauses.len(), 1);
    assert_eq!(
        std::fs::read(Path::new(&pauses[0].worktree_path).join(common::TRACKED)).unwrap(),
        RESOLVED_CONTENT.as_bytes()
    );
}
