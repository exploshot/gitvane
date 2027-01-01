use crate::common;
use gitvane_cli::commands::agent_tool::{ToolCommand, run_with_service};
use gitvane_cli::target::Local;
use gitvane_core::agent_tooling::tooling_service;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::agent_tooling::{
    GitVaneTool, ToolApproval, ToolApprovalScope, ToolCallRecord, ToolCallRecordInput,
    ToolDecision, ToolDecisionSource,
};
use std::sync::Arc;
use store::open_app_sql_store;

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const INVALID_TOOL_JSON: &str = "[\"unknown_tool\"]";
const GROUP_ID: &str = "cli-tool-audit";
const TASK_REF: &str = "cli-tool-audit";
const CREATED_AT_MS: i64 = 1;
const OTHER_REPOSITORY: &str = "directory:1:2";
const AUDIT_SEQUENCE: u64 = 1;
const AUDIT_FENCE: u64 = 1;
const AUDIT_ELAPSED_MS: u64 = 3;
const AUDIT_SERVER: &str = "gitvane-mcp-server";
const AUDIT_TOOL: &str = "commit_diff";
const INITIAL_ATTEMPT: u64 = 0;
const INITIAL_REVISION: u64 = 0;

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
    assert!(set.text.contains("per run"));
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
                required_isolation: IsolationClass::MicroVm,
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
    assert!(output.text.contains("denied"));
}

#[tokio::test]
async fn saved_approvals_are_listed_and_taken_back() {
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
    let path = fixture.path.to_str().unwrap();
    store::set_tool_approval_scope(&store, ToolApprovalScope::Global).await.unwrap();
    store::set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST).await.unwrap();
    for tool in [GitVaneTool::CommitDiff, GitVaneTool::RepositoryStatus] {
        let approval =
            ToolApproval::new(ToolApprovalScope::Global, None, None, DIGEST.to_owned(), tool)
                .unwrap();
        store::put_tool_approval(&store, OTHER_REPOSITORY, &approval).await.unwrap();
    }
    let approvals = |take_back: Option<String>, take_back_repository, take_back_all| {
        let command = ToolCommand::Approvals { take_back, take_back_repository, take_back_all };
        run_with_service(command, path, &service)
    };
    let rows = |output: &serde_json::Value| output.as_array().unwrap().len();
    let taken = |output: &serde_json::Value| output["takenBack"].as_u64().unwrap();
    let listed = approvals(None, false, false).await.unwrap();
    assert_eq!(rows(&listed.result), 2);
    let id = listed.result[0]["id"].as_str().unwrap().to_owned();
    assert!(listed.text.contains(&id));
    assert_eq!(taken(&approvals(None, true, false).await.unwrap().result), 0);
    assert_eq!(taken(&approvals(Some(id.clone()), false, false).await.unwrap().result), 1);
    let left = approvals(None, false, false).await.unwrap();
    assert_eq!(rows(&left.result), 1);
    assert!(!left.text.contains(&id));
    assert_eq!(taken(&approvals(None, false, true).await.unwrap().result), 1);
    assert_eq!(rows(&approvals(None, false, false).await.unwrap().result), 0);
}
