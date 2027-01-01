#[path = "../../store/tests/support/bus_seed.rs"]
mod bus_seed;
use bus_seed::{BusSeed, StoredBusMailboxRow, StoredBusPrincipal, StoredBusThread};

use crate::common;
use serde_json::{Value, json};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use store::open_app_sql_store;
use tempfile::TempDir;
use workspace_runtime::agent_bus::BusService;
const BRIDGE_BODY: &str = "review body";
const FIRST_COMMENT: &str = "comment-one";
const SECOND_COMMENT: &str = "comment-two";
const REVIEW_REF: &str = "review-one";
const SENTINEL_FILE: &str = "active-checkout.txt";
const SENTINEL_CONTENT: &str = "untouched\n";
const CHECKOUT_DIRECTORY: &str = "active-checkout";
const NOTE_THREAD: &str = "note-thread";
const PAGE_SIZE: usize = 1;
const SCOPED_RUN_SEED: u8 = 71;
const FOREIGN_RUN_SEED: u8 = 72;
const SCOPED_RUN_GROUP: &str = "scoped-bus";
const SCOPED_RUN_TASK: &str = "scoped-bus-task";
const SCOPED_RUN_THREAD: &str = "scoped-bus-thread";
const SCOPED_RUN_TIMESTAMP: i64 = 1;
const SCOPED_RUN_MAILBOX_CAP: i64 = 50;
const NOTE_THREAD_CREATED_AT_MS: i64 = 1;
const SCOPED_RUN_PAGE_LIMIT: usize = 1;
const STALE_GENERATION_DELTA: u64 = 1;

fn fixture() -> TempDir {
    let directory = tempfile::tempdir().expect("temporary app data");
    drop(BusSeed::open(directory.path()).expect("durable database"));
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
            required_isolation: IsolationClass::MicroVm,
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
    let seed = BusSeed::open(&root).expect("bus fixture");
    seed.put_principal(&StoredBusPrincipal::agent_run(&run_id_text, None, SCOPED_RUN_TIMESTAMP))
        .expect("run principal");
    seed.put_mailbox(&StoredBusMailboxRow {
        principal_id: run_id_text.clone(),
        mode: "accept".to_owned(),
        pending_cap: SCOPED_RUN_MAILBOX_CAP,
        changed_at_ms: SCOPED_RUN_TIMESTAMP,
        revision: 0,
    })
    .expect("run mailbox");
    seed.put_thread(&StoredBusThread::note(SCOPED_RUN_THREAD, SCOPED_RUN_TIMESTAMP))
        .expect("bus thread");
    drop(seed);
    ScopedBusFixture { repository, root, run_id_text, foreign_text }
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

#[tokio::test]
async fn run_bus_mailboxes_enforce_repository_and_principal_admission() {
    let ScopedBusFixture { repository, root, run_id_text, foreign_text } =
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
    assert!(String::from_utf8(human.stdout).expect("mailbox mode text").contains("hold"));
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
    assert!(human_text.contains("confirmed"));
}

#[test]
fn bus_send_release_and_mode_preserve_active_checkout() {
    let directory = fixture();
    let root = directory.path();
    let checkout = root.join(CHECKOUT_DIRECTORY);
    std::fs::create_dir(&checkout).expect("active checkout");
    let sentinel = checkout.join(SENTINEL_FILE);
    std::fs::write(&sentinel, SENTINEL_CONTENT).expect("sentinel");
    seed_note_thread(root);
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

fn seed_note_thread(root: &Path) {
    let seed = BusSeed::open(root).expect("bus fixture");
    seed.put_thread(&StoredBusThread::note(NOTE_THREAD, NOTE_THREAD_CREATED_AT_MS))
        .expect("note thread");
}

#[test]
fn bridge_uses_provider_pull_request_arguments_and_saves_lookup_failures() {
    let directory = fixture();
    let repository = common::repository();
    let checkout = repository.path;
    let output = invoke_scoped(
        directory.path(),
        &checkout,
        &[
            "bridge",
            REVIEW_REF,
            FIRST_COMMENT,
            "--body",
            BRIDGE_BODY,
            "--repository",
            "invalid-json",
            "--number",
            "12",
        ],
        false,
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).expect("text");
    assert!(text.contains("Saved in your messages only; agent lookup failed"));
    assert!(text.contains("provider review repository is invalid"));
    let inbox = json_success(directory.path(), &["inbox"], "agent.bus.inbox");
    let rows = inbox["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["message"]["body"], BRIDGE_BODY);
    let head = invoke(
        directory.path(),
        &["bridge", REVIEW_REF, SECOND_COMMENT, "--body", BRIDGE_BODY, "--head", "abc123"],
        false,
    );
    assert!(!head.status.success());
    let help = invoke(directory.path(), &["bridge", "--help"], false);
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout).expect("help").contains("as your own comment"));
}

#[test]
fn review_bridge_text_names_the_run_and_held_and_repeated_outcomes() {
    use shared_types::agent_bus::{BusPrincipalId, BusReviewBridge, BusThreadId};
    let run = AgentRunId::from_bytes([SCOPED_RUN_SEED; 16]);
    let mut bridge = BusReviewBridge {
        duplicate: false,
        held: false,
        receiving_run: Some(run),
        principal_id: BusPrincipalId("review".to_owned()),
        thread_id: BusThreadId("review-thread".to_owned()),
        review_ref: REVIEW_REF.to_owned(),
    };
    for (duplicate, held, expected) in [
        (false, false, "Sent to the agent and saved in your messages"),
        (false, true, "Saved in your messages; the agent message waits until you release it"),
        (true, false, "Already sent to the agent and saved in your messages"),
        (true, true, "Already saved; the agent message waits until you release it"),
    ] {
        bridge.duplicate = duplicate;
        bridge.held = held;
        let text = gitvane_cli::views::review_bridge(&bridge);
        assert_eq!(text, format!("review\treview-thread\t{REVIEW_REF}\trun={run}\t{expected}"));
    }
    bridge.receiving_run = None;
    assert!(
        gitvane_cli::views::review_bridge(&bridge)
            .ends_with("Previously saved in your messages only; no new message was sent")
    );
    bridge.duplicate = false;
    assert!(
        gitvane_cli::views::review_bridge(&bridge)
            .ends_with("Saved in your messages; no agent can receive it")
    );
}

#[tokio::test]
async fn repeated_gv_bridge_keeps_the_receiving_run_and_held_text() {
    let ScopedBusFixture { repository, root, run_id_text, .. } = scoped_bus_fixture().await;
    let store = Arc::new(open_app_sql_store(&root).expect("store"));
    let service = BusService::new(store.bus().expect("bus"));
    service.register_gui_human().await.expect("human");
    let run = AgentRunId::try_from(run_id_text.clone()).expect("run id");
    for (mode, comment, expected) in [
        ("accept", FIRST_COMMENT, "Already sent to the agent and saved in your messages"),
        ("hold", SECOND_COMMENT, "Already saved; the agent message waits until you release it"),
    ] {
        let changed = invoke_scoped(
            &root,
            &repository.path,
            &["mailbox-mode", &run_id_text, &run_id_text, "--set", mode],
            false,
        );
        assert!(changed.status.success(), "{}", String::from_utf8_lossy(&changed.stderr));
        let (bridge, failure) = service
            .bridge_review_comment(
                REVIEW_REF.to_owned(),
                comment.to_owned(),
                BRIDGE_BODY.to_owned(),
                Ok(vec![run]),
            )
            .await
            .expect("first send");
        assert!(failure.is_none());
        assert_eq!(bridge.receiving_run, Some(run));
        let output = invoke(&root, &["bridge", REVIEW_REF, comment, "--body", BRIDGE_BODY], false);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).expect("text");
        assert!(text.contains(&format!("run={run}")));
        assert!(text.trim_end().ends_with(expected));
    }
}
