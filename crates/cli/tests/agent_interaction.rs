use clap::Parser;
use gitvane_cli::Cli;
use serde_json::Value;
use std::process::Command;

#[path = "agent_bus_interaction.rs"]
mod bus;
#[path = "agent_conflict_interaction.rs"]
mod conflict;
#[path = "agent_tool_interaction.rs"]
mod tool;

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const INTERACTION_INVOCATIONS: usize = 22;

#[test]
fn agent_interaction_tree_parses_all_ipc_capabilities() {
    let paths: [&[&str]; INTERACTION_INVOCATIONS] = [
        &["agent", "bus", "inbox"],
        &["agent", "bus", "read", "delivery"],
        &["agent", "bus", "send", "--request", "{}"],
        &["agent", "bus", "ack", "delivery", "--claim-generation", "1"],
        &["agent", "bus", "mode"],
        &["agent", "bus", "mode", "--set", "hold"],
        &["agent", "bus", "release", "delivery"],
        &["agent", "bus", "bridge", "review", "comment", "--body", "body"],
        &["agent", "tool", "status"],
        &["agent", "tool", "calls", RUN_ID],
        &["agent", "tool", "grant-preview", RUN_ID],
        &["agent", "tool", "grant-approve", RUN_ID, "--tools", "[]"],
        &["agent", "tool", "server", "server", "--definition-digest", "digest", "--active", "true"],
        &["agent", "tool", "scope"],
        &["agent", "tool", "scope", "--set", "per-run"],
        &["agent", "conflict", "available"],
        &["agent", "conflict", "bundle", "operation", "branch"],
        &["agent", "conflict", "dispatch", "operation", "branch", "account", "model"],
        &["agent", "conflict", "proposal", "operation", "branch", RUN_ID],
        &["agent", "conflict", "draft", "operation", "branch"],
        &["agent", "conflict", "discard", "operation", "branch", RUN_ID],
        &["agent", "conflict", "accept", "operation", "branch", RUN_ID, "--accepted"],
    ];
    assert_eq!(paths.len(), INTERACTION_INVOCATIONS);
    for path in paths {
        let mut arguments = vec!["gv"];
        arguments.extend(path);
        assert!(Cli::try_parse_from(arguments).is_ok(), "{path:?}");
    }
}

#[test]
fn remote_bus_request_refuses_instead_of_reading_local_inbox() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            "unavailable-runtime",
            "--grant",
            "remote-repository",
            "--json",
            "agent",
            "bus",
            "inbox",
        ])
        .env("GITVANE_DATA_DIR", directory.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "validation");
    assert!(reply["message"].as_str().unwrap().contains("local session"));
    assert!(!store::sql_database_path(directory.path()).exists());
}

#[test]
fn explicit_missing_repository_refuses_bus_request() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(directory.path().join("missing-repository"))
        .args(["--json", "agent", "bus", "inbox"])
        .env("GITVANE_DATA_DIR", directory.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "validation");
    assert!(!store::sql_database_path(directory.path()).exists());
}
