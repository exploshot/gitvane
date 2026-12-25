use crate::common;

use common::{assert_failure, json_in_isolated as json_in, repository};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn auto(repo: &Path, args: &[&str]) -> (i32, Value) {
    let mut command = vec!["review", "auto"];
    command.extend_from_slice(args);
    json_in(repo, command)
}

#[test]
fn review_auto_on_status_and_off_round_trip() {
    let fixture = repository();
    let (code, switched) = auto(&fixture.path, &["on", "--mine", "--limit", "3"]);
    assert_eq!(code, 0, "{switched}");
    let (code, status) = auto(&fixture.path, &["status"]);
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["result"]["ownSettings"], true);
    assert_eq!(status["result"]["settings"]["checkOwn"], true);
    assert_eq!(status["result"]["settings"]["prepareRequested"], false);
    assert_eq!(status["result"]["settings"]["dailyLimit"], 3);
    assert_eq!(status["result"]["startedToday"], 0);
    let (code, switched) = auto(&fixture.path, &["off"]);
    assert_eq!(code, 0, "{switched}");
    let (code, status) = auto(&fixture.path, &["status"]);
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["result"]["settings"]["checkOwn"], false);
    assert_eq!(status["result"]["settings"]["prepareRequested"], false);
}

#[test]
fn review_auto_is_refused_for_a_remote_repository() {
    let fixture = repository();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(&fixture.path)
        .args(["--grant", "label", "--json", "review", "auto", "on"])
        .env(common::GITVANE_DATA_DIR, common::isolated_data_dir(&fixture.path))
        .output()
        .unwrap();
    let reply = serde_json::from_slice(&output.stdout).expect("gv JSON reply");
    assert_failure(&reply, "validation", "invalid_input");
}
