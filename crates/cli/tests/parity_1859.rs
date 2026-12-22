use std::process::Command;

use serde_json::{Value, json};

fn run(data: &std::path::Path, arguments: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .args(arguments)
        .arg("--json")
        .output()
        .expect("gv process");
    serde_json::from_slice(&output.stdout).expect("JSON response")
}

#[test]
fn recent_set_persists_entries_and_rejects_duplicate_paths() {
    let data = tempfile::tempdir().expect("data directory");
    let entry = json!([{"path": "/missing-repository", "openedAt": 42}]).to_string();
    let saved = run(data.path(), &["repo", "recent", "set", "--profile", "e2e", &entry]);
    assert_eq!(saved["status"], "success");
    assert_eq!(saved["command"], "repo.recent.set");
    let listed = run(data.path(), &["repo", "recent", "list", "--profile", "e2e"]);
    assert_eq!(listed["result"][0]["path"], "/missing-repository");
    assert_eq!(listed["result"][0]["availability"], "missing");
    let duplicate = json!([
        {"path": "/missing-repository", "openedAt": 1},
        {"path": "/missing-repository", "openedAt": 2}
    ])
    .to_string();
    let failed = run(data.path(), &["repo", "recent", "set", "--profile", "e2e", &duplicate]);
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "validation");
}
