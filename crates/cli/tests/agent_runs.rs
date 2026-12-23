use crate::common;

use common::assert_failure;
use gitvane_cli::commands::agent::ModelCommand;
use gitvane_cli::commands::agent::model_with_store;
use serde_json::json;
use shared_types::account_registry::AccountCredentialReference;
use shared_types::account_registry::AccountId;
use shared_types::account_registry::AccountProfile;
use shared_types::account_registry::AccountToolKind;

use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_runtime::AgentRunInput;
use shared_types::agent_runtime::AgentRunRequest;
use shared_types::agent_runtime::BoundedText;
use shared_types::agent_runtime::IsolationClass;
use shared_types::agent_runtime::RunKind;

use std::process::Command;
use std::sync::Arc;

use store::open_app_sql_store;
use store::open_peer_sql_store;

const UPDATED_MAX_TERMINAL_RUNS: u32 = 17;
const TASK_REF: &str = "cli-agent-run";

const MAX_HUMAN_OUTPUT_BYTES: usize = 1024;

const MAX_JSON_RESULT_BYTES: usize = 120 * 1024;
const OVERSIZED_JSON_INPUT_BYTES: usize = 1024 * 1024 + 1;
const FIRST_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000095";
const SECOND_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000096";
const TEST_ACCOUNT_TIMESTAMP: i64 = 1;
const INCREASED_CONCURRENCY: usize = 3;

fn assert_bounded(output: &gitvane_cli::Output) {
    assert!(output.text.len() <= MAX_HUMAN_OUTPUT_BYTES);
    assert!(serde_json::to_vec(&output.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
}

#[test]
fn model_retention_set_and_show_use_the_cli_envelope_without_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let settings = shared_types::agent_history::PoolHistoryRetentionSettings {
        max_terminal_runs: UPDATED_MAX_TERMINAL_RUNS,
        ..store::DEFAULT_POOL_HISTORY_RETENTION
    };
    let input = serde_json::to_string(&settings).unwrap();
    let set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], "agent.model.retention.set");
    assert_eq!(reply["result"]["settings"], json!(settings));
    assert_eq!(reply["result"]["sweep"]["status"], "completed");

    let show = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "agent.model.retention.show");
    assert_eq!(reply["result"]["settings"], json!(settings));

    let human = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    let expected_max_terminal_runs = UPDATED_MAX_TERMINAL_RUNS.to_string();
    assert!(text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("maxTerminalRuns")
            && fields.next() == Some(expected_max_terminal_runs.as_str())
    }));
    assert!(text.contains("sweep\tcompleted"));

    let human_set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(human_set.status.success(), "{}", String::from_utf8_lossy(&human_set.stderr));
    let text = String::from_utf8(human_set.stdout).unwrap();
    assert!(text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("maxTerminalRuns")
            && fields.next() == Some(expected_max_terminal_runs.as_str())
    }));
    assert!(text.contains("sweep\tcompleted"));
}

#[test]
fn model_retention_set_rejects_invalid_settings_without_changing_the_policy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let invalid = shared_types::agent_history::PoolHistoryRetentionSettings {
        max_terminal_runs: 0,
        ..store::DEFAULT_POOL_HISTORY_RETENTION
    };
    let input = serde_json::to_string(&invalid).unwrap();
    let set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(!set.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_failure(&reply, "agent_history_invalid_retention_settings", "invalid_input");

    let show = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(reply["result"]["settings"], json!(store::DEFAULT_POOL_HISTORY_RETENTION));
}

#[test]
fn model_mutation_refuses_remote_target_before_registry_write() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            directory.path().to_str().unwrap(),
            "--grant",
            "fixture",
            "--json",
            "agent",
            "model",
            "add",
            "--profile",
            "{}",
            "--revision",
            "1",
        ])
        .env("GITVANE_DATA_DIR", directory.path().join("app-data"))
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    assert!(!directory.path().join("app-data").exists());
}

#[tokio::test]
async fn headless_start_reports_unavailable_without_persisting_a_run() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let store = Arc::new(open_app_sql_store(&root).unwrap());
    let initial =
        model_with_store(ModelCommand::Snapshot, Arc::clone(&store), &root, None).await.unwrap();
    let added = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(FIRST_ACCOUNT_ID, "first")).unwrap(),
            revision: initial.result["revision"].as_str().unwrap().to_owned(),
        },
        Arc::clone(&store),
        &root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(added.result["accounts"].as_array().unwrap().len(), 1);
    crate::common::close_gui_owner_async(&store, &root).await;
    drop(store);
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([3; 16]),
        fixture.path.to_str().unwrap().to_owned(),
        RunKind::Reviewer,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Review changes".to_owned()).unwrap(), Vec::new())
            .unwrap(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["agent", "run", "start", "--request"])
        .arg(serde_json::to_string(&request).unwrap())
        .env("GITVANE_DATA_DIR", &root)
        .env("GITVANE_RESOURCE_DIR", &root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    let reopened = open_peer_sql_store(&root).unwrap();
    let run = reopened.get_agent_run(request.run_id).await;
    assert!(matches!(
        run,
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::NotFound { .. }
        })
    ));
}

fn profile(id: &str, label: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).unwrap(),
        tool: AccountToolKind::Codex,
        label: label.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        created_at_unix_seconds: TEST_ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: TEST_ACCOUNT_TIMESTAMP,
        key_account_use: shared_types::account_registry::KeyAccountUse::Unasked,
        run_limit: None,
    }
}

#[tokio::test]
async fn model_account_order_and_concurrency_persist_through_cli_commands() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let store = Arc::new(open_app_sql_store(root).unwrap());
    let initial =
        model_with_store(ModelCommand::Snapshot, Arc::clone(&store), root, None).await.unwrap();
    assert!(initial.result["accounts"].as_array().unwrap().is_empty());
    let initial_revision = initial.result["revision"].as_str().unwrap().to_owned();
    let first = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(FIRST_ACCOUNT_ID, "first")).unwrap(),
            revision: initial_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    let first_revision = first.result["revision"].as_str().unwrap().to_owned();
    let second = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(SECOND_ACCOUNT_ID, "second")).unwrap(),
            revision: first_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    let second_revision = second.result["revision"].as_str().unwrap().to_owned();
    let reordered = model_with_store(
        ModelCommand::Reorder {
            account_ids: serde_json::to_string(&[SECOND_ACCOUNT_ID, FIRST_ACCOUNT_ID]).unwrap(),
            revision: second_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(reordered.result["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(reordered.result["accounts"][0]["id"], SECOND_ACCOUNT_ID);
    assert_eq!(reordered.result["accounts"][1]["id"], FIRST_ACCOUNT_ID);
    let reordered_revision = reordered.result["revision"].as_str().unwrap().to_owned();
    let resized = model_with_store(
        ModelCommand::Concurrency {
            account_id: SECOND_ACCOUNT_ID.to_owned(),
            cap: INCREASED_CONCURRENCY,
            revision: reordered_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(resized.result["accounts"][0]["concurrencyCap"], INCREASED_CONCURRENCY);
    assert_bounded(&resized);

    let oversized = model_with_store(
        ModelCommand::Reorder {
            account_ids: "x".repeat(OVERSIZED_JSON_INPUT_BYTES),
            revision: resized.result["revision"].as_str().unwrap().to_owned(),
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(oversized.code(), "validation");

    let reopened = open_peer_sql_store(root).unwrap();
    let registry = reopened.load_configured_account_registry().unwrap();
    assert_eq!(registry.accounts().len(), 2);
    assert_eq!(registry.accounts()[0].id.as_str(), SECOND_ACCOUNT_ID);
    assert_eq!(registry.accounts()[0].concurrency_cap, INCREASED_CONCURRENCY);
    assert_eq!(registry.accounts()[1].id.as_str(), FIRST_ACCOUNT_ID);
}
