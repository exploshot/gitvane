use crate::common;
use agents::{
    AgentRunFuture, AgentRunner, LeaseService, MicroVmBackendHandle, RepositoryLeaseFence,
    RunContext, RunHandle, RunnerLiveness, RunnerStopProof, RunnerStopReport, SystemLeaseClock,
};
use clap::Parser;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use gitvane_cli::Cli;
use serde_json::{Value, json};
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId};
use shared_types::agent_bus::{
    BusMessageKind, BusPageRequest, BusPrincipalId, BusThreadId, DeliveryState,
    SendBusMessageRequest,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunGroupId, RunKind, RunState, WorktreeDisposition,
};
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::microvm::{SessionEvent, TeardownReport};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{open_app_sql_store, open_migrated, sql_database_path};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const BRIDGE_BODY: &str = "review body";
const FIRST_COMMENT: &str = "comment-one";
const SECOND_COMMENT: &str = "comment-two";
const REVIEW_REF: &str = "review-one";
const SENTINEL_FILE: &str = "active-checkout.txt";
const SENTINEL_CONTENT: &str = "untouched\n";
const CHECKOUT_DIRECTORY: &str = "active-checkout";
const NOTE_THREAD: &str = "note-thread";
const PAGE_SIZE: usize = 1;
const COMMAND_COUNT: usize = 12;
const SCOPED_RUN_SEED: u8 = 71;
const FOREIGN_RUN_SEED: u8 = 72;
const SCOPED_RUN_GROUP: &str = "scoped-bus";
const SCOPED_RUN_TASK: &str = "scoped-bus-task";
const SCOPED_RUN_THREAD: &str = "scoped-bus-thread";
const SCOPED_RUN_BODY: &str = "held for run";
const SCOPED_RUN_KEY: &str = "scoped-bus-key";
const SCOPED_RUN_SECOND_KEY: &str = "scoped-bus-second-key";
const SCOPED_RUN_TIMESTAMP: i64 = 1;
const SCOPED_RUN_MAILBOX_CAP: i64 = 50;
const SCOPED_RUN_PAGE_LIMIT: usize = 1;
const SCOPED_RUN_START_CURSOR: i64 = 0;
const STALE_GENERATION_DELTA: u64 = 1;
const ESCAPED_BODY_CHARACTERS: usize = 400_000;
const CROSS_PROCESS_THREAD: &str = "cross-process-thread";
const CROSS_PROCESS_KEY: &str = "cross-process-send";
const CROSS_PROCESS_BODY: &str = "wake the running recipient";
const CROSS_PROCESS_TASK: &str = "cross-process-task";
const CROSS_PROCESS_INSTRUCTIONS: &str = "Review the repository";
const CROSS_PROCESS_APP_DATA: &str = "app-data";
const CROSS_PROCESS_SHELL: &str = "/bin/sh";
const CROSS_PROCESS_SHELL_FLAG: &str = "-c";
const CROSS_PROCESS_SHELL_ARGUMENT: &str = "exit 0";
const CROSS_PROCESS_GUEST: &str = "codex";
const CROSS_PROCESS_PATH_VARIABLE: &str = "PATH";
const CROSS_PROCESS_CREATED_AT_MS: i64 = 1;
const CROSS_PROCESS_SIGNAL_CAPACITY: usize = 4;
const CROSS_PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);
const CROSS_PROCESS_SETTLE_INTERVAL: Duration = Duration::from_secs(2);
const WAKE_DEADLINE: Duration = Duration::from_secs(15);
const MAILBOX_REVISION_STEP: i64 = 1;

struct DoorbellGuest {
    run_id: AgentRunId,
    fence: RepositoryLeaseFence,
    status: watch::Sender<RunnerLiveness>,
    events: Mutex<Option<mpsc::Receiver<SessionEvent>>>,
    _event_sender: mpsc::Sender<SessionEvent>,
    revisions: mpsc::Sender<u64>,
}

impl MicroVmBackendHandle for DoorbellGuest {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

    fn session_id(&self) -> MicroVmSessionId {
        MicroVmSessionId::try_from(self.run_id.to_hex()).expect("session ID")
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(&self) -> shared_errors::Result<mpsc::Receiver<SessionEvent>> {
        self.events
            .lock()
            .expect("guest events")
            .take()
            .ok_or(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id();
        Box::pin(async move {
            Ok(TeardownReport {
                session_id,
                scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }

    fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<agents::microvm::session::McpHostChannel> {
        let accepted = run_id == self.run_id && fence == self.fence;
        Box::pin(async move {
            if !accepted {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant });
            }
            agents::microvm::session::McpHostChannel::for_test(run_id)
        })
    }

    fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> AgentRunFuture<()> {
        let accepted = run_id == self.run_id && fence == self.fence;
        let revisions = self.revisions.clone();
        Box::pin(async move {
            if !accepted {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant });
            }
            revisions.send(revision).await.map_err(|_| Error::AgentTooling {
                reason: AgentToolingRejection::ProtocolRejected,
            })
        })
    }
}

struct DoorbellRunner {
    revisions: mpsc::Sender<u64>,
}

impl AgentRunner for DoorbellRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let revisions = self.revisions.clone();
        Box::pin(async move {
            assert!(context.guest_mcp.is_some());
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (event_sender, events) = mpsc::channel(CROSS_PROCESS_SIGNAL_CAPACITY);
            RunHandle::micro_vm(
                context.run_id,
                context.attempt,
                Box::new(DoorbellGuest {
                    run_id: context.run_id,
                    fence: context.lease_fence,
                    status,
                    events: Mutex::new(Some(events)),
                    _event_sender: event_sender,
                    revisions,
                }),
            )
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: shared_types::agent_runtime::RunAttempt,
        _fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct InProcessMcpHost;

impl RunMcpHost for InProcessMcpHost {
    fn register<'a>(
        &'a self,
        _grant: RunToolGrant,
        _role: AgentRole,
        _repository_identity: String,
        _effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn serve<'a>(
        &'a self,
        _channel: agents::microvm::session::McpHostChannel,
        _grant: RunToolGrant,
        _effective: EffectiveConfiguration,
        relay_attached: Arc<std::sync::atomic::AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            relay_attached.store(true, Ordering::Release);
            std::future::pending::<shared_errors::Result<()>>().await
        })
    }
}

fn fixture() -> TempDir {
    let directory = tempfile::tempdir().expect("temporary app data");
    let connection =
        open_migrated(&sql_database_path(directory.path())).expect("migrated database");
    drop(connection);
    directory
}

fn invoke(root: &Path, args: &[&str], json_output: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.env("GITVANE_DATA_DIR", root);
    if json_output {
        command.arg("--json");
    }
    command.args(["agent", "bus"]).args(args).output().expect("gv output")
}

fn invoke_scoped(root: &Path, repository: &Path, args: &[&str], json_output: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.env("GITVANE_DATA_DIR", root).arg("--repo").arg(repository);
    if json_output {
        command.arg("--json");
    }
    command.args(["agent", "bus"]).args(args).output().expect("scoped gv output")
}

fn scoped_json_success(root: &Path, repository: &Path, args: &[&str], command: &str) -> Value {
    let output = invoke_scoped(root, repository, args, true);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&output.stdout).expect("scoped JSON reply");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], command);
    reply["result"].clone()
}

fn scoped_run_record(run_id: AgentRunId, repository_id: String) -> store::AgentRunRecord {
    store::AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(SCOPED_RUN_GROUP.to_owned()).expect("run group"),
            repository_id,
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: SCOPED_RUN_TIMESTAMP,
            updated_at_ms: SCOPED_RUN_TIMESTAMP,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: SCOPED_RUN_TASK.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

struct ScopedBusFixture {
    repository: common::Fixture,
    root: PathBuf,
    bus: BusService,
    run_id_text: String,
    foreign_text: String,
}

async fn scoped_bus_fixture() -> ScopedBusFixture {
    let repository = common::repository();
    let root = repository.temp.path().join(SCOPED_RUN_TASK);
    let store = Arc::new(open_app_sql_store(&root).expect("run bus store"));
    let bus = BusService::new(store.bus().expect("run bus"));
    bus.register_gui_human().await.expect("human principal");
    let run_id = AgentRunId::from_bytes([SCOPED_RUN_SEED; 16]);
    let run_id_text = run_id.to_hex();
    let foreign_id = AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]);
    let foreign_text = foreign_id.to_hex();
    let repository_id =
        git_engine::repository_identity(repository.path.to_str().expect("repository path"))
            .expect("common directory")
            .to_str()
            .expect("common path")
            .to_owned();
    store.insert_agent_run(scoped_run_record(run_id, repository_id)).await.expect("scoped run");
    store
        .insert_agent_run(scoped_run_record(
            foreign_id,
            repository.temp.path().join("foreign").to_str().expect("foreign path").to_owned(),
        ))
        .await
        .expect("foreign run");
    let mut connection = open_migrated(&sql_database_path(&root)).expect("bus database");
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, created_at_ms) VALUES (?, 'agent_run', ?, ?)")
        .bind::<Text, _>(&run_id_text)
        .bind::<Text, _>(&run_id_text)
        .bind::<BigInt, _>(SCOPED_RUN_TIMESTAMP)
        .execute(&mut connection)
        .expect("run principal");
    diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES (?, 'accept', ?, ?)")
        .bind::<Text, _>(&run_id_text)
        .bind::<BigInt, _>(SCOPED_RUN_MAILBOX_CAP)
        .bind::<BigInt, _>(SCOPED_RUN_TIMESTAMP)
        .execute(&mut connection)
        .expect("run mailbox");
    diesel::sql_query("INSERT INTO bus_threads (id, kind, created_at_ms) VALUES (?, 'note', ?)")
        .bind::<Text, _>(SCOPED_RUN_THREAD)
        .bind::<BigInt, _>(SCOPED_RUN_TIMESTAMP)
        .execute(&mut connection)
        .expect("bus thread");
    drop(connection);
    ScopedBusFixture { repository, root, bus, run_id_text, foreign_text }
}

fn json_success(root: &Path, args: &[&str], command: &str) -> Value {
    let output = invoke(root, args, true);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&output.stdout).expect("JSON reply");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], command);
    reply["result"].clone()
}

#[test]
fn bus_command_tree_parses_all_capabilities() {
    let paths: [&[&str]; COMMAND_COUNT] = [
        &["agent", "bus", "inbox", "--after-seq", "0", "--limit", "1"],
        &["agent", "bus", "read", "delivery"],
        &["agent", "bus", "send", "--request", "{}"],
        &["agent", "bus", "ack", "delivery", "--claim-generation", "0"],
        &["agent", "bus", "mode"],
        &["agent", "bus", "mode", "--set", "hold"],
        &["agent", "bus", "release", "delivery"],
        &["agent", "bus", "bridge", REVIEW_REF, FIRST_COMMENT, "--body", BRIDGE_BODY],
        &["agent", "bus", "mailboxes", "0123456789abcdef0123456789abcdef"],
        &[
            "agent",
            "bus",
            "mailbox-mode",
            "0123456789abcdef0123456789abcdef",
            "principal",
            "--set",
            "hold",
        ],
        &[
            "agent",
            "bus",
            "held",
            "0123456789abcdef0123456789abcdef",
            "--recipient",
            "principal",
            "--after-seq",
            "0",
            "--limit",
            "1",
        ],
        &[
            "agent",
            "bus",
            "release-run",
            "0123456789abcdef0123456789abcdef",
            "principal",
            "delivery",
        ],
    ];
    assert_eq!(paths.len(), COMMAND_COUNT);
    for path in paths {
        let mut arguments = vec!["gv"];
        arguments.extend(path);
        assert!(Cli::try_parse_from(arguments).is_ok(), "{path:?}");
    }
}

#[tokio::test]
async fn run_bus_mailboxes_enforce_repository_and_principal_admission() {
    let ScopedBusFixture { repository, root, run_id_text, foreign_text, .. } =
        scoped_bus_fixture().await;

    let mailboxes = scoped_json_success(
        &root,
        &repository.path,
        &["mailboxes", &run_id_text],
        "agent.bus.mailboxes",
    );
    assert_eq!(mailboxes.as_array().expect("mailboxes").len(), SCOPED_RUN_PAGE_LIMIT);
    assert_eq!(mailboxes[0]["principalId"], run_id_text);
    assert_eq!(mailboxes[0]["mode"], "accept");
    let human = invoke_scoped(&root, &repository.path, &["mailboxes", &run_id_text], false);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).expect("mailboxes text").contains(&run_id_text));

    let changed = scoped_json_success(
        &root,
        &repository.path,
        &["mailbox-mode", &run_id_text, &run_id_text, "--set", "hold"],
        "agent.bus.mailbox-mode",
    );
    assert_eq!(changed, "hold");
    let human = invoke_scoped(
        &root,
        &repository.path,
        &["mailbox-mode", &run_id_text, &run_id_text, "--set", "hold"],
        false,
    );
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).expect("mailbox mode text").contains("Hold"));
    let mailboxes = scoped_json_success(
        &root,
        &repository.path,
        &["mailboxes", &run_id_text],
        "agent.bus.mailboxes",
    );
    assert_eq!(mailboxes[0]["mode"], "hold");
    let denied = invoke_scoped(
        &root,
        &repository.path,
        &["mailbox-mode", &run_id_text, "not-a-run-principal", "--set", "refuse"],
        true,
    );
    assert!(!denied.status.success());
    let denied: Value = serde_json::from_slice(&denied.stdout).expect("principal refusal");
    assert_eq!(denied["code"], "agent_bus_grant_denied");
    let foreign = invoke_scoped(&root, &repository.path, &["mailboxes", &foreign_text], true);
    assert!(!foreign.status.success());
    let foreign: Value = serde_json::from_slice(&foreign.stdout).expect("foreign run refusal");
    assert_eq!(foreign["code"], "repository_not_in_session");
}

#[tokio::test]
async fn run_bus_held_page_and_release_preserve_authorization_and_invalid_reference() {
    let ScopedBusFixture { repository, root, bus, run_id_text, .. } = scoped_bus_fixture().await;
    bus.set_run_mailbox_mode(
        AgentRunId::from_bytes([SCOPED_RUN_SEED; 16]),
        BusPrincipalId(run_id_text.clone()),
        shared_types::agent_bus::MailboxMode::Hold,
    )
    .await
    .expect("held run mailbox");

    bus.send_gui(SendBusMessageRequest {
        thread_id: BusThreadId(SCOPED_RUN_THREAD.to_owned()),
        recipients: vec![BusPrincipalId(run_id_text.clone())],
        kind: BusMessageKind::Note,
        body: SCOPED_RUN_BODY.to_owned(),
        idempotency_key: SCOPED_RUN_KEY.to_owned(),
        parent_message_id: None,
    })
    .await
    .expect("held run delivery");
    let held = scoped_json_success(
        &root,
        &repository.path,
        &["held", &run_id_text, "--recipient", &run_id_text, "--after-seq", "0", "--limit", "1"],
        "agent.bus.held",
    );
    assert_eq!(held["rows"].as_array().expect("held rows").len(), SCOPED_RUN_PAGE_LIMIT);
    assert_eq!(held["rows"][0]["state"], "held");
    let delivery_id = held["rows"][0]["id"].as_str().expect("held delivery");
    let human = invoke_scoped(
        &root,
        &repository.path,
        &["held", &run_id_text, "--recipient", &run_id_text],
        false,
    );
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).expect("held text").contains(delivery_id));
    let wrong_recipient = invoke_scoped(
        &root,
        &repository.path,
        &["held", &run_id_text, "--recipient", "not-a-run-principal"],
        true,
    );
    assert!(!wrong_recipient.status.success());
    let wrong_recipient: Value =
        serde_json::from_slice(&wrong_recipient.stdout).expect("held refusal");
    assert_eq!(wrong_recipient["code"], "agent_bus_grant_denied");
    let released = scoped_json_success(
        &root,
        &repository.path,
        &["release-run", &run_id_text, &run_id_text, delivery_id],
        "agent.bus.release-run",
    );
    assert_eq!(released, delivery_id);
    let released_again = invoke_scoped(
        &root,
        &repository.path,
        &["release-run", &run_id_text, &run_id_text, delivery_id],
        true,
    );
    assert!(!released_again.status.success());
    let released_again: Value =
        serde_json::from_slice(&released_again.stdout).expect("release refusal");
    assert_eq!(released_again["code"], "agent_bus_invalid_reference");

    bus.send_gui(SendBusMessageRequest {
        thread_id: BusThreadId(SCOPED_RUN_THREAD.to_owned()),
        recipients: vec![BusPrincipalId(run_id_text.clone())],
        kind: BusMessageKind::Note,
        body: SCOPED_RUN_BODY.to_owned(),
        idempotency_key: SCOPED_RUN_SECOND_KEY.to_owned(),
        parent_message_id: None,
    })
    .await
    .expect("second held run delivery");
    let gui_held = bus
        .held_run_page(
            AgentRunId::from_bytes([SCOPED_RUN_SEED; 16]),
            BusPageRequest {
                recipient: BusPrincipalId(run_id_text.clone()),
                after_seq: SCOPED_RUN_START_CURSOR,
                limit: SCOPED_RUN_PAGE_LIMIT as u32,
            },
        )
        .await
        .expect("GUI held page");
    assert_eq!(gui_held.rows.len(), SCOPED_RUN_PAGE_LIMIT);
    assert_eq!(gui_held.rows[0].state, DeliveryState::Held);
    let held = scoped_json_success(
        &root,
        &repository.path,
        &["held", &run_id_text, "--recipient", &run_id_text],
        "agent.bus.held",
    );
    let second_delivery = held["rows"][0]["id"].as_str().expect("second held delivery");
    assert_eq!(second_delivery, gui_held.rows[0].id.0);
    let human = invoke_scoped(
        &root,
        &repository.path,
        &["release-run", &run_id_text, &run_id_text, second_delivery],
        false,
    );
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).expect("release text").contains(second_delivery));
}

#[test]
fn bus_inbox_pages_read_ack_and_human_output_show_principals_and_state() {
    let directory = fixture();
    let root = directory.path();
    let first = json_success(
        root,
        &["bridge", REVIEW_REF, FIRST_COMMENT, "--body", BRIDGE_BODY],
        "agent.bus.bridge",
    );
    assert_eq!(first["reviewRef"], REVIEW_REF);
    assert!(first["principalId"].as_str().is_some());
    let second = json_success(
        root,
        &["bridge", REVIEW_REF, SECOND_COMMENT, "--body", BRIDGE_BODY],
        "agent.bus.bridge",
    );
    assert_eq!(first["threadId"], second["threadId"]);
    let page =
        json_success(root, &["inbox", "--after-seq", "0", "--limit", "1"], "agent.bus.inbox");
    assert_eq!(page["rows"].as_array().expect("rows").len(), PAGE_SIZE);
    assert_eq!(page["hasMore"], true);
    let delivery_id = page["rows"][0]["delivery"]["id"].as_str().expect("delivery id");
    let next_seq = page["nextSeq"].as_i64().expect("next sequence").to_string();
    let next =
        json_success(root, &["inbox", "--after-seq", &next_seq, "--limit", "1"], "agent.bus.inbox");
    assert_eq!(next["rows"].as_array().expect("next rows").len(), PAGE_SIZE);
    assert_eq!(next["hasMore"], false);
    let delivery = json_success(root, &["read", delivery_id], "agent.bus.read");
    assert_eq!(delivery["state"], "pending");
    assert_eq!(delivery["message"]["sender"], first["principalId"]);
    assert_eq!(delivery["message"]["body"], BRIDGE_BODY);
    let generation = delivery["claimGeneration"].as_u64().expect("generation");
    let stale = (generation + STALE_GENERATION_DELTA).to_string();
    let rejected = invoke(root, &["ack", delivery_id, "--claim-generation", &stale], true);
    assert!(!rejected.status.success());
    let rejected: Value = serde_json::from_slice(&rejected.stdout).expect("stale ack reply");
    assert_eq!(rejected["code"], "agent_bus_invalid_reference");
    let generation = generation.to_string();
    let receipt = json_success(
        root,
        &["ack", delivery_id, "--claim-generation", &generation],
        "agent.bus.ack",
    );
    assert_eq!(receipt["deliveryId"], delivery_id);
    assert_eq!(receipt["state"], "acked");
    let human = invoke(root, &["inbox", "--after-seq", "0", "--limit", "1"], false);
    assert!(human.status.success());
    let human_text = String::from_utf8(human.stdout).expect("human output");
    assert!(human_text.contains(delivery_id));
    assert!(human_text.contains(first["principalId"].as_str().expect("principal")));
    assert!(human_text.contains("Acked"));
}

#[test]
fn bus_send_release_and_mode_preserve_active_checkout() {
    let directory = fixture();
    let root = directory.path();
    let checkout = root.join(CHECKOUT_DIRECTORY);
    std::fs::create_dir(&checkout).expect("active checkout");
    let sentinel = checkout.join(SENTINEL_FILE);
    std::fs::write(&sentinel, SENTINEL_CONTENT).expect("sentinel");
    let mut connection = open_migrated(&sql_database_path(root)).expect("database");
    connection
        .batch_execute(
            "INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('note-thread', 'note', 1)",
        )
        .expect("bus fixture");
    drop(connection);
    let held_mode = json_success(root, &["mode", "--set", "hold"], "agent.bus.mode");
    assert_eq!(held_mode, "hold");
    let request = json!({
        "threadId": NOTE_THREAD,
        "recipients": ["gui-human"],
        "kind": "note",
        "body": "message to held human",
        "idempotencyKey": "held-key",
        "parentMessageId": null
    })
    .to_string();
    let sent = json_success(root, &["send", "--request", &request], "agent.bus.send");
    assert_eq!(sent["sender"], "gui-human");
    let page = json_success(root, &["inbox", "--after-seq", "0"], "agent.bus.inbox");
    let receipts = page["rows"][0]["receipts"].as_array().expect("receipts");
    assert_eq!(receipts.len(), PAGE_SIZE);
    assert_eq!(receipts[0]["state"], "held");
    let delivery_id = receipts[0]["id"].as_str().expect("held delivery");
    let released = json_success(root, &["release", delivery_id], "agent.bus.release");
    assert_eq!(released, delivery_id);
    let page = json_success(root, &["inbox", "--after-seq", "0"], "agent.bus.inbox");
    assert_eq!(page["rows"][0]["receipts"][0]["state"], "pending");
    let accepted_mode = json_success(root, &["mode", "--set", "accept"], "agent.bus.mode");
    assert_eq!(accepted_mode, "accept");
    let mode = json_success(root, &["mode", "--set", "hold"], "agent.bus.mode");
    assert_eq!(mode, "hold");
    let mode = json_success(root, &["mode"], "agent.bus.mode");
    assert_eq!(mode, "hold");
    let human_mode = invoke(root, &["mode"], false);
    assert!(human_mode.status.success());
    assert!(String::from_utf8(human_mode.stdout).expect("human mode").contains("gui-human"));
    assert_eq!(std::fs::read_to_string(sentinel).expect("sentinel content"), SENTINEL_CONTENT);
}

#[tokio::test]
async fn gv_process_mailbox_mode_and_send_wake_live_gui_run_services_recipient() {
    let repository = common::repository();
    let root = repository.temp.path().join(CROSS_PROCESS_APP_DATA);
    let store = Arc::new(open_app_sql_store(&root).expect("GUI store"));
    let gui = BusService::new(store.bus().expect("GUI bus"));
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository.path).expect("repository identity"),
            &repository.path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("run leases"),
    );
    let mut launch = RunLaunchConfig::default();
    launch.register_local_task_ref(CROSS_PROCESS_TASK.to_owned()).expect("task reference");
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(CROSS_PROCESS_SHELL),
            vec![
                OsString::from(CROSS_PROCESS_SHELL_FLAG),
                OsString::from(CROSS_PROCESS_SHELL_ARGUMENT),
            ],
            vec![(
                OsString::from(CROSS_PROCESS_PATH_VARIABLE),
                std::env::var_os(CROSS_PROCESS_PATH_VARIABLE).expect("runner PATH"),
            )],
        )
        .expect("launch profile");
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            CROSS_PROCESS_GUEST.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("guest profile");
    let (revisions, mut received) = mpsc::channel(CROSS_PROCESS_SIGNAL_CAPACITY);
    let services = RunServices::new(
        scope,
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("GUI run services")
    .with_mcp_host(Arc::new(InProcessMcpHost))
    .with_bus(gui.clone())
    .with_runner_for_test(Arc::new(DoorbellRunner { revisions }));
    services.reconcile().await.expect("startup reconciliation");
    let run = services
        .submit(
            AgentRunRequest::new(
                AgentRunId::generate().expect("run ID"),
                repository.path.to_str().expect("repository path").to_owned(),
                RunKind::Reviewer,
                CROSS_PROCESS_TASK.to_owned(),
                IsolationClass::MicroVm,
                AgentRunInput::new(
                    BoundedText::new(CROSS_PROCESS_INSTRUCTIONS.to_owned()).expect("instructions"),
                    vec![],
                )
                .expect("run input"),
            )
            .expect("run request"),
        )
        .await
        .expect("running recipient");
    assert_eq!(run.state, RunState::Running);
    let recipient = BusPrincipalId(run.run_id.to_hex());
    gui.bind_run(
        run.run_id,
        store.get_agent_run(run.run_id).await.expect("stored run").lease_fence.expect("run fence"),
    )
    .await
    .expect("run principal");
    tokio::time::timeout(WAKE_DEADLINE, async {
        while !gui.has_subscriber_for_test(&recipient).expect("subscriber state") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("subscription readiness");
    let human = gui.register_gui_human().await.expect("GUI human");
    let mut connection = open_migrated(&sql_database_path(&root)).expect("database");
    connection
        .batch_execute(&format!(
            "INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('{CROSS_PROCESS_THREAD}', 'note', {CROSS_PROCESS_CREATED_AT_MS})"
        ))
        .expect("inbox thread");
    drop(connection);
    gui.set_mailbox_mode_by_human(
        human,
        recipient.clone(),
        shared_types::agent_bus::MailboxMode::Accept,
    )
    .await
    .expect("accept inbox");
    let mode_revision = tokio::time::timeout(WAKE_DEADLINE, received.recv())
        .await
        .expect("mailbox mode deadline")
        .expect("mailbox mode doorbell");
    assert!(mode_revision > 0);
    assert!(gui.pending_delivery_sequences(&recipient).await.expect("empty inbox").is_empty());
    tokio::time::sleep(CROSS_PROCESS_SETTLE_INTERVAL).await;
    while received.try_recv().is_ok() {}
    let run_id = run.run_id.to_hex();
    let held = scoped_json_success(
        &root,
        &repository.path,
        &["mailbox-mode", &run_id, &run_id, "--set", "hold"],
        "agent.bus.mailbox-mode",
    );
    assert_eq!(held, "hold");
    let held_revision = tokio::time::timeout(WAKE_DEADLINE, received.recv())
        .await
        .expect("held mailbox deadline")
        .expect("held mailbox doorbell");
    assert!(held_revision > mode_revision);
    assert!(gui.pending_delivery_sequences(&recipient).await.expect("empty held inbox").is_empty());
    let mailboxes = gui.run_mailboxes(run.run_id).await.expect("durable mailbox mode");
    assert!(mailboxes.len() >= PAGE_SIZE);
    let mailbox =
        mailboxes.iter().find(|mailbox| mailbox.principal_id == recipient).expect("run mailbox");
    assert_eq!(mailbox.mode, shared_types::agent_bus::MailboxMode::Hold);
    let held_store_revision = mailbox.revision;
    let accepted = scoped_json_success(
        &root,
        &repository.path,
        &["mailbox-mode", &run_id, &run_id, "--set", "accept"],
        "agent.bus.mailbox-mode",
    );
    assert_eq!(accepted, "accept");
    let accepted_store_revision = gui
        .run_mailbox_revisions(&recipient)
        .await
        .expect("accepted durable revision")
        .into_iter()
        .find(|mailbox| mailbox.principal_id == recipient.0)
        .expect("run mailbox revision")
        .revision;
    assert_eq!(accepted_store_revision, held_store_revision + MAILBOX_REVISION_STEP);
    let accepted_revision = tokio::time::timeout(WAKE_DEADLINE, received.recv())
        .await
        .expect("accepted mailbox deadline")
        .expect("accepted mailbox doorbell");
    assert!(accepted_revision > held_revision);
    let request = json!({
        "threadId": CROSS_PROCESS_THREAD,
        "recipients": [recipient.0.clone()],
        "kind": "note",
        "body": CROSS_PROCESS_BODY,
        "idempotencyKey": CROSS_PROCESS_KEY,
        "parentMessageId": null
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--json")
        .args(["agent", "bus", "send", "--request", &request])
        .env("GITVANE_DATA_DIR", &root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gv send");
    let completed = tokio::time::timeout(WAKE_DEADLINE, async {
        loop {
            if child.try_wait().expect("poll gv send").is_some() {
                break;
            }
            tokio::time::sleep(CROSS_PROCESS_POLL_INTERVAL).await;
        }
    })
    .await;
    if completed.is_err() {
        child.kill().expect("kill stalled gv send");
        child.wait().expect("reap stalled gv send");
        panic!("gv send deadline");
    }
    let output = child.wait_with_output().expect("gv send output");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&output.stdout).expect("gv send JSON");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "agent.bus.send");
    let sent_sequence = reply["result"]["seq"].as_i64().expect("sent sequence");
    let delivery_revision = tokio::time::timeout(WAKE_DEADLINE, received.recv())
        .await
        .expect("delivery deadline")
        .expect("driver doorbell");
    assert!(delivery_revision > accepted_revision);
    let pending = gui.pending_delivery_sequences(&recipient).await.expect("durable inbox");
    assert!(pending.contains(&sent_sequence));
    assert_eq!(services.get(run.run_id).await.expect("live run").state, RunState::Running);
}

#[test]
fn bus_human_and_json_errors_are_typed() {
    let directory = fixture();
    let root = directory.path();
    let failure = invoke(root, &["read", "missing-delivery"], true);
    assert!(!failure.status.success());
    assert!(failure.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&failure.stdout).expect("failure reply");
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "agent_bus_invalid_reference");
    assert_eq!(reply["class"], "invalid_input");
    let human = invoke(root, &["read", "missing-delivery"], false);
    assert!(!human.status.success());
    assert!(human.stdout.is_empty());
    assert!(
        String::from_utf8(human.stderr)
            .expect("human error")
            .contains("bus message reference is invalid")
    );
    let invalid = invoke(root, &["send", "--request", "{}"], true);
    assert!(!invalid.status.success());
    let reply: Value = serde_json::from_slice(&invalid.stdout).expect("invalid request reply");
    assert_eq!(reply["code"], "validation");
}

#[tokio::test]
async fn bus_send_accepts_large_escaped_body_within_shared_body_limit() {
    let directory = fixture();
    let root = directory.path();
    json_success(root, &["mode"], "agent.bus.mode");
    let mut connection = open_migrated(&sql_database_path(root)).expect("database");
    connection
        .batch_execute(
            "INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('note-thread', 'note', 1)",
        )
        .expect("note thread");
    drop(connection);
    let escaped_body = "\\u0061".repeat(ESCAPED_BODY_CHARACTERS);
    let request = format!(
        r#"{{"threadId":"{NOTE_THREAD}","recipients":["gui-human"],"kind":"note","body":"{escaped_body}","idempotencyKey":"escaped-body","parentMessageId":null}}"#
    );
    let output = gitvane_cli::commands::agent_bus::run(
        gitvane_cli::commands::agent_bus::BusCommand::Send { request },
        root,
    )
    .await
    .expect("send escaped body");
    assert_eq!(output.command, "agent.bus.send");
    assert_eq!(output.result["body"].as_str().expect("body").len(), ESCAPED_BODY_CHARACTERS);
}
