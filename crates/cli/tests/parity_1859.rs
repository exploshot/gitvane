use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerSource};

const CONNECTION_ID: &str = "jira-test";
const ISSUE_ID: &str = "PROJ-12";
const HTTP_UPDATED: &str =
    "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const HTTP_ERROR: &str =
    "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const STUB_TIMEOUT: Duration = Duration::from_secs(5);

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
    let moved = crate::common::repository();
    let target = moved.path.canonicalize().expect("moved repository");
    let to = target.to_str().expect("UTF-8 path");
    let relocate = ["repo", "recent", "relocate", "--profile", "e2e", "/missing-repository", to];
    assert_eq!(run(data.path(), &relocate)["result"], to);
    let relocated = run(data.path(), &["repo", "recent", "list", "--profile", "e2e"]);
    assert_eq!(relocated["result"].as_array().expect("recent list").len(), 1);
    assert_eq!(relocated["result"][0]["path"], to);
    assert_eq!(relocated["result"][0]["openedAt"], 42);
    assert_eq!(run(data.path(), &relocate)["code"], "validation");
    let duplicate = json!([
        {"path": "/missing-repository", "openedAt": 1},
        {"path": "/missing-repository", "openedAt": 2}
    ])
    .to_string();
    let failed = run(data.path(), &["repo", "recent", "set", "--profile", "e2e", &duplicate]);
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "validation");
}

fn local_stub(response: &'static str) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("stub listener");
    let address = listener.local_addr().expect("stub address");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("stub connection");
        let mut bytes = [0_u8; 4096];
        let count = stream.read(&mut bytes).expect("stub request");
        let request = String::from_utf8_lossy(&bytes[..count]);
        sender.send(request.into_owned()).expect("stub request channel");
        stream.write_all(response.as_bytes()).expect("stub response");
    });
    (format!("http://{address}/"), receiver)
}

fn jira_cli_process(
    data: &std::path::Path,
    repository_path: &std::path::Path,
    arguments: &[&str],
    origin: &str,
    credential_store: &str,
) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository_path)
        .args(arguments)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .env("GITVANE_TEST_JIRA_ORIGIN", origin)
        .env("GITVANE_TEST_CREDENTIAL_STORE", credential_store)
        .output()
        .expect("Jira CLI process")
}

fn jira_cli_reply(
    data: &std::path::Path,
    repository_path: &std::path::Path,
    arguments: &[&str],
    origin: &str,
    credential_store: &str,
) -> Value {
    let output = jira_cli_process(data, repository_path, arguments, origin, credential_store);
    serde_json::from_slice(&output.stdout).expect("Jira CLI JSON")
}

fn exercise_jira_action(
    arguments: &[&str],
    command_name: &'static str,
    method: &'static str,
    path: &'static str,
    success_response: &'static str,
) {
    let repository = crate::common::repository();
    let data = tempfile::tempdir().expect("data directory");
    let sql = store::open_app_sql_store(data.path()).expect("Jira store");
    let connection = TrackerConnection {
        connection_id: CONNECTION_ID.to_owned(),
        base_url: "https://fixture.atlassian.net/".to_owned(),
        label: "Fixture Jira".to_owned(),
        source: TrackerSource::Jira,
    };
    store::put_tracker_connection(&sql, &connection).expect("Jira connection");
    store::put_repository_tracker_binding(
        &sql,
        &RepositoryTrackerBinding {
            repository_path: repository.path.to_str().expect("repository path").to_owned(),
            connection_id: CONNECTION_ID.to_owned(),
            prefixes: vec!["PROJ".to_owned()],
        },
    )
    .expect("Jira binding");
    crate::common::close_gui_owner(&sql, data.path());
    drop(sql);

    let (origin, request) = local_stub(success_response);
    let success = jira_cli_reply(data.path(), &repository.path, arguments, &origin, "available");
    let request = request.recv_timeout(STUB_TIMEOUT).expect("success stub request");
    assert!(request.starts_with(&format!("{method} {path} HTTP/1.1")), "{request}");
    assert_eq!(success["status"], "success", "{success}");
    assert_eq!(success["command"], command_name);
    if command_name == "issue.jira.transitions" {
        assert_eq!(success["result"][0]["id"], "7");
    } else {
        assert_eq!(success["result"], json!([]));
    }

    let (origin, request) = local_stub(HTTP_ERROR);
    let failed = jira_cli_reply(data.path(), &repository.path, arguments, &origin, "available");
    let request = request.recv_timeout(STUB_TIMEOUT).expect("failure stub request");
    assert!(request.starts_with(&format!("{method} {path} HTTP/1.1")), "{request}");
    assert_eq!(failed["status"], "failure", "{failed}");
    assert_eq!(failed["code"], "provider_response");
}

#[test]
fn jira_transition_has_local_stub_success_and_failure() {
    exercise_jira_action(
        &["issue", "jira", "transition", "--connection-id", CONNECTION_ID, ISSUE_ID, "7"],
        "issue.jira.transition",
        "POST",
        "/rest/api/3/issue/PROJ-12/transitions",
        HTTP_UPDATED,
    );
}
