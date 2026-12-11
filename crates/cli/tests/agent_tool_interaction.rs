use crate::common;
use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::agent_tool::{ToolCommand, run_with_service};
use gitvane_cli::target::Local;
use gitvane_core::agent_tooling::tooling_service;
use serde_json::Value;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::agent_tooling::{
    ToolApprovalScope, ToolCallRecord, ToolCallRecordInput, ToolDecision, ToolDecisionSource,
};
use std::process::Command;
use std::sync::Arc;
use store::open_app_sql_store;

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SERVER_ID: &str = "fixture-server";
const TOOL_JSON: &str = "[\"commit_diff\"]";
const INVALID_TOOL_JSON: &str = "[\"unknown_tool\"]";
const EXPECTED_TOOL_COMMAND_COUNT: usize = 7;
const GROUP_ID: &str = "cli-tool-audit";
const TASK_REF: &str = "cli-tool-audit";
const CREATED_AT_MS: i64 = 1;
const AUDIT_SEQUENCE: u64 = 1;
const AUDIT_FENCE: u64 = 1;
const AUDIT_ELAPSED_MS: u64 = 3;
const AUDIT_SERVER: &str = "gitvane-mcp-server";
const AUDIT_TOOL: &str = "commit_diff";
const INITIAL_ATTEMPT: u64 = 0;
const INITIAL_REVISION: u64 = 0;

#[test]
fn agent_tool_tree_exposes_all_seven_tooling_paths() {
    let paths: [&[&str]; EXPECTED_TOOL_COMMAND_COUNT] = [
        &["agent", "tool", "status"],
        &["agent", "tool", "calls", RUN_ID],
        &["agent", "tool", "grant-preview", RUN_ID],
        &["agent", "tool", "grant-approve", RUN_ID, "--tools", TOOL_JSON],
        &["agent", "tool", "server", SERVER_ID, "--definition-digest", DIGEST, "--active", "true"],
        &["agent", "tool", "scope"],
        &["agent", "tool", "scope", "--set", "per-run"],
    ];
    assert_eq!(paths.len(), EXPECTED_TOOL_COMMAND_COUNT);
    for path in paths {
        let mut arguments = vec!["gv"];
        arguments.extend(path);
        assert!(Cli::try_parse_from(arguments).is_ok(), "{path:?}");
    }
}

#[tokio::test]
async fn approval_scope_round_trips_through_shared_service() {
    let fixture = common::repository();
    let local = Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .unwrap();
    let store = Arc::new(open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap());
    let service = tooling_service(local.scope(), store);
    let path = fixture.path.to_str().unwrap();
    let set = run_with_service(
        ToolCommand::Scope { set: Some(gitvane_cli::commands::agent_tool::ScopeValue::PerRun) },
        path,
        &service,
    )
    .await
    .unwrap();
    assert_eq!(set.command, "agent.tool.scope");
    assert_eq!(set.result, serde_json::to_value(ToolApprovalScope::PerRun).unwrap());
    assert!(set.text.contains("PerRun"));
    let get = run_with_service(ToolCommand::Scope { set: None }, path, &service).await.unwrap();
    assert_eq!(get.result, set.result);
}

#[tokio::test]
async fn grant_approval_rejects_invalid_tools_before_touching_store() {
    let fixture = common::repository();
    let local = Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .unwrap();
    let store = Arc::new(open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap());
    let service = tooling_service(local.scope(), store);
    let failure = run_with_service(
        ToolCommand::GrantApprove {
            run_id: RUN_ID.to_owned(),
            tools: INVALID_TOOL_JSON.to_owned(),
        },
        fixture.path.to_str().unwrap(),
        &service,
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code(), "validation");
}

#[tokio::test]
async fn tool_calls_return_typed_denial_audit_for_admitted_run() {
    let fixture = common::repository();
    let local = Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .unwrap();
    let store = Arc::new(open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap());
    let service = tooling_service(local.scope(), Arc::clone(&store));
    let run_id = AgentRunId::try_from(RUN_ID.to_owned()).unwrap();
    let repository_id = local.admission().unwrap().common().to_str().unwrap().to_owned();
    store
        .insert_agent_run(store::AgentRunRecord {
            run: AgentRun {
                run_id,
                run_group_id: RunGroupId::new(GROUP_ID.to_owned()).unwrap(),
                repository_id,
                display_name: None,
                provider: None,
                ticket_ref: None,
                worktree_id: None,
                worktree_path: None,
                kind: RunKind::Author,
                state: RunState::Queued,
                required_isolation: IsolationClass::DirectProcess,
                actual_isolation: None,
                attempt: RunAttempt::new(INITIAL_ATTEMPT),
                revision: INITIAL_REVISION,
                disposition: WorktreeDisposition::None,
                failure: None,
                waiting_reset_at_ms: None,
                created_at_ms: CREATED_AT_MS,
                updated_at_ms: CREATED_AT_MS,
            },
            resume_session_id: None,
            source_worktree_path: Some(fixture.path.to_str().unwrap().to_owned()),
            task_ref: TASK_REF.to_owned(),
            input: None,
            worktree_admin_identity: None,
            lease_id: None,
            lease_fence: None,
            owner_instance_id: None,
            ended_at_ms: None,
        })
        .await
        .unwrap();
    let record = ToolCallRecord::new(ToolCallRecordInput {
        run_id,
        fence: AUDIT_FENCE,
        sequence: AUDIT_SEQUENCE,
        server: AUDIT_SERVER.to_owned(),
        tool: AUDIT_TOOL.to_owned(),
        decision: ToolDecision::Denied { source: ToolDecisionSource::UserApproval },
        argument_sha256: DIGEST.to_owned(),
        result_sha256: None,
        elapsed_ms: AUDIT_ELAPSED_MS,
    })
    .unwrap();
    store::append_tool_call(store.as_ref(), &record).await.unwrap();
    let output = run_with_service(
        ToolCommand::Calls { run_id: RUN_ID.to_owned() },
        fixture.path.to_str().unwrap(),
        &service,
    )
    .await
    .unwrap();
    assert_eq!(output.command, "agent.tool.calls");
    assert_eq!(output.result, serde_json::to_value(vec![record]).unwrap());
    assert!(output.text.contains(RUN_ID));
    assert!(output.text.contains(AUDIT_TOOL));
    assert!(output.text.contains("Denied"));
}

#[test]
fn denied_grant_has_human_and_json_errors() {
    let fixture = common::repository();
    let data_root = fixture.temp.path().join("app-data");
    let _store = open_app_sql_store(&data_root).unwrap();
    let human = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["agent", "tool", "grant-approve", RUN_ID, "--tools", TOOL_JSON])
        .env("GITVANE_DATA_DIR", &data_root)
        .output()
        .unwrap();
    assert!(!human.status.success());
    assert!(human.stdout.is_empty());
    assert!(String::from_utf8_lossy(&human.stderr).contains("tool"));
    let json = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["--json", "agent", "tool", "grant-approve", RUN_ID, "--tools", TOOL_JSON])
        .env("GITVANE_DATA_DIR", &data_root)
        .output()
        .unwrap();
    assert!(!json.status.success());
    let result: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(result["status"], "failure");
    assert_eq!(result["code"], "agent_tooling_denied");
}

#[test]
fn tool_scope_is_available_outside_a_repository() {
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("app-data");
    let _store = open_app_sql_store(&data_root).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(temp.path())
        .args(["--json", "agent", "tool", "scope"])
        .env("GITVANE_DATA_DIR", &data_root)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let body: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(body["status"], "success");
    assert_eq!(body["result"], "global");
}
