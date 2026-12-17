use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerSource};

const CONNECTION_ID: &str = "jira-test";
const ISSUE_ID: &str = "PROJ-12";
const HTTP_OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 54\r\nConnection: close\r\n\r\n{\"transitions\":[{\"id\":\"7\",\"name\":\"Ready for review\"}]}";
const HTTP_UPDATED: &str =
    "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const HTTP_CREATED: &str = "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const HTTP_ERROR: &str =
    "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const REMOTE_HOST: &str = "build-host";
const REMOTE_PORT: u16 = 2222;
const REMOTE_PATH: &str = "/home/dev/projects/sample-workspace";
const SESSION_IDENTIFIER_LENGTH: usize = 64;
const REMOTE_GRANT_LENGTH: usize = 32;
const REMOTE_SESSION_EXPIRED_DESCRIPTION: &str =
    "The remote session ended. Reconnect to identify this repository.";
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
fn recent_list_reports_durable_entries_and_rejects_invalid_profile() {
    let data = tempfile::tempdir().expect("data directory");
    let selected = run(data.path(), &["repo", "recent", "list", "--profile", "development"]);
    assert_eq!(selected["status"], "success");
    assert_eq!(selected["command"], "repo.recent.list");
    assert_eq!(selected["result"], json!([]));
    let failed = run(data.path(), &["repo", "recent", "list", "--profile", "invalid"]);
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "validation");
}

fn run_text(data: &std::path::Path, arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .args(arguments)
        .output()
        .expect("gv process");
    assert!(output.status.success());
    String::from_utf8(output.stdout).expect("text response")
}

#[test]
fn recent_list_describes_remote_entries_with_port_and_expired_sessions() {
    let data = tempfile::tempdir().expect("data directory");
    let session = "e".repeat(SESSION_IDENTIFIER_LENGTH);
    let incarnation = "3".repeat(SESSION_IDENTIFIER_LENGTH);
    let expired = format!(
        "remote://{SESSION_IDENTIFIER_LENGTH}-{session}-{incarnation}/{}",
        "a".repeat(REMOTE_GRANT_LENGTH)
    );
    let entries = json!([
        {"path": format!("remote://{REMOTE_HOST}{REMOTE_PATH}?user=&port={REMOTE_PORT}&label=sample"), "openedAt": 3},
        {"path": format!("remote://{REMOTE_HOST}{REMOTE_PATH}?user=&port=0&label=sample"), "openedAt": 2},
        {"path": expired, "openedAt": 1}
    ])
    .to_string();
    let saved = run(data.path(), &["repo", "recent", "set", "--profile", "e2e", &entries]);
    assert_eq!(saved["status"], "success");
    let listed = run(data.path(), &["repo", "recent", "list", "--profile", "e2e"]);
    assert_eq!(listed["result"].as_array().map(Vec::len), Some(3));
    assert_eq!(listed["result"][0]["remote"]["port"], REMOTE_PORT);
    assert_eq!(listed["result"][1]["remote"].get("port"), None);
    assert_eq!(listed["result"][2]["availability"], "remoteSessionExpired");
    let text = run_text(data.path(), &["repo", "recent", "list", "--profile", "e2e"]);
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        vec![
            format!("{REMOTE_HOST}:{REMOTE_PORT}:{REMOTE_PATH}"),
            format!("{REMOTE_HOST}:{REMOTE_PATH}"),
            REMOTE_SESSION_EXPIRED_DESCRIPTION.to_owned(),
        ]
    );
    assert!(!text.contains(&session));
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
fn fresh_cli_process_reads_credentials_after_unavailable_attempt() {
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

    let arguments = ["issue", "jira", "transitions", "--connection-id", CONNECTION_ID, ISSUE_ID];
    let failed_output = jira_cli_process(
        data.path(),
        &repository.path,
        &arguments,
        "http://127.0.0.1:1/",
        "unavailable",
    );
    assert!(!failed_output.status.success());
    let failed: Value = serde_json::from_slice(&failed_output.stdout).expect("failure JSON");
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "credential_store_unavailable");

    let (origin, request) = local_stub(HTTP_OK);
    let success_output =
        jira_cli_process(data.path(), &repository.path, &arguments, &origin, "available");
    assert!(success_output.status.success());
    let success: Value = serde_json::from_slice(&success_output.stdout).expect("success JSON");
    let request = request.recv_timeout(STUB_TIMEOUT).expect("fresh process Jira request");
    assert!(request.starts_with("GET /rest/api/3/issue/PROJ-12/transitions HTTP/1.1"));
    assert_eq!(success["status"], "success");
    assert_eq!(success["command"], "issue.jira.transitions");
}

#[test]
fn jira_transitions_has_local_stub_success_and_failure() {
    exercise_jira_action(
        &["issue", "jira", "transitions", "--connection-id", CONNECTION_ID, ISSUE_ID],
        "issue.jira.transitions",
        "GET",
        "/rest/api/3/issue/PROJ-12/transitions",
        HTTP_OK,
    );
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

#[test]
fn jira_comment_has_local_stub_success_and_failure() {
    exercise_jira_action(
        &["issue", "jira", "comment", "--connection-id", CONNECTION_ID, ISSUE_ID, "Reviewed"],
        "issue.jira.comment",
        "POST",
        "/rest/api/3/issue/PROJ-12/comment",
        HTTP_CREATED,
    );
}

#[test]
fn jira_link_pr_has_local_stub_success_and_failure() {
    exercise_jira_action(
        &[
            "issue",
            "jira",
            "link-pr",
            "--connection-id",
            CONNECTION_ID,
            ISSUE_ID,
            "https://example.com/pr/1",
            "Change",
        ],
        "issue.jira.link-pr",
        "POST",
        "/rest/api/3/issue/PROJ-12/remotelink",
        HTTP_CREATED,
    );
}

#[test]
fn hygiene_classify_accepts_threshold_and_rejects_out_of_range_value() {
    let repository = crate::common::repository();
    let data = tempfile::tempdir().expect("data directory");
    let path = repository.path.to_str().expect("repository path");
    let selected = run(
        data.path(),
        &["--repo", path, "branch", "hygiene", "classify", "--stale-after-days", "1"],
    );
    assert_eq!(selected["status"], "success");
    assert_eq!(selected["command"], "branch.hygiene.classify");
    assert_eq!(selected["result"]["health"]["staleAfterDays"], 1);
    let failed = run(
        data.path(),
        &["--repo", path, "branch", "hygiene", "classify", "--stale-after-days", "0"],
    );
    assert_eq!(failed["status"], "failure");
    assert_eq!(failed["code"], "validation");
}
