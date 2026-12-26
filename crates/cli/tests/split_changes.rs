use std::io::Write;
use std::process::{Command, Stdio};

use clap::Parser;
use serde_json::{Value, json};

use crate::common::{self, configure_identity, gv_in, json_in, repository};

#[test]
fn split_list_and_create_accept_a_file_plan_and_preserve_every_working_file() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    fixture.repo.config().unwrap().set_bool("commit.gpgsign", false).unwrap();
    let file = fixture.path.join(common::TRACKED);
    let content = b"changed\r\nlast line";
    std::fs::write(&file, content).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["split", "list"]);
    assert_eq!(exit, 0, "{reply}");
    let listing = &reply["result"];
    assert_eq!(listing["blocks"].as_array().unwrap().len(), 1);
    let table = gv_in(&fixture.path, ["split", "list"]);
    assert!(table.status.success());
    let text = String::from_utf8(table.stdout).unwrap();
    assert!(text.contains("Fingerprint:"));
    assert!(text.contains(common::TRACKED));
    let row = text.lines().find(|line| line.ends_with(common::TRACKED)).unwrap();
    assert_eq!(row.find("Hunk"), Some(7));
    assert_eq!(row.as_bytes()[17], b' ');
    let plan = json!({"fingerprint": listing["fingerprint"], "commits": [{"message": "part one", "blocks": [1]}]});
    let directory = tempfile::tempdir().unwrap();
    let plan_path = directory.path().join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
    let (exit, reply) =
        json_in(&fixture.path, ["split", "create", "--plan", plan_path.to_str().unwrap()]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["commits"].as_array().unwrap().len(), 1);
    assert!(reply["result"]["stopped"].is_null());
    assert_eq!(std::fs::read(file).unwrap(), content);
    assert_eq!(
        fixture.repo.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap(),
        fixture.head
    );
}

#[test]
fn split_create_accepts_a_plan_from_standard_input() {
    let fixture = repository();
    configure_identity(&fixture.repo);
    fixture.repo.config().unwrap().set_bool("commit.gpgsign", false).unwrap();
    let file = fixture.path.join(common::TRACKED);
    let content = b"stdin plan\n";
    std::fs::write(&file, content).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["split", "list"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["blocks"].as_array().unwrap().len(), 1);
    let plan = json!({"fingerprint": reply["result"]["fingerprint"], "commits": [{"message": "stdin commit", "blocks": [1]}]});
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--repo",
            fixture.path.to_str().unwrap(),
            "--json",
            "split",
            "create",
            "--plan",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&serde_json::to_vec(&plan).unwrap()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["result"]["commits"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(file).unwrap(), content);
}

#[test]
fn split_commands_are_registered_in_the_clap_tree() {
    let listed = gitvane_cli::Cli::try_parse_from(["gv", "split", "list", "--json"]).unwrap();
    assert!(listed.global.json);
    let created =
        gitvane_cli::Cli::try_parse_from(["gv", "split", "create", "--plan", "-"]).unwrap();
    assert!(matches!(created.command, gitvane_cli::commands::Command::Split { .. }));
    assert!(gitvane_cli::Cli::try_parse_from(["gv", "split", "create"]).is_err());
}
