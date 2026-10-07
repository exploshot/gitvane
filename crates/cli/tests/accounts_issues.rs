use crate::common;

use clap::{CommandFactory, Parser};
use gitvane_cli::{Cli, commands::Command};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const EXPECTED_COMMAND_LEAVES: usize = 19;

#[test]
fn borrowed_tracker_failure_keeps_typed_credential_exit() {
    let error = shared_errors::Error::MissingCredential {
        host: "tracker.example".to_owned(),
        username: None,
    };
    let failure = gitvane_cli::Failure::from(&error);
    assert_eq!(failure.code(), "missing_credential");
    assert_eq!(failure.exit_code(), 7);
}

#[test]
fn account_issue_feedback_command_tree_has_every_implemented_path() {
    let expected = [
        "account.provider.list",
        "account.provider.connect",
        "account.provider.disconnect",
        "account.provider.map",
        "account.provider.oauth.availability",
        "issue.provider.list",
        "issue.provider.show",
        "issue.tracker.connections",
        "issue.tracker.connect",
        "issue.tracker.disconnect",
        "issue.tracker.bindings",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.preview",
        "issue.tracker.assigned",
        "issue.tracker.open",
        "issue.tracker.asset",
        "feedback.kinds",
        "feedback.submit",
    ];
    assert_eq!(expected.len(), EXPECTED_COMMAND_LEAVES);
    let tree = Cli::command();
    let mut actual = Vec::new();
    for group in ["account", "issue", "feedback"] {
        let root = tree.find_subcommand(group).unwrap();
        collect_leaves(root, group.to_owned(), &mut actual);
    }
    assert_eq!(actual.len(), EXPECTED_COMMAND_LEAVES);
    for path in expected {
        assert!(actual.iter().any(|actual| actual == path), "missing {path}");
    }
    assert!(matches!(
        Cli::try_parse_from(["gv", "account", "provider", "list"]).unwrap().command,
        Command::Account { .. }
    ));
    assert!(matches!(
        Cli::try_parse_from(["gv", "issue", "tracker", "connections"]).unwrap().command,
        Command::Issue { .. }
    ));
    assert!(matches!(
        Cli::try_parse_from(["gv", "feedback", "kinds"]).unwrap().command,
        Command::Feedback { .. }
    ));
}

fn collect_leaves(command: &clap::Command, prefix: String, leaves: &mut Vec<String>) {
    for child in command.get_subcommands() {
        let path = format!("{prefix}.{}", child.get_name());
        if child.get_subcommands().next().is_some() {
            collect_leaves(child, path, leaves);
        } else {
            leaves.push(path);
        }
    }
}

#[test]
fn saved_provider_accounts_list_without_a_repository_or_secret() {
    let temp = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(temp.path()).unwrap();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(&sql, &profile).unwrap();
    drop(sql);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "list", "--json"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "account.provider.list");
    assert_eq!(reply["result"]["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["accounts"][0]["account"]["connectionId"], CONNECTION_ID);
    assert!(reply["result"]["accounts"][0].get("token").is_none());
    let human = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "list"])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&human.stdout).contains("tester"));
}

#[test]
fn oauth_availability_does_not_require_a_database_or_repository() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["account", "provider", "oauth", "availability", "--json"])
        .env("GITVANE_DATA_DIR", "")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["command"], "account.provider.oauth.availability");
    assert_eq!(reply["result"]["providers"].as_array().unwrap().len(), 2);
}

#[test]
fn tracker_connections_and_bindings_use_shared_store_and_repository() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    let connection = TrackerConnection {
        connection_id: "tracker".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Team tracker".to_owned(),
    };
    store::put_tracker_connection(&sql, &connection).unwrap();
    let binding = RepositoryTrackerBinding {
        repository_path: fixture.path.to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    store::put_repository_tracker_binding(&sql, &binding).unwrap();
    drop(sql);
    let list = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "connections", "--json"])
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(list.status.code(), Some(0));
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(listed["result"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"][0]["connectionId"], "tracker");
    let bindings = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "bindings", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(bindings.status.code(), Some(0));
    let bound: serde_json::Value = serde_json::from_slice(&bindings.stdout).unwrap();
    assert_eq!(bound["result"]["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(bound["result"]["bindings"][0]["prefixes"], serde_json::json!(["NGG"]));
    let unbound = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "unbind", "--connection-id", "tracker", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(unbound.status.code(), Some(0));
    let rebound = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "tracker",
            "bind",
            "--connection-id",
            "tracker",
            "--prefix",
            "NGG",
            "--repo",
        ])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(rebound.status.code(), Some(0));
    let saved: serde_json::Value = serde_json::from_slice(&rebound.stdout).unwrap();
    assert_eq!(saved["result"]["prefixes"], serde_json::json!(["NGG"]));
}

#[test]
fn missing_provider_and_tracker_tokens_use_credential_exits() {
    let temp = tempfile::tempdir().unwrap();
    let absent = "GV_NGG_1538_ABSENT_TOKEN";
    let provider = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "https://api.github.com",
            "--web-origin",
            "https://github.com",
            "--token-env",
            absent,
            "--json",
        ])
        .env_remove(absent)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(provider.status.code(), Some(7));
    let provider_reply: serde_json::Value = serde_json::from_slice(&provider.stdout).unwrap();
    common::assert_failure(&provider_reply, "missing_credential", "credential");
    let tracker = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "tracker",
            "connect",
            "--connection-id",
            "tracker",
            "--base-url",
            "https://tracker.example",
            "--label",
            "Tracker",
            "--token-env",
            absent,
            "--json",
        ])
        .env_remove(absent)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(tracker.status.code(), Some(7));
    let tracker_reply: serde_json::Value = serde_json::from_slice(&tracker.stdout).unwrap();
    common::assert_failure(&tracker_reply, "missing_credential", "credential");
}

#[test]
fn provider_connect_failure_redacts_the_environment_token() {
    let temp = tempfile::tempdir().unwrap();
    let secret = "secret-do-not-print";
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "invalid",
            "--web-origin",
            "https://github.com",
            "--token-env",
            "GV_NGG_1538_SECRET",
            "--json",
        ])
        .env("GV_NGG_1538_SECRET", secret)
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(secret));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(secret));
}

#[test]
fn oversized_provider_trusted_root_is_rejected_before_network_access() {
    let temp = tempfile::tempdir().unwrap();
    let certificate = temp.path().join("oversized.pem");
    std::fs::write(&certificate, vec![b'a'; providers::transport::MAX_CERTIFICATE_BYTES + 1])
        .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "account",
            "provider",
            "connect",
            "--kind",
            "github",
            "--api-origin",
            "https://api.github.com",
            "--web-origin",
            "https://github.com",
            "--token-env",
            "GV_NGG_1538_SECRET",
            "--trusted-root-pem-file",
        ])
        .arg(&certificate)
        .arg("--json")
        .env("GV_NGG_1538_SECRET", "redacted-secret")
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("redacted-secret"));
}

#[test]
fn feedback_rejects_invalid_draft_before_network_or_repository_access() {
    let output = common::gv(["feedback", "submit", "--draft", "{}", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    let draft = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "",
        "description": "Problem details",
        "kindId": "157-44"
    })
    .to_string();
    let validated = common::gv(["feedback", "submit", "--draft", &draft, "--json"]);
    assert_eq!(validated.status.code(), Some(2));
    let validated_reply: serde_json::Value = serde_json::from_slice(&validated.stdout).unwrap();
    common::assert_failure(&validated_reply, "validation", "invalid_input");
}

#[test]
fn provider_issue_lookup_reports_missing_account_without_network() {
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "issue",
            "provider",
            "show",
            "--connection-id",
            "unknown",
            "--repository",
            "team/repo",
            "1",
            "--json",
        ])
        .env("GITVANE_DATA_DIR", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "record_not_found", "not_found");
}
