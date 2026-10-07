use clap::Parser;
use diesel::connection::SimpleConnection;
use gitvane_cli::Cli;
use serde_json::{Value, json};
use shared_types::agent_bus::BusPrincipalId;
use std::path::Path;
use std::process::{Command, Output};
use store::{open_app_sql_store, open_migrated, sql_database_path};
use tempfile::TempDir;
use workspace_runtime::agent_bus::BusService;

const BRIDGE_BODY: &str = "review body";
const FIRST_COMMENT: &str = "comment-one";
const SECOND_COMMENT: &str = "comment-two";
const REVIEW_REF: &str = "review-one";
const SENTINEL_FILE: &str = "active-checkout.txt";
const SENTINEL_CONTENT: &str = "untouched\n";
const CHECKOUT_DIRECTORY: &str = "active-checkout";
const AGENT_PRINCIPAL: &str = "agent-recipient";
const NOTE_THREAD: &str = "note-thread";
const PAGE_SIZE: usize = 1;
const COMMAND_COUNT: usize = 8;
const STALE_GENERATION_DELTA: u64 = 1;
const ESCAPED_BODY_CHARACTERS: usize = 400_000;
const RUNNING_RECIPIENT: &str = "0123456789abcdef0123456789abcdef";
const CROSS_PROCESS_THREAD: &str = "cross-process-thread";
const CROSS_PROCESS_KEY: &str = "cross-process-send";
const CROSS_PROCESS_BODY: &str = "wake the running recipient";
const WAKE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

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

fn json_success(root: &Path, args: &[&str], command: &str) -> Value {
    let output = invoke(root, args, true);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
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
    ];
    assert_eq!(paths.len(), COMMAND_COUNT);
    for path in paths {
        let mut arguments = vec!["gv"];
        arguments.extend(path);
        assert!(Cli::try_parse_from(arguments).is_ok(), "{path:?}");
    }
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
        .batch_execute("INSERT INTO bus_principals (id, kind, created_at_ms) VALUES ('agent-recipient', 'agent_session', 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('note-thread', 'note', 1)")
        .expect("bus fixture");
    drop(connection);
    let request = json!({
        "threadId": NOTE_THREAD,
        "recipients": [AGENT_PRINCIPAL],
        "kind": "note",
        "body": "message to held agent",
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
async fn gv_process_send_wakes_gui_hosted_running_recipient_from_durable_poll() {
    let directory = fixture();
    let root = directory.path();
    let mut connection = open_migrated(&sql_database_path(root)).expect("database");
    connection
        .batch_execute(&format!(
            "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES ('{RUNNING_RECIPIENT}', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'active', 1, 1); INSERT INTO bus_principals (id, kind, run_id, owner_instance, owner_fence, created_at_ms) VALUES ('{RUNNING_RECIPIENT}', 'agent_run', '{RUNNING_RECIPIENT}', 'gui-owner', 1, 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('{CROSS_PROCESS_THREAD}', 'note', 1)"
        ))
        .expect("running recipient");
    drop(connection);
    let store = std::sync::Arc::new(open_app_sql_store(root).expect("GUI store"));
    let gui = BusService::new(store.bus().expect("GUI bus"));
    let human = gui.register_gui_human().await.expect("GUI human");
    let recipient = BusPrincipalId(RUNNING_RECIPIENT.to_owned());
    gui.set_mailbox_mode_by_human(
        human,
        recipient.clone(),
        shared_types::agent_bus::MailboxMode::Accept,
    )
    .await
    .expect("accept inbox");
    let (subscription, mut changes, _) =
        gui.subscribe_recipient(recipient.clone(), 0).expect("GUI subscription");
    let mut observed = gui.pending_delivery_sequences(&recipient).await.expect("initial inbox");
    assert!(observed.is_empty());
    let request = json!({
        "threadId": CROSS_PROCESS_THREAD,
        "recipients": [RUNNING_RECIPIENT],
        "kind": "note",
        "body": CROSS_PROCESS_BODY,
        "idempotencyKey": CROSS_PROCESS_KEY,
        "parentMessageId": null
    })
    .to_string();
    let sent = json_success(root, &["send", "--request", &request], "agent.bus.send");
    gui.poll_pending_delivery(&recipient, &mut observed).await.expect("durable poll");
    tokio::time::timeout(WAKE_DEADLINE, changes.changed())
        .await
        .expect("inbox wake deadline")
        .expect("inbox wake");
    assert!(sent["seq"].as_i64().is_some_and(|sequence| observed.contains(&sequence)));
    changes.borrow_and_update();
    gui.poll_pending_delivery(&recipient, &mut observed).await.expect("repeat durable poll");
    assert!(!changes.has_changed().expect("repeat wake state"));
    gui.finish_subscription(subscription.subscription_id).expect("subscription cleanup");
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

#[test]
fn bus_send_accepts_large_escaped_body_within_shared_body_limit() {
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
    let message = json_success(root, &["send", "--request", &request], "agent.bus.send");
    assert_eq!(message["body"].as_str().expect("body").len(), ESCAPED_BODY_CHARACTERS);
}
