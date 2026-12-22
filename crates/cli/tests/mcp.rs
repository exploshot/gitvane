use crate::common;

use clap::CommandFactory;
use common::{assert_failure, assert_success, close_and_wait, json_in, spawn_take};
use gitvane_cli::{
    Cli,
    mcp::{
        MAX_ARGUMENTS, MAX_LINE_BYTES, MAX_PENDING_PREVIEW_RECEIPTS, MAX_REQUEST_ID_BYTES,
        MCP_LOG_PAGE_LIMIT, MCP_OUTPUT_BUDGET_BYTES, asset_tool_response, bound_failure_reply,
        bound_output,
    },
    reply::{Output, Reply},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState, RunStepKind,
    RunStepState, WorktreeDisposition,
};
use shared_types::{BranchIntegrationOperation, BranchIntegrationRequest};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
const OVERSIZED_PREVIEW_BRANCH_COUNT: usize = 180;
const OVERSIZED_PREVIEW_BRANCH_PADDING: usize = 900;
const PREVIEW_REF_SEGMENT_PADDING: usize = 150;
const INTEGRATION_RECEIPTS_PER_CANDIDATE: usize = 3;
const LATE_PREVIEW_TARGET: &str = "refs/heads/zz-late-target";
const PREVIEW_TARGET_LIMIT: usize = 1024;
const HOST_FAILURE_CODE: &str = "runtime_host_unavailable";
const COLLIDING_PATH: &str = "git-raw-path:747261636b65642e747874";
const OWNERS_GITHUB_REMOTE: &str = "https://github.com/team/project.git";
const OWNERS_REMOTE_NAME: &str = "origin";
const RENAME_REQUEST_ID: i32 = 1684;
const RENAME_ISSUE_NUMBER: u64 = 7;
const INVALID_PARAMS_CODE: i64 = -32602;

#[test]
fn mcp_advertises_and_runs_repository_owner_coverage() {
    let fixture = common::repository();
    fixture.repo.remote(OWNERS_REMOTE_NAME, OWNERS_GITHUB_REMOTE).expect("GitHub remote");
    let mut server = Server::start_with_data_dir(&fixture.path, fixture.temp.path());
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1703, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("MCP tools");
    assert!(!tools.is_empty());
    let owners = tools.iter().filter(|tool| tool["name"] == "insights.owners").collect::<Vec<_>>();
    assert_eq!(owners.len(), 1);
    let result = call_tool(&mut server, 1704, "insights.owners", json!({"since": 0}));
    assert_eq!(result["result"]["structuredContent"]["result"]["state"], "available");
    assert_eq!(result["result"]["structuredContent"]["command"], "insights.owners");
}

#[test]
fn mcp_repository_owner_coverage_reports_unknown_without_a_remote() {
    let fixture = common::repository();
    let mut server = Server::start_with_data_dir(&fixture.path, fixture.temp.path());
    let result = call_tool(&mut server, 1705, "insights.owners", json!({"since": 0}));
    assert_eq!(result["result"]["structuredContent"]["result"]["state"], "unavailable");
    assert_eq!(
        result["result"]["structuredContent"]["result"]["reason"],
        "ownership syntax unknown"
    );
}
#[test]
fn mcp_exposes_repository_history_size_as_a_read_tool() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1700, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert_eq!(tools.iter().filter(|tool| tool["name"] == "insights.size").count(), 1);
    let result = call_tool(&mut server, 1701, "insights.size", json!({}));
    let data = &result["result"]["structuredContent"]["result"];
    assert_eq!(data["status"], "ready");
    let blobs = data["data"]["blobs"].as_array().unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(!head.is_empty());
    assert!(blobs.len() >= head.len());
    assert_eq!(blobs[0]["path"], common::TRACKED);
}

#[test]
fn mcp_log_exposes_bounded_pickaxe_search() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1701, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let logs: Vec<_> = tools.iter().filter(|tool| tool["name"] == "log").collect();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["inputSchema"]["properties"]["pickaxe_string"]["type"], "string");
    assert_eq!(logs[0]["inputSchema"]["properties"]["pickaxe_regex"]["type"], "string");
    assert_eq!(logs[0]["inputSchema"]["properties"]["path"]["type"], "string");
    let result = call_tool(&mut server, 1702, "log", json!({"pickaxe_string": "one"}));
    assert_eq!(result["result"]["isError"], false, "{result}");
    assert_success(&result["result"]["structuredContent"], "log", "historySearch");
    assert_eq!(
        result["result"]["structuredContent"]["result"]["data"]["hits"].as_array().unwrap().len(),
        1
    );
    let history = call_tool(&mut server, 1703, "log", json!({"path": common::TRACKED}));
    assert_eq!(history["result"]["isError"], false, "{history}");
    assert_success(&history["result"]["structuredContent"], "log", "fileHistory");
}

#[test]
fn mcp_advertises_ci_insights_tool() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1699, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let ci = tools.iter().filter(|tool| tool["name"] == "insights.ci").collect::<Vec<_>>();
    assert_eq!(ci.len(), 1);
    assert_eq!(ci[0]["inputSchema"]["properties"]["number"]["type"], "integer");
}

#[test]
fn mcp_preview_authorization_requires_operator_action() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1714, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    assert!(!tools.is_empty());
    assert_eq!(tools.iter().filter(|tool| tool["name"] == "preview.config.authorize").count(), 0);
    assert_eq!(tools.iter().filter(|tool| tool["name"] == "preview.config.approve").count(), 0);
    assert_eq!(tools.iter().filter(|tool| tool["name"] == "preview.start").count(), 1);
    let denied = call_tool(
        &mut server,
        1715,
        "preview.config.authorize",
        json!({"identity": "{}", "authorization": "{}"}),
    );
    assert_eq!(denied["error"]["code"], -32602, "{denied}");
}

#[test]
fn mcp_preview_start_enters_owner_validation_for_an_admitted_source() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let local_id = store::RecordId::generate().expect("local id");
    let account_id = store::RecordId::generate().expect("account id");
    let provider_id = store::RecordId::generate().expect("provider id");
    let pull_id = store::RecordId::generate().expect("pull id");
    let common = git_engine::repository_identity(fixture.path.to_str().expect("repository path"))
        .expect("common directory");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let provider = store::ProviderRepositoryRecord {
        id: provider_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: "remote-id".to_owned(),
        display_name: "preview fixture".to_owned(),
        full_path: "fixture/preview".to_owned(),
    };
    tokio::runtime::Runtime::new().expect("runtime").block_on(async {
        sql.upsert_provider_account(store::ProviderAccountRecord {
            id: account_id,
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "fixture".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:fixture")
                .expect("reference"),
            login: Some("fixture".to_owned()),
        })
        .await
        .expect("account");
        sql.upsert_provider_repository(provider.clone()).await.expect("provider");
        sql.persist_repository_provider_link(
            store::RepositoryRecord {
                id: local_id,
                canonical_git_dir: store::LocalDirectoryPath::parse(
                    common.to_str().expect("common path"),
                )
                .expect("local path"),
                display_name: "preview fixture".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            },
            provider,
            1,
        )
        .await
        .expect("link");
        sql.upsert_pull_request(store::PullRequestRecord {
            id: pull_id.clone(),
            provider_repository_id: provider_id.clone(),
            remote_pull_request_id: "preview-pr".to_owned(),
            number: 1,
            title: "preview fixture".to_owned(),
            state: store::PullRequestState::Open,
            head_oid: store::CommitOid::parse(&fixture.head.to_string()).expect("head"),
            fetched_at: 1,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
            display: Default::default(),
        })
        .await
        .expect("pull request");
    });
    let identity = shared_types::preview::PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: fixture.head.to_string(),
    };
    let mut server = Server::start_with_data_dir(&fixture.path, data.path());
    let reply = call_tool(
        &mut server,
        1716,
        "preview.start",
        json!({"identity": serde_json::to_string(&identity).expect("identity JSON")}),
    );
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_eq!(
        reply["result"]["structuredContent"]["result"],
        json!({"kind":"unavailable","value":"configuration"}),
        "{reply}"
    );
}

#[test]
fn mcp_advertises_preview_export_with_the_pull_request_argument() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1718, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    assert!(!tools.is_empty());
    let exports = tools.iter().filter(|tool| tool["name"] == "preview.export").collect::<Vec<_>>();
    assert_eq!(exports.len(), 1);
    assert_eq!(exports[0]["inputSchema"]["required"], json!(["pr"]));
}

#[test]
fn mcp_advertises_preview_mapping_with_typed_unavailable_result() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1700, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("advertised tools");
    assert!(!tools.is_empty());
    let mapping: Vec<_> = tools.iter().filter(|tool| tool["name"] == "preview.mapping").collect();
    assert_eq!(mapping.len(), 1);
    let result = call_tool(&mut server, 1701, "preview.mapping", json!({}));
    assert_eq!(result["result"]["structuredContent"]["result"]["kind"], "unavailable");
}

#[test]
fn mcp_advertises_revert_abort_on_conflict() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1546, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let revert = tools.iter().filter(|tool| tool["name"] == "revert").collect::<Vec<_>>();

    assert_eq!(revert.len(), 1);
    assert_eq!(revert[0]["inputSchema"]["properties"]["abort_on_conflict"]["type"], "boolean");
}

#[test]
fn mcp_advertises_changelog_range_tool() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1702, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let matching = tools.iter().filter(|tool| tool["name"] == "changelog").collect::<Vec<_>>();
    assert_eq!(matching.len(), 1);
    assert!(matching[0]["inputSchema"]["required"].as_array().unwrap().contains(&json!("range")));
    let response = call_tool(&mut server, 1703, "changelog", json!({"range": "HEAD..HEAD"}));
    assert_success(&response["result"]["structuredContent"], "changelog", "changelog");
    assert_eq!(response["result"]["structuredContent"]["result"]["data"]["fromRef"], "HEAD");
}

#[test]
fn mcp_file_open_and_reveal_are_advertised_and_refuse_traversal() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1629, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let mut checked = 0;
    for (id, name) in [(1630, "git.file.open"), (1631, "git.file.reveal")] {
        let matches: Vec<_> = tools.iter().filter(|tool| tool["name"] == name).collect();
        assert_eq!(matches.len(), 1, "{name}");
        let required = matches[0]["inputSchema"]["required"].as_array().unwrap();
        assert!(required.contains(&json!("path")), "{name}");
        let reply = call_tool(&mut server, id, name, json!({"path": "../escape"}));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn remote_mcp_does_not_advertise_local_file_handoffs() {
    let runtime = tempfile::tempdir().unwrap();
    let mut server =
        Server::start_remote_with_path_inspection(runtime.path(), "admitted-repository", true);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1629, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let expected = ["git.file.open", "git.file.reveal"];
    let advertised =
        tools.iter().filter(|tool| expected.iter().any(|name| tool["name"] == *name)).count();
    assert_eq!(advertised, 0);
    for (id, name) in [(1630, expected[0]), (1631, expected[1])] {
        let reply = call_tool(&mut server, id, name, json!({"path": common::TRACKED}));
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
}

#[test]
fn mcp_advertises_integration_paged_git_and_local_provider_tools_together() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1542, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let coupling: Vec<_> =
        tools.iter().filter(|tool| tool["name"] == "insights.coupling").collect();
    assert_eq!(coupling.len(), 1);
    assert!(coupling[0]["inputSchema"]["required"].as_array().unwrap().contains(&json!("path")));
    let integration = tools.iter().find(|tool| tool["name"] == "branch.integrate.run").unwrap();
    assert!(
        integration["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("preview_receipt"))
    );
    let rebase = tools.iter().find(|tool| tool["name"] == "git.rebase.parse").unwrap();
    assert_eq!(rebase["inputSchema"]["properties"]["offset"]["type"], "integer");
    assert_eq!(rebase["inputSchema"]["properties"]["contentDigest"]["type"], "string");
    for name in ["account.provider.list", "issue.tracker.asset", "feedback.kinds"] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    assert!(!tools.iter().any(|tool| tool["name"] == "agent.model.add"));
    let matches: Vec<_> = tools.iter().filter(|tool| tool["name"] == "insights.prs").collect();
    assert_eq!(matches.len(), 1);
    let reply = call_tool(&mut server, 1699, "insights.prs", json!({}));
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(reply["result"]["structuredContent"]["result"]["kind"], "unavailable");
}

#[test]
fn mcp_advertises_review_tab_link_operations_with_pair_arguments() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1543, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 2);
    for (name, arguments) in [
        ("pr.link.bind", &["repo_path", "connection_id", "remote_id"][..]),
        ("pr.link.review-tab", &["connection_id", "remote_id"][..]),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).expect("review tab tool");
        let required = tool["inputSchema"]["required"].as_array().expect("required arguments");
        assert_eq!(required.len(), arguments.len());
        for argument in arguments {
            assert!(required.contains(&json!(argument)), "{name} missing {argument}");
        }
    }
}

#[test]
fn mcp_hides_pr_browser_commands() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1622, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("advertised tools");
    assert!(!tools.is_empty());
    let listing = tools.iter().find(|tool| tool["name"] == "pr.list").expect("PR listing tool");
    assert_eq!(
        listing["inputSchema"]["properties"]["state"]["enum"],
        json!(["open", "merged", "closed", "locked"])
    );
    for name in [
        "pr.browse",
        "pr.start",
        "pr.create",
        "pr.merge",
        "pr.enable-auto-merge",
        "pr.disable-auto-merge",
        "pr.enqueue",
        "pr.dequeue",
        "pr.close",
        "pr.reopen",
        "pr.ready",
        "pr.rerun-checks",
        "pr.rerun-job",
        "pr.request-reviewers",
        "pr.remove-reviewers",
        "pr.labels",
        "pr.checkout",
    ] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "unexpected {name}");
    }
}

#[test]
fn mcp_subtree_add_reports_an_unsupported_remote_scheme_as_invalid_input() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let reply = call_tool(
        &mut server,
        3710,
        "subtree.add",
        json!({"prefix": "vendor", "remote_url": "ftp://example.invalid/x.git", "git_ref": "main"}),
    );
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
}

#[test]
fn mcp_review_tab_bind_refuses_a_repository_outside_the_selected_scope() {
    let selected = common::repository();
    let other = common::repository();
    let mut server = Server::start(&selected.path);
    let reply = call_tool(
        &mut server,
        1545,
        "pr.link.bind",
        json!({
            "repo_path": other.path.to_str().expect("other repository path"),
            "connection_id": "connection",
            "remote_id": "remote",
        }),
    );
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["code"], "repository_not_in_session");
}

#[test]
fn branch_integration_tools_are_advertised_with_confirmation() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1544, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let expected = [
        "branch.integrate.preview",
        "branch.integrate.run",
        "branch.integrate.sessions",
        "branch.integrate.moved",
        "branch.integrate.conflicts",
        "branch.integrate.resolve",
        "branch.integrate.continue-merge",
        "branch.integrate.abort-merge",
        "branch.integrate.continue-rebase",
        "branch.integrate.abort-rebase",
        "branch.integrate.undo",
        "branch.integrate.undo-preview",
    ];
    let actual: Vec<_> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| name.starts_with("branch.integrate."))
        .collect();
    assert_eq!(actual.len(), expected.len());
    for name in expected {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        if matches!(name, "branch.integrate.run" | "branch.integrate.undo") {
            let required = tool["inputSchema"]["required"].as_array().unwrap();
            assert!(required.contains(&json!("confirm")));
            assert!(required.contains(&json!("preview_receipt")));
            assert_eq!(tool["inputSchema"]["properties"]["confirm"]["type"], "boolean");
            assert_eq!(tool["inputSchema"]["properties"]["confirm"]["const"], true);
            assert_eq!(tool["inputSchema"]["properties"]["preview_receipt"]["type"], "string");
            assert!(!schema_accepts(&tool["inputSchema"], &json!({"confirm": false})));
        }
        if name == "branch.integrate.preview" {
            assert_eq!(tool["inputSchema"]["properties"]["target_ref"]["type"], "string");
            assert!(
                !tool["inputSchema"]["required"].as_array().unwrap().contains(&json!("target_ref"))
            );
        }
    }
    let preview = server.send(&json!({
        "jsonrpc": "2.0", "id": 1545, "method": "tools/call",
        "params": {"name": "branch.integrate.preview", "arguments": {"source_ref": "HEAD"}}
    }));
    assert!(preview["error"].is_null(), "{preview}");
    let missing = server.send(&json!({
        "jsonrpc": "2.0", "id": 1546, "method": "tools/call",
        "params": {"name": "branch.integrate.run", "arguments": {
            "source_ref": "refs/heads/feature",
            "target_ref": "refs/heads/main",
            "operation": "merge",
            "expected_source_oid": "a",
            "expected_target_oid": "b"
        }}
    }));
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    let denied = server.send(&json!({
        "jsonrpc": "2.0", "id": 1547, "method": "tools/call",
        "params": {"name": "branch.integrate.undo", "arguments": {
            "branch_ref": "refs/heads/main",
            "expected_current_oid": "a",
            "previous_oid": "b",
            "confirm": false
        }}
    }));
    assert_eq!(denied["error"]["code"], -32602, "{denied}");
}

fn integration_repository() -> (common::Fixture, git2::Oid) {
    let fixture = common::repository();
    fixture.repo.reference("refs/heads/main", fixture.head, true, "fixture").unwrap();
    fixture.repo.set_head("refs/heads/main").unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let source = fixture
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    (fixture, source)
}

fn integrated_repository() -> (common::Fixture, git2::Oid) {
    let (fixture, source) = integration_repository();
    git_engine::integrate_branches(
        fixture.path.to_str().expect("repository path"),
        &BranchIntegrationRequest {
            source_ref: "refs/heads/feature".to_owned(),
            target_ref: "refs/heads/main".to_owned(),
            expected_source_oid: source.to_string(),
            expected_target_oid: fixture.head.to_string(),
            operation: BranchIntegrationOperation::FastForward,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast-forward integration");
    (fixture, source)
}

fn call_tool(server: &mut Server, id: i32, name: &str, arguments: Value) -> Value {
    server.send(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    }))
}

#[test]
fn mcp_integration_requires_a_matching_seen_preview_receipt() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let run = json!({
        "source_ref": "refs/heads/feature",
        "target_ref": "refs/heads/main",
        "operation": "fast-forward",
        "expected_source_oid": source.to_string(),
        "expected_target_oid": fixture.head.to_string(),
        "confirm": true,
    });
    let without_preview = call_tool(&mut server, 1550, "branch.integrate.run", run.clone());
    assert_eq!(without_preview["error"]["code"], -32602, "{without_preview}");
    let preview = call_tool(
        &mut server,
        1551,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(preview["error"].is_null(), "{preview}");
    let receipts = preview["result"]["structuredContent"]["result"]["previewReceipts"]
        .as_array()
        .expect("preview receipts");
    let receipt = receipts
        .iter()
        .find(|entry| {
            entry["targetRef"] == "refs/heads/main" && entry["operation"] == "fast-forward"
        })
        .expect("matching receipt")["previewReceipt"]
        .as_str()
        .expect("receipt token");
    let mut wrong_operation = run.clone();
    wrong_operation["operation"] = json!("merge");
    wrong_operation["preview_receipt"] = json!(receipt);
    let rejected = call_tool(&mut server, 1552, "branch.integrate.run", wrong_operation);
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    let mut wrong_tip = run.clone();
    wrong_tip["expected_target_oid"] = json!(source.to_string());
    wrong_tip["preview_receipt"] = json!(receipt);
    let rejected = call_tool(&mut server, 1553, "branch.integrate.run", wrong_tip);
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), fixture.head);
    let mut confirmed = run;
    confirmed["preview_receipt"] = json!(receipt);
    let applied = call_tool(&mut server, 1554, "branch.integrate.run", confirmed.clone());
    assert!(applied["error"].is_null(), "{applied}");
    assert_eq!(applied["result"]["structuredContent"]["result"]["kind"], "applied");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), source);
    let replayed = call_tool(&mut server, 1555, "branch.integrate.run", confirmed);
    assert_eq!(replayed["error"]["code"], -32602, "{replayed}");
}

#[test]
fn repeated_mcp_previews_evict_the_oldest_receipt_at_capacity() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let mut first_receipt = None;
    let mut latest_receipt = None;
    let mut issued_count = 0;
    for index in 0..=MAX_PENDING_PREVIEW_RECEIPTS {
        let preview = call_tool(
            &mut server,
            1700 + index as i32,
            "branch.integrate.preview",
            json!({"source_ref": "refs/heads/feature"}),
        );
        assert!(preview["error"].is_null(), "{preview}");
        let receipts = preview["result"]["structuredContent"]["result"]["previewReceipts"]
            .as_array()
            .expect("preview receipts");
        assert!(!receipts.is_empty());
        issued_count += receipts.len();
        let matching = receipts
            .iter()
            .find(|entry| {
                entry["targetRef"] == "refs/heads/main" && entry["operation"] == "fast-forward"
            })
            .expect("main fast-forward receipt")["previewReceipt"]
            .as_str()
            .expect("receipt token")
            .to_owned();
        if first_receipt.is_none() {
            first_receipt = Some(matching.clone());
        }
        latest_receipt = Some(matching);
        if issued_count > MAX_PENDING_PREVIEW_RECEIPTS {
            break;
        }
    }
    assert!(issued_count > MAX_PENDING_PREVIEW_RECEIPTS);
    let run = json!({
        "source_ref": "refs/heads/feature",
        "target_ref": "refs/heads/main",
        "operation": "fast-forward",
        "expected_source_oid": source.to_string(),
        "expected_target_oid": fixture.head.to_string(),
        "confirm": true,
    });
    let mut expired = run.clone();
    expired["preview_receipt"] = json!(first_receipt.expect("first receipt"));
    let rejected = call_tool(&mut server, 1830, "branch.integrate.run", expired);
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), fixture.head);
    let mut current = run;
    current["preview_receipt"] = json!(latest_receipt.expect("latest receipt"));
    let applied = call_tool(&mut server, 1831, "branch.integrate.run", current);
    assert!(applied["error"].is_null(), "{applied}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), source);
}

#[test]
fn mcp_targeted_preview_issues_a_receipt_beyond_the_default_candidate_limit() {
    let (fixture, source) = integration_repository();
    let earlier_targets = MAX_PENDING_PREVIEW_RECEIPTS / INTEGRATION_RECEIPTS_PER_CANDIDATE + 1;
    for index in 0..earlier_targets {
        let reference = format!("refs/heads/early-{index:03}");
        fixture.repo.reference(&reference, fixture.head, true, "fixture").expect("branch");
    }
    fixture
        .repo
        .reference(LATE_PREVIEW_TARGET, fixture.head, true, "fixture")
        .expect("late branch");
    let mut server = Server::start(&fixture.path);
    let default_preview = call_tool(
        &mut server,
        1832,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(default_preview["error"].is_null(), "{default_preview}");
    let default_candidates = default_preview["result"]["structuredContent"]["result"]["candidates"]
        .as_array()
        .expect("default candidates");
    assert_eq!(
        default_candidates.len(),
        MAX_PENDING_PREVIEW_RECEIPTS / INTEGRATION_RECEIPTS_PER_CANDIDATE
    );
    assert!(
        !default_candidates.iter().any(|candidate| candidate["targetRef"] == LATE_PREVIEW_TARGET)
    );

    let preview = call_tool(
        &mut server,
        1833,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature", "target_ref": LATE_PREVIEW_TARGET}),
    );
    assert!(preview["error"].is_null(), "{preview}");
    let result = &preview["result"]["structuredContent"]["result"];
    let candidates = result["candidates"].as_array().expect("targeted candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["targetRef"], LATE_PREVIEW_TARGET);
    assert_eq!(candidates[0]["targetOid"], fixture.head.to_string());
    let receipts = result["previewReceipts"].as_array().expect("targeted receipts");
    assert_eq!(receipts.len(), INTEGRATION_RECEIPTS_PER_CANDIDATE);
    let receipt = receipts
        .iter()
        .find(|entry| {
            entry["targetRef"] == LATE_PREVIEW_TARGET && entry["operation"] == "fast-forward"
        })
        .expect("late target receipt")["previewReceipt"]
        .as_str()
        .expect("receipt token");
    let applied = call_tool(
        &mut server,
        1834,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": LATE_PREVIEW_TARGET,
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
    assert_eq!(applied["result"]["structuredContent"]["result"]["kind"], "applied");
    assert_eq!(fixture.repo.refname_to_id(LATE_PREVIEW_TARGET).unwrap(), source);
}

#[test]
fn mcp_targeted_preview_and_run_above_branch_limit() {
    let (fixture, source) = integration_repository();
    for index in 0..=PREVIEW_TARGET_LIMIT {
        let reference = format!("refs/heads/extra-{index:04}");
        fixture.repo.reference(&reference, fixture.head, true, "fixture").expect("branch");
    }
    let mut server = Server::start(&fixture.path);
    let unscoped = call_tool(
        &mut server,
        1836,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert_eq!(unscoped["result"]["isError"], true, "{unscoped}");
    let preview = call_tool(
        &mut server,
        1837,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature", "target_ref": "refs/heads/main"}),
    );
    assert!(preview["error"].is_null(), "{preview}");
    let result = &preview["result"]["structuredContent"]["result"];
    let candidates = result["candidates"].as_array().expect("targeted candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["targetRef"], "refs/heads/main");
    let receipts = result["previewReceipts"].as_array().expect("targeted receipts");
    let receipt = receipts
        .iter()
        .find(|entry| {
            entry["targetRef"] == "refs/heads/main" && entry["operation"] == "fast-forward"
        })
        .expect("target receipt")["previewReceipt"]
        .as_str()
        .expect("receipt token");
    let applied = call_tool(
        &mut server,
        1838,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": "refs/heads/main",
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
    assert_eq!(applied["result"]["structuredContent"]["result"]["kind"], "applied");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").expect("main tip"), source);
}

#[test]
fn mcp_targeted_preview_refuses_an_absent_branch_without_a_receipt() {
    let (fixture, _) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let preview = call_tool(
        &mut server,
        1835,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature", "target_ref": LATE_PREVIEW_TARGET}),
    );
    assert_eq!(preview["result"]["isError"], true, "{preview}");
    assert_eq!(preview["result"]["structuredContent"]["code"], "validation");
    assert!(preview["result"]["structuredContent"]["result"]["previewReceipts"].is_null());
}

#[test]
fn mcp_undo_requires_a_matching_seen_preview_receipt() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let preview = call_tool(
        &mut server,
        1560,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    let receipt = preview["result"]["structuredContent"]["result"]["previewReceipts"]
        .as_array()
        .expect("preview receipts")
        .iter()
        .find(|entry| {
            entry["targetRef"] == "refs/heads/main" && entry["operation"] == "fast-forward"
        })
        .expect("run receipt")["previewReceipt"]
        .as_str()
        .expect("receipt token");
    let applied = call_tool(
        &mut server,
        1561,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": "refs/heads/main",
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
    let undo = json!({
        "branch_ref": "refs/heads/main",
        "expected_current_oid": source.to_string(),
        "previous_oid": fixture.head.to_string(),
        "confirm": true,
    });
    let missing = call_tool(&mut server, 1562, "branch.integrate.undo", undo.clone());
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    let preview = call_tool(
        &mut server,
        1563,
        "branch.integrate.undo-preview",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": source.to_string(),
            "previous_oid": fixture.head.to_string(),
        }),
    );
    assert!(preview["error"].is_null(), "{preview}");
    let receipt = preview["result"]["structuredContent"]["result"]["previewReceipt"]
        .as_str()
        .expect("undo preview receipt");
    let mut wrong_previous = undo.clone();
    wrong_previous["previous_oid"] = json!(source.to_string());
    wrong_previous["preview_receipt"] = json!(receipt);
    let rejected = call_tool(&mut server, 1564, "branch.integrate.undo", wrong_previous);
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), source);
    let mut confirmed = undo;
    confirmed["preview_receipt"] = json!(receipt);
    let undone = call_tool(&mut server, 1565, "branch.integrate.undo", confirmed);
    assert!(undone["error"].is_null(), "{undone}");
    assert_eq!(undone["result"]["structuredContent"]["result"]["kind"], "undone");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), fixture.head);
}

#[test]
fn mcp_interleaved_previews_preserve_independent_integration_and_undo_receipts() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let first = call_tool(
        &mut server,
        1570,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    let run_receipt = first["result"]["structuredContent"]["result"]["previewReceipts"]
        .as_array()
        .expect("integration receipts")
        .iter()
        .find(|entry| {
            entry["targetRef"] == "refs/heads/main" && entry["operation"] == "fast-forward"
        })
        .expect("main receipt")["previewReceipt"]
        .as_str()
        .expect("integration token")
        .to_owned();
    let second = call_tool(
        &mut server,
        1571,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(second["error"].is_null(), "{second}");
    let applied = call_tool(
        &mut server,
        1572,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": "refs/heads/main",
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": run_receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
    let undo_preview = call_tool(
        &mut server,
        1573,
        "branch.integrate.undo-preview",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": source.to_string(),
            "previous_oid": fixture.head.to_string(),
        }),
    );
    let undo_receipt = undo_preview["result"]["structuredContent"]["result"]["previewReceipt"]
        .as_str()
        .expect("undo token")
        .to_owned();
    let third = call_tool(
        &mut server,
        1574,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(third["error"].is_null(), "{third}");
    let undone = call_tool(
        &mut server,
        1575,
        "branch.integrate.undo",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": source.to_string(),
            "previous_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": undo_receipt,
        }),
    );
    assert!(undone["error"].is_null(), "{undone}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), fixture.head);
}

#[test]
fn mcp_large_integration_preview_keeps_receipts_for_every_advertised_candidate() {
    const BRANCH_COUNT: usize = 180;
    const BRANCH_NAME_PADDING: usize = 80;
    const RECEIPTS_PER_CANDIDATE: usize = 3;

    let (fixture, source) = integration_repository();
    for index in 0..BRANCH_COUNT {
        let reference =
            format!("refs/heads/candidate-{index:03}-{}", "x".repeat(BRANCH_NAME_PADDING));
        fixture.repo.reference(&reference, fixture.head, true, "fixture").unwrap();
    }
    let (_, full) =
        json_in(&fixture.path, ["branch", "integrate", "preview", "refs/heads/feature"]);
    let full_candidates = full["result"]["candidates"].as_array().expect("full candidates");
    assert!(full_candidates.len() >= BRANCH_COUNT);

    let mut server = Server::start(&fixture.path);
    let response = call_tool(
        &mut server,
        1576,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(response["error"].is_null(), "{response}");
    assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
    let result = &response["result"]["structuredContent"]["result"];
    let candidates = result["candidates"].as_array().expect("bounded candidates");
    let receipts = result["previewReceipts"].as_array().expect("bounded receipts");
    assert!(!candidates.is_empty());
    assert!(candidates.len() < full_candidates.len());
    assert_eq!(receipts.len(), candidates.len() * RECEIPTS_PER_CANDIDATE);
    assert_eq!(
        response["result"]["structuredContent"]["warning"],
        "MCP tool output was truncated to the reply limit"
    );
    let advertised: BTreeSet<_> = candidates
        .iter()
        .map(|candidate| candidate["targetRef"].as_str().expect("target ref"))
        .collect();
    for receipt in receipts {
        let target = receipt["targetRef"].as_str().expect("receipt target");
        assert!(advertised.contains(target));
        assert!(!receipt["previewReceipt"].as_str().expect("receipt token").is_empty());
    }
    let candidate = candidates.first().expect("first advertised candidate");
    let target = candidate["targetRef"].as_str().expect("target ref");
    let receipt = receipts
        .iter()
        .find(|entry| entry["targetRef"] == target && entry["operation"] == "fast-forward")
        .expect("last target receipt")["previewReceipt"]
        .as_str()
        .expect("receipt token");
    let applied = call_tool(
        &mut server,
        1577,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": target,
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
    assert_eq!(fixture.repo.refname_to_id(target).unwrap(), source);
}

#[test]
fn mcp_preview_text_over_budget_still_advertises_usable_receipts() {
    let (fixture, source) = integration_repository();
    let padding = std::iter::repeat_n(
        "x".repeat(PREVIEW_REF_SEGMENT_PADDING),
        OVERSIZED_PREVIEW_BRANCH_PADDING / PREVIEW_REF_SEGMENT_PADDING,
    )
    .collect::<Vec<_>>()
    .join("/");
    for index in 0..OVERSIZED_PREVIEW_BRANCH_COUNT {
        let reference = format!("refs/heads/oversized-{index:03}/{padding}");
        fixture.repo.reference(&reference, fixture.head, true, "fixture").expect("branch");
    }
    let human =
        common::gv_in(&fixture.path, ["branch", "integrate", "preview", "refs/heads/feature"]);
    assert_eq!(human.status.code(), Some(0));
    assert!(human.stdout.len() > MCP_OUTPUT_BUDGET_BYTES);
    let mut server = Server::start(&fixture.path);
    let response = call_tool(
        &mut server,
        1578,
        "branch.integrate.preview",
        json!({"source_ref": "refs/heads/feature"}),
    );
    assert!(response["error"].is_null(), "{response}");
    assert!(
        serde_json::to_vec(&response).expect("response bytes").len() <= MCP_OUTPUT_BUDGET_BYTES
    );
    let result = &response["result"]["structuredContent"]["result"];
    let candidates = result["candidates"].as_array().expect("candidates");
    let receipts = result["previewReceipts"].as_array().expect("receipts");
    assert!(!candidates.is_empty());
    assert_eq!(receipts.len(), candidates.len() * INTEGRATION_RECEIPTS_PER_CANDIDATE);
    let target = candidates
        .iter()
        .filter_map(|candidate| candidate["targetRef"].as_str())
        .find(|target| *target != "refs/heads/feature")
        .expect("eligible target");
    let receipt = receipts
        .iter()
        .find(|item| item["targetRef"] == target && item["operation"] == "fast-forward")
        .expect("matching receipt")["previewReceipt"]
        .as_str()
        .expect("token");
    let applied = call_tool(
        &mut server,
        1579,
        "branch.integrate.run",
        json!({
            "source_ref": "refs/heads/feature",
            "target_ref": target,
            "operation": "fast-forward",
            "expected_source_oid": source.to_string(),
            "expected_target_oid": fixture.head.to_string(),
            "confirm": true,
            "preview_receipt": receipt,
        }),
    );
    assert!(applied["error"].is_null(), "{applied}");
}

#[test]
fn mcp_undo_preview_refuses_invalid_previous_without_receipt() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let preview = call_tool(
        &mut server,
        1580,
        "branch.integrate.undo-preview",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": fixture.head.to_string(),
            "previous_oid": source.to_string(),
        }),
    );
    assert_eq!(preview["result"]["isError"], true, "{preview}");
    assert!(preview["result"]["structuredContent"]["result"]["previewReceipt"].is_null());
}

#[test]
fn mcp_undo_preview_refuses_dirty_worktree_without_receipt() {
    let (fixture, source) = integrated_repository();
    std::fs::write(fixture.path.join(common::TRACKED), "dirty\n").expect("dirty target");
    let mut server = Server::start(&fixture.path);
    let preview = call_tool(
        &mut server,
        1581,
        "branch.integrate.undo-preview",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": source.to_string(),
            "previous_oid": fixture.head.to_string(),
        }),
    );
    assert_eq!(preview["result"]["isError"], true, "{preview}");
    assert_eq!(preview["result"]["structuredContent"]["code"], "branch_integration");
    assert_eq!(preview["result"]["structuredContent"]["class"], "refused");
    assert!(preview["result"]["structuredContent"]["result"]["previewReceipt"].is_null());
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), source);
}

#[test]
fn mcp_undo_preview_refuses_other_worktree_without_receipt() {
    let (fixture, source) = integrated_repository();
    fixture.repo.set_head("refs/heads/feature").expect("switch root branch");
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    fixture.repo.checkout_head(Some(&mut checkout)).expect("checkout feature");
    let other_path = fixture.temp.path().join("undo-worktree");
    let main = fixture.repo.find_reference("refs/heads/main").expect("main reference");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&main));
    fixture.repo.worktree("undo", &other_path, Some(&options)).expect("main worktree");
    let mut server = Server::start(&fixture.path);
    let preview = call_tool(
        &mut server,
        1582,
        "branch.integrate.undo-preview",
        json!({
            "branch_ref": "refs/heads/main",
            "expected_current_oid": source.to_string(),
            "previous_oid": fixture.head.to_string(),
        }),
    );
    assert_eq!(preview["result"]["isError"], true, "{preview}");
    assert_eq!(preview["result"]["structuredContent"]["code"], "branch_integration");
    assert_eq!(preview["result"]["structuredContent"]["class"], "refused");
    assert!(preview["result"]["structuredContent"]["result"]["previewReceipt"].is_null());
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), source);
}

#[test]
fn mcp_lease_take_cannot_bypass_integration_preview_receipts() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let reply = call_tool(
        &mut server,
        1566,
        "lease.take",
        json!({
            "owner": "integration-test",
            "task": "ngg-1544",
            "command": [
                "branch.integrate.run",
                "refs/heads/feature",
                "refs/heads/main",
                "fast-forward",
                "--expected-source-oid",
                source.to_string(),
                "--expected-target-oid",
                fixture.head.to_string(),
                "--confirm"
            ]
        }),
    );
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_eq!(fixture.repo.refname_to_id("refs/heads/main").unwrap(), fixture.head);
}

const INLINE_PATCH_BYTES: usize = 70 * 1024;
const FILE_PATCH_BYTES: usize = 300 * 1024;
const PREVIOUS_MCP_FRAME_BYTES: usize = 65_536;
const INLINE_CONFLICT_COUNT: usize = 5;
const INLINE_CONFLICT_BYTES: usize = git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES / 4;
const _: () = assert!(
    INLINE_CONFLICT_COUNT * INLINE_CONFLICT_BYTES <= git_engine::MAX_MERGED_CONFLICT_BATCH_BYTES
);
const MCP_FRAME_OVERHEAD_BYTES: usize = 1024 * 1024;
const READ_PAGE_BYTES: usize = 8 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const MERGED_CONTENT_BYTE: u8 = b'x';
#[cfg(unix)]
const MCP_RESPONSE_TIMEOUT_MS: i32 = 5_000;

#[test]
fn mcp_patch_apply_accepts_large_inline_and_file_inputs() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let stdin = server.send(&json!({
        "jsonrpc": "2.0", "id": 0, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"input_file": "-", "yes": true}}
    }));
    assert_eq!(stdin["error"]["code"], -32602);
    let patch = format!(
        "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -1 +1,2 @@\n one\n+{}\n",
        "x".repeat(FILE_PATCH_BYTES)
    );
    let input = fixture.path.join("mcp.patch");
    std::fs::write(&input, &patch).unwrap();
    let from_file = server.send(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"input_file": input.to_str().unwrap(), "yes": true}}
    }));
    assert_eq!(from_file["result"]["isError"], false, "{from_file}");
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(),
        format!("one\n{}\n", "x".repeat(FILE_PATCH_BYTES))
    );
    let original = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.reset(&original, git2::ResetType::Hard, None).unwrap();
    let inline = patch.replace(&"x".repeat(FILE_PATCH_BYTES), &"y".repeat(INLINE_PATCH_BYTES));
    assert!(inline.len() > PREVIOUS_MCP_FRAME_BYTES);
    let from_inline = server.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"patch": inline, "yes": true}}
    }));
    assert_eq!(from_inline["result"]["isError"], false, "{from_inline}");
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(),
        format!("one\n{}\n", "y".repeat(INLINE_PATCH_BYTES))
    );
}

#[test]
fn mcp_patch_apply_returns_a_bounded_truthful_receipt_after_publication() {
    const PATH_COUNT: usize = 700;
    const MIN_PUBLISHED_PATHS: usize = 600;
    const PATH_PADDING: usize = 140;

    let fixture = common::repository();
    let paths: Vec<_> = (0..PATH_COUNT)
        .map(|index| format!("receipt-{index:04}-{}.txt", "x".repeat(PATH_PADDING)))
        .collect();
    let patch = paths
        .iter()
        .map(|path| {
            format!(
                "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+published\n"
            )
        })
        .collect::<String>();
    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 1545, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"patch": patch, "yes": true}}
    }));
    let published = paths.iter().filter(|path| fixture.path.join(path).exists()).count();
    assert!(published >= MIN_PUBLISHED_PATHS, "published {published} paths");
    assert_eq!(published, PATH_COUNT);
    assert_eq!(response["result"]["isError"], false, "{response}");
    let receipt = &response["result"]["structuredContent"];
    assert_eq!(receipt["status"], "success", "{response}");
    assert_eq!(receipt["result"]["totalPathCount"], PATH_COUNT);
    assert_eq!(receipt["result"]["truncated"], true);
    let kept = receipt["result"]["appliedPaths"].as_array().unwrap();
    assert!(!kept.is_empty());
    assert!(kept.len() < PATH_COUNT);
    for (actual, expected) in kept.iter().zip(&paths) {
        assert_eq!(actual.as_str(), Some(expected.as_str()));
    }
    assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
}

#[cfg(unix)]
#[test]
fn mcp_rejects_oversized_serialized_request_id_before_patch_dispatch() {
    const JSON_NUL_BYTES: usize = 6;
    const JSON_STRING_QUOTES_BYTES: usize = 2;

    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let patch = "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -1 +1,2 @@\n one\n+published\n";
    let id = "x".repeat(MCP_OUTPUT_BUDGET_BYTES);
    assert!(serde_json::to_vec(&id).unwrap().len() > MAX_REQUEST_ID_BYTES);
    let rejected = server.send_with_timeout(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"patch": patch, "yes": true}}
    }));
    assert_eq!(rejected["id"], Value::Null);
    assert_eq!(rejected["error"]["code"], -32600);
    assert_eq!(std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(), "one\n");
    let escaped_id = "\0".repeat(MAX_REQUEST_ID_BYTES / JSON_NUL_BYTES + 1);
    assert!(escaped_id.len() < MAX_REQUEST_ID_BYTES);
    assert!(serde_json::to_vec(&escaped_id).unwrap().len() > MAX_REQUEST_ID_BYTES);
    let rejected_escaped = server.send(&json!({
        "jsonrpc": "2.0", "id": escaped_id, "method": "initialize"
    }));
    assert_eq!(rejected_escaped["error"]["code"], -32600);
    let largest_id = "x".repeat(MAX_REQUEST_ID_BYTES - JSON_STRING_QUOTES_BYTES);
    assert_eq!(serde_json::to_vec(&largest_id).unwrap().len(), MAX_REQUEST_ID_BYTES);
    let accepted = server.send(&json!({
        "jsonrpc": "2.0", "id": largest_id, "method": "initialize"
    }));
    assert_eq!(accepted["id"], largest_id);
    let recovered = server.send(&json!({"jsonrpc": "2.0", "id": 1542, "method": "initialize"}));
    assert_eq!(recovered["result"]["serverInfo"]["name"], "gv");
}

#[test]
fn mcp_file_inputs_require_regular_files_in_the_granted_repository() {
    let fixture = common::repository();
    let patch = "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -1 +1,2 @@\n one\n+outside\n";
    let outside = fixture.temp.path().join("outside.patch");
    std::fs::write(&outside, patch).unwrap();
    let (_, read) = json_in(&fixture.path, ["git", "file", "read", common::TRACKED]);
    let save = fixture.temp.path().join("outside-save.json");
    std::fs::write(
        &save,
        json!({
            "path": common::TRACKED,
            "content": "outside\n",
            "version": read["result"]["version"]
        })
        .to_string(),
    )
    .unwrap();
    let conflicts = fixture.temp.path().join("outside-conflicts.json");
    std::fs::write(&conflicts, "[]").unwrap();
    let mut server = Server::start(&fixture.path);
    for (id, name, path, yes) in [
        (101, "git.patch.apply", &outside, true),
        (102, "git.file.save", &save, false),
        (103, "git.conflicts.resolve-plan", &conflicts, true),
    ] {
        let arguments = if yes {
            json!({"input_file": path.to_str().unwrap(), "yes": true})
        } else {
            json!({"input_file": path.to_str().unwrap()})
        };
        let reply = server.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
        assert!(
            reply["result"]["structuredContent"]["message"]
                .as_str()
                .unwrap()
                .contains("granted repository"),
            "{reply}"
        );
    }
    let directory = fixture.path.join("input-directory");
    std::fs::create_dir(&directory).unwrap();
    let directory_reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 104, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"input_file": directory.to_str().unwrap(), "yes": true}}
    }));
    assert_failure(&directory_reply["result"]["structuredContent"], "validation", "invalid_input");
    assert!(
        directory_reply["result"]["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("regular file"),
        "{directory_reply}"
    );
    #[cfg(unix)]
    {
        let link = fixture.path.join("input-link.patch");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let linked = server.send(&json!({
            "jsonrpc": "2.0", "id": 105, "method": "tools/call",
            "params": {"name": "git.patch.apply", "arguments": {"input_file": link.to_str().unwrap(), "yes": true}}
        }));
        assert_failure(&linked["result"]["structuredContent"], "validation", "invalid_input");
    }
    let nested = take(
        &mut server,
        106,
        &["git", "patch", "apply", "--input-file", outside.to_str().unwrap(), "--yes"],
    );
    assert_eq!(nested["result"]["isError"], true, "{nested}");
    assert_failure(&nested["result"]["structuredContent"], "validation", "invalid_input");
    assert_eq!(std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(), "one\n");
}

#[test]
fn mcp_relative_file_input_uses_selected_repository_root_from_unrelated_directory() {
    let fixture = common::repository();
    let unrelated = tempfile::tempdir().unwrap();
    let patch = "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -1 +1,2 @@\n one\n+relative\n";
    let input_name = "relative.patch";
    std::fs::write(fixture.path.join(input_name), patch).unwrap();
    let mut server = Server::start_in(&fixture.path, unrelated.path());
    let applied = server.send(&json!({
        "jsonrpc": "2.0", "id": 1542, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {
            "input_file": input_name, "yes": true
        }}
    }));
    assert_eq!(applied["result"]["isError"], false, "{applied}");
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(),
        "one\nrelative\n"
    );
}

#[test]
fn mcp_rebase_plan_pages_require_the_original_input_digest() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent])
        .unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    let plan = git_engine::build_rebase_plan(
        fixture.path.to_str().unwrap(),
        &fixture.head.to_string(),
        &head.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    let plan_text = serde_json::to_string(&plan).unwrap();
    let inside = fixture.path.join("rebase-plan.json");
    let outside = fixture.temp.path().join("outside-rebase-plan.json");
    std::fs::write(&inside, &plan_text).unwrap();
    std::fs::write(&outside, &plan_text).unwrap();
    let mut server = Server::start(&fixture.path);

    for (id, name, yes) in [(1545, "git.rebase.parse", false), (1546, "git.rebase.execute", true)] {
        let arguments = if yes {
            json!({"input_file": outside, "yes": true})
        } else {
            json!({"input_file": outside})
        };
        let denied = server.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert_eq!(denied["result"]["isError"], true, "{denied}");
        assert_failure(&denied["result"]["structuredContent"], "validation", "invalid_input");
        assert!(
            denied["result"]["structuredContent"]["message"]
                .as_str()
                .unwrap()
                .contains("granted repository")
        );
        let stdin = server.send(&json!({
            "jsonrpc": "2.0", "id": id + 2, "method": "tools/call",
            "params": {"name": name, "arguments": {"input_file": "-", "yes": yes}}
        }));
        assert_eq!(stdin["error"]["code"], -32602);
        let command = if yes {
            vec!["git", "rebase", "execute", "--input-file", "-", "--yes"]
        } else {
            vec!["git", "rebase", "parse", "--input-file", "-"]
        };
        let nested = take(&mut server, id + 10, &command);
        assert_eq!(nested["result"]["isError"], true, "{nested}");
        assert_failure(&nested["result"]["structuredContent"], "validation", "invalid_input");
        assert!(
            nested["result"]["structuredContent"]["message"]
                .as_str()
                .unwrap()
                .contains("must name a file")
        );
    }
    assert_eq!(fixture.repo.head().unwrap().target(), Some(head));

    let parsed = server.send(&json!({
        "jsonrpc": "2.0", "id": 1549, "method": "tools/call",
        "params": {"name": "git.rebase.parse", "arguments": {"input_file": inside}}
    }));
    assert_eq!(parsed["result"]["isError"], false, "{parsed}");
    let parsed_page = &parsed["result"]["structuredContent"]["result"];
    assert_eq!(parsed_page["nextOffset"], Value::Null);
    assert_eq!(parsed_page["contentDigest"].as_str().unwrap().len(), SHA256_HEX_BYTES);
    assert_eq!(parsed_page["contentDigest"], format!("{:x}", Sha256::digest(plan_text.as_bytes())));
    assert_eq!(
        serde_json::from_str::<Value>(parsed_page["content"].as_str().unwrap()).unwrap(),
        serde_json::to_value(&plan).unwrap()
    );

    let mut large_plan = serde_json::to_value(&plan).unwrap();
    large_plan["steps"][0]["action"] = json!("reword");
    large_plan["steps"][0]["message"] = json!("é".repeat(MCP_OUTPUT_BUDGET_BYTES));
    let large_plan_file = fixture.path.join("large-rebase-plan.json");
    let large_plan_text = large_plan.to_string();
    std::fs::write(&large_plan_file, &large_plan_text).unwrap();
    let mut contents = String::new();
    let mut offset = 0;
    let mut pages = 0;
    let mut digest = None::<String>;
    loop {
        let mut arguments = json!({
            "input_file": large_plan_file, "offset": offset, "limit": READ_PAGE_BYTES
        });
        if let Some(digest) = &digest {
            arguments["contentDigest"] = json!(digest);
        }
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 1551, "method": "tools/call",
            "params": {"name": "git.rebase.parse", "arguments": arguments}
        }));
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
        let page = &response["result"]["structuredContent"]["result"];
        let page_digest = page["contentDigest"].as_str().unwrap();
        assert_eq!(page_digest.len(), SHA256_HEX_BYTES);
        assert_eq!(page_digest, format!("{:x}", Sha256::digest(large_plan_text.as_bytes())));
        if let Some(digest) = &digest {
            assert_eq!(page_digest, digest);
        }
        digest = Some(page_digest.to_owned());
        assert_eq!(page["offset"], offset);
        assert!(page["content"].as_str().unwrap().len() <= READ_PAGE_BYTES);
        contents.push_str(page["content"].as_str().unwrap());
        pages += 1;
        match page["nextOffset"].as_u64() {
            Some(next) => {
                assert!(next > offset);
                if pages == 1 {
                    let changed = large_plan_text.replace('é', "ø");
                    assert_eq!(changed.len(), large_plan_text.len());
                    assert_ne!(changed, large_plan_text);
                    std::fs::write(&large_plan_file, changed).unwrap();
                    let changed_page = server.send(&json!({
                        "jsonrpc": "2.0", "id": 1552, "method": "tools/call",
                        "params": {"name": "git.rebase.parse", "arguments": {
                            "input_file": large_plan_file, "offset": next,
                            "contentDigest": digest, "limit": READ_PAGE_BYTES
                        }}
                    }));
                    assert_eq!(changed_page["result"]["isError"], true, "{changed_page}");
                    assert_failure(
                        &changed_page["result"]["structuredContent"],
                        "validation",
                        "invalid_input",
                    );
                    assert!(
                        changed_page["result"]["structuredContent"]["message"]
                            .as_str()
                            .unwrap()
                            .contains("changed between pages")
                    );
                    let missing_digest = server.send(&json!({
                        "jsonrpc": "2.0", "id": 1553, "method": "tools/call",
                        "params": {"name": "git.rebase.parse", "arguments": {
                            "input_file": large_plan_file, "offset": next, "limit": READ_PAGE_BYTES
                        }}
                    }));
                    assert_eq!(missing_digest["error"]["code"], -32602);
                    std::fs::write(&large_plan_file, &large_plan_text).unwrap();
                }
                offset = next;
            }
            None => {
                assert_eq!(page["totalBytes"], contents.len());
                break;
            }
        }
    }
    assert!(pages > 1);
    assert!(contents.len() > MCP_OUTPUT_BUDGET_BYTES);
    assert_eq!(serde_json::from_str::<Value>(&contents).unwrap(), large_plan);

    let executed = server.send(&json!({
        "jsonrpc": "2.0", "id": 1550, "method": "tools/call",
        "params": {"name": "git.rebase.execute", "arguments": {"input_file": inside, "yes": true}}
    }));
    assert_eq!(executed["result"]["isError"], false, "{executed}");
    assert_eq!(executed["result"]["structuredContent"]["result"]["appliedStepCount"], 1);
}

#[cfg(unix)]
#[test]
fn mcp_file_inputs_reject_symlinks_within_the_granted_repository() {
    let fixture = common::repository();
    let patch = "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -1 +1,2 @@\n one\n+linked\n";
    let directory = fixture.path.join("input-directory");
    std::fs::create_dir(&directory).unwrap();
    let input = directory.join("input.patch");
    std::fs::write(&input, patch).unwrap();
    let file_link = fixture.path.join("input-link.patch");
    std::os::unix::fs::symlink(&input, &file_link).unwrap();
    let directory_link = fixture.path.join("input-link-directory");
    std::os::unix::fs::symlink(&directory, &directory_link).unwrap();
    let mut server = Server::start(&fixture.path);
    for (id, path) in [(107, file_link), (108, directory_link.join("input.patch"))] {
        let reply = server.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "git.patch.apply", "arguments": {"input_file": path, "yes": true}}
        }));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
    }
    assert_eq!(std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(), "one\n");
}
const FOREIGN_RUN_SEED: u8 = 91;
const COMPLETED_FOREIGN_RUN_SEED: u8 = 92;
const FOREIGN_RUN_CREATED_AT: i64 = 1;
const FOREIGN_FIRST_STEP_SEQUENCE: u64 = 1;

fn foreign_run_record(fixture: &common::Fixture, seed: u8) -> store::AgentRunRecord {
    store::AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("foreign-run".to_owned()).unwrap(),
            repository_id: fixture
                .temp
                .path()
                .join("missing-repository")
                .to_str()
                .unwrap()
                .to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Conflict,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: FOREIGN_RUN_CREATED_AT,
            updated_at_ms: FOREIGN_RUN_CREATED_AT,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "foreign-run".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Server {
    fn start(repository: &std::path::Path) -> Self {
        Self::start_with_options(repository, None, None)
    }

    fn start_in(repository: &std::path::Path, current_directory: &std::path::Path) -> Self {
        Self::start_with_options(repository, Some(current_directory), None)
    }

    fn start_with_data_dir(repository: &std::path::Path, data_dir: &std::path::Path) -> Self {
        Self::start_with_options(repository, None, Some(data_dir))
    }

    fn start_with_options(
        repository: &std::path::Path,
        current_directory: Option<&std::path::Path>,
        data_dir: Option<&std::path::Path>,
    ) -> Self {
        Self::start_with_options_and_network(
            repository,
            current_directory,
            data_dir,
            false,
            false,
            false,
        )
    }

    fn start_with_path_inspection(
        repository: &std::path::Path,
        data_dir: &std::path::Path,
    ) -> Self {
        Self::start_with_options_and_network(repository, None, Some(data_dir), false, true, false)
    }

    fn start_with_options_and_network(
        repository: &std::path::Path,
        current_directory: Option<&std::path::Path>,
        data_dir: Option<&std::path::Path>,
        authorize_conflict_operations: bool,
        allow_path_inspection: bool,
        authorize_retention_set: bool,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command.arg("--repo").arg(repository).arg("mcp");
        if authorize_conflict_operations {
            command.arg("--authorize-conflict-operations");
        }
        if allow_path_inspection {
            command.arg("--allow-path-inspection");
        }
        if authorize_retention_set {
            command.arg("--authorize-retention-set");
        }
        if let Some(current_directory) = current_directory {
            command.current_dir(current_directory);
        }
        if let Some(data_dir) = data_dir {
            command.env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self { child, input, output }
    }

    fn start_remote(runtime: &std::path::Path, grant: &str) -> Self {
        Self::start_remote_with_path_inspection(runtime, grant, false)
    }

    fn start_remote_with_path_inspection(
        runtime: &std::path::Path,
        grant: &str,
        allow_path_inspection: bool,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command.arg("--remote").arg(runtime).arg("--grant").arg(grant).arg("mcp");
        if allow_path_inspection {
            command.arg("--allow-path-inspection");
        }
        let mut child = command
            .env("GITVANE_DATA_DIR", runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self { child, input, output }
    }

    fn start_with_conflict_authorization(repository: &std::path::Path) -> Self {
        Self::start_authorized_in(repository, None)
    }

    fn start_authorized_in(
        repository: &std::path::Path,
        data_dir: Option<&std::path::Path>,
    ) -> Self {
        Self::start_with_options_and_network(repository, None, data_dir, true, false, false)
    }

    fn start_with_retention_authorization(
        repository: &std::path::Path,
        data_dir: &std::path::Path,
    ) -> Self {
        Self::start_with_options_and_network(repository, None, Some(data_dir), false, false, true)
    }

    fn send(&mut self, request: &Value) -> Value {
        self.send_bytes(serde_json::to_string(request).unwrap().as_bytes())
    }

    fn send_bytes(&mut self, request: &[u8]) -> Value {
        self.input.write_all(request).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        let bytes = self.output.read_line(&mut line).unwrap();
        assert!(bytes > 0, "gv mcp closed before a JSON-RPC response");
        serde_json::from_str(&line).unwrap()
    }

    #[cfg(unix)]
    fn send_with_timeout(&mut self, request: &Value) -> Value {
        self.input.write_all(serde_json::to_string(request).unwrap().as_bytes()).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
        let mut descriptor = libc::pollfd {
            fd: self.output.get_ref().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut descriptor, 1, MCP_RESPONSE_TIMEOUT_MS) };
        assert_eq!(ready, 1, "MCP server did not answer the nested input request");
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

#[test]
fn mcp_dependency_network_requires_the_online_mode() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("mcp-dependency-data");
    std::fs::create_dir_all(&data).expect("data directory");
    let offline_sql = store::open_peer_sql_store(&data).expect("offline settings store");
    let mut offline = shared_types::AppSettings::default();
    offline.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Offline;
    store::put_app_settings(&offline_sql, &offline).expect("store offline mode");
    drop(offline_sql);
    let mut server = Server::start_with_data_dir(&fixture.path, &data);
    let listed = server.send(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("MCP tools");
    assert!(tools.len() >= 2);
    for name in ["dependency.corpus.sync", "dependency.list"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).expect("dependency tool");
        assert!(tool["inputSchema"]["properties"]["allow_network"].is_null());
        let refused = server.send(&json!({
            "jsonrpc":"2.0", "id":2, "method":"tools/call",
            "params":{"name":name,"arguments":{"allow_network":true}}
        }));
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
    let denied = server.send(&json!({
        "jsonrpc":"2.0", "id":3, "method":"tools/call",
        "params":{"name":"dependency.corpus.sync","arguments":{"request":"{}"}}
    }));
    assert!(
        denied["result"]["structuredContent"]["message"]
            .as_str()
            .expect("network refusal")
            .contains("disabled")
    );
    drop(server);

    let sql = store::open_peer_sql_store(&data).expect("dependency settings store");
    let mut settings = shared_types::AppSettings::default();
    settings.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Online;
    store::put_app_settings(&sql, &settings).expect("enable online scan feature");
    drop(sql);

    let mut allowed = Server::start_with_data_dir(&fixture.path, &data);
    let invalid_request = allowed.send(&json!({
        "jsonrpc":"2.0", "id":4, "method":"tools/call",
        "params":{"name":"dependency.corpus.sync","arguments":{"request":"{}"}}
    }));
    let message = invalid_request["result"]["structuredContent"]["message"]
        .as_str()
        .expect("request validation");
    assert!(message.contains("invalid") || message.contains("missing"), "{message}");
    assert!(!message.contains("network"), "{message}");

    let scan = allowed.send(&json!({
        "jsonrpc":"2.0", "id":5, "method":"tools/call",
        "params":{"name":"dependency.list","arguments":{"outdated":true}}
    }));
    assert_eq!(scan["result"]["isError"], false, "{scan}");
    let scan_content = &scan["result"]["structuredContent"];
    assert_success(scan_content, "dependency.list", "list");
    assert!(scan_content["result"]["data"]["dependencies"].is_array(), "{scan}");
    assert!(scan_content.get("message").is_none(), "{scan}");
    drop(allowed);
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

#[test]
fn mcp_advertises_local_review_quality_and_dependency_tools() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc":"2.0","id":1541,"method":"tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("MCP tools");
    assert!(!tools.is_empty());
    let names =
        tools.iter().map(|tool| tool["name"].as_str().expect("tool name")).collect::<BTreeSet<_>>();
    let expected = [
        "review.local.advance",
        "review.local.merge",
        "review.local.diff",
        "review.local.thread-resolve",
        "review.local.check.run",
        "review.local.check.latest",
        "review.local.agent.capability",
        "review.local.agent.start",
        "review.local.agent.list",
        "review.local.agent.settle",
        "dependency.list",
        "dependency.diff",
        "dependency.origin",
        "dependency.corpus.status",
        "dependency.corpus.scheduled",
        "dependency.corpus.sync",
    ];
    assert_eq!(expected.len(), 16);
    for name in expected {
        assert!(names.contains(name), "missing MCP tool {name}");
    }
}

#[test]
fn mcp_rejects_resource_directory_overrides_for_host_sidecars() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("MCP tools");
    assert!(tools.len() >= 3);
    for name in
        ["review.local.check.run", "review.local.agent.capability", "review.local.agent.start"]
    {
        let tool = tools.iter().find(|tool| tool["name"] == name).expect("local review tool");
        assert!(tool["inputSchema"]["properties"]["resource_dir"].is_null());
        let rejected = server.send(&json!({
            "jsonrpc":"2.0", "id":2, "method":"tools/call",
            "params":{"name":name,"arguments":{"resource_dir":fixture.path}}
        }));
        assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
        assert!(
            rejected["error"]["message"]
                .as_str()
                .expect("typed rejection")
                .contains("host resource directory")
        );
    }
    let nested = take(
        &mut server,
        3,
        &["review", "local", "agent", "capability", "--resource-dir=/tmp/untrusted"],
    );
    assert_eq!(nested["result"]["isError"], true, "{nested}");
    assert_failure(&nested["result"]["structuredContent"], "validation", "invalid_input");
    assert!(
        nested["result"]["structuredContent"]["message"]
            .as_str()
            .expect("typed nested rejection")
            .contains("host resource directory")
    );
    assert_no_lease(&fixture.path);
}

fn leaf_names(command: &clap::Command, path: &mut Vec<String>, names: &mut Vec<String>) {
    for child in command.get_subcommands() {
        path.push(child.get_name().to_owned());
        if child.get_subcommands().next().is_some() {
            if child.get_arguments().next().is_some() {
                names.push(path.join("."));
            }
            leaf_names(child, path, names);
        } else {
            names.push(path.join("."));
        }
        path.pop();
    }
}

#[test]
fn mcp_advertises_local_review_reads_marks_and_draft_lifecycle_without_provider_submission() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1540, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    for name in [
        "review.provider.show",
        "review.provider.timeline",
        "review.provider.page",
        "review.provider.job-log",
        "review.analysis.resolve",
        "review.analysis.manifest",
        "review.analysis.page",
        "review.analysis.rank",
        "review.analysis.file-diff",
        "review.mark.set",
        "review.mark.clear",
        "review.mark.list",
        "review.draft.delete-comment",
        "review.draft",
        "review.draft.discard",
        "review.draft.confirm",
        "review.draft.reopen",
        "review.draft.anchor-hash",
        "review.draft.reconcile",
        "review.draft.reconcile-submission",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    let save = tools.iter().find(|tool| tool["name"] == "review.draft").unwrap();
    assert_eq!(save["inputSchema"]["required"], json!(["payload"]));
    let missing_payload = server.send(&json!({
        "jsonrpc": "2.0", "id": 1543, "method": "tools/call",
        "params": {"name": "review.draft", "arguments": {}}
    }));
    assert_eq!(missing_payload["error"]["code"], -32602);
    assert!(!tools.iter().any(|tool| tool["name"] == "review.provider.submit"));
    assert!(!tools.iter().any(|tool| tool["name"] == "review.submit"));
    assert!(!tools.iter().any(|tool| tool["name"] == "review.analysis.start"));
    let refused = server.send(&json!({
        "jsonrpc": "2.0", "id": 1541, "method": "tools/call",
        "params": {"name": "review.provider.submit", "arguments": {}}
    }));
    assert_eq!(refused["error"]["code"], -32602);
}

#[test]
fn remote_mcp_does_not_advertise_local_review_tools() {
    let runtime = tempfile::tempdir().unwrap();
    let mut server = Server::start_remote(runtime.path(), "admitted-repository");
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1542, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().all(|tool| !tool["name"].as_str().unwrap().starts_with("review.")),
        "remote MCP exposed local review tools"
    );
}

#[test]
fn ungranted_mcp_withholds_repository_provider_tools() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let initialized = server.send(&json!({
        "jsonrpc": "2.0", "id": 1537, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
    }));
    assert_eq!(initialized["id"], 1537);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1538, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    for name in [
        "account.provider.list",
        "issue.tracker.connections",
        "issue.tracker.bindings",
        "issue.tracker.preview",
        "issue.tracker.previews",
        "issue.tracker.asset",
        "issue.tracker.assigned",
        "issue.tracker.open",
        "feedback.kinds",
        "stack.overlaps",
        "stack.revision",
        "stack.dropped.list",
        "stack.dropped.reviewed",
        "stack.branches",
        "stack.operation",
        "stack.incomplete",
        "stack.recoverable",
        "stack.import-preview",
        "stack.import",
        "stack.projection",
        "stack.navigation",
        "stack.detect-merge",
        "stack.reparent",
        "stack.refresh-restore",
        "stack.restore-backup",
        "pr.inbox.list",
        "pr.inbox.filter.list",
        "pr.view.list",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    for name in [
        "account.provider.map",
        "issue.provider.list",
        "issue.provider.show",
        "issue.provider.browse",
        "account.provider.connect",
        "account.provider.disconnect",
        "account.provider.oauth.availability",
        "account.provider.oauth.begin",
        "account.provider.oauth.verify",
        "account.provider.oauth.callback",
        "account.provider.oauth.poll",
        "account.provider.oauth.cancel",
        "issue.tracker.connect",
        "issue.tracker.disconnect",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.browse",
        "feedback.submit",
        "store.compact",
        "store.export",
        "store.import",
        "review.submit",
        "review.provider.submit",
        "review.provider.reply",
        "review.provider.resolve",
        "review.provider.unresolve",
        "review.provider.edit",
        "review.provider.delete",
        "review.provider.react",
        "review.provider.thread",
        "review.provider.conversation",
        "review.provider.minimize",
        "review.provider.pending-start",
        "review.provider.pending-submit",
        "review.provider.dismiss",
        "pr.merge",
        "pr.enable-auto-merge",
        "pr.disable-auto-merge",
        "pr.enqueue",
        "pr.dequeue",
        "pr.close",
        "pr.reopen",
        "pr.ready",
        "pr.rerun-checks",
        "pr.rerun-job",
        "pr.request-reviewers",
        "pr.remove-reviewers",
        "pr.labels",
        "pr.checkout",
    ] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
    }
    let refused = server.send(&json!({
        "jsonrpc": "2.0", "id": 1539, "method": "tools/call",
        "params": {"name": "issue.provider.list", "arguments": {
            "connection_id": "account", "repository": "team/other"
        }}
    }));
    assert_eq!(refused["error"]["code"], -32602);
    let refused_map = server.send(&json!({
        "jsonrpc": "2.0", "id": 1541, "method": "tools/call",
        "params": {"name": "account.provider.map", "arguments": {
            "connection_id": "account", "full_path": "team/other"
        }}
    }));
    assert_eq!(refused_map["error"]["code"], -32602);
}

#[test]
fn granted_mcp_advertises_provider_issue_reads_with_repository_admission() {
    let temp = tempfile::tempdir().unwrap();
    let mut server = Server::start_remote(temp.path(), "admitted-repository");
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1540, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 2);
    assert!(tools.iter().any(|tool| tool["name"] == "account.provider.map"));
    for name in ["issue.provider.list", "issue.provider.show"] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    for name in ["issue.provider.browse", "issue.tracker.browse"] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
    }
    for name in
        ["pr.inbox.list", "pr.view.list", "pr.view.upsert", "pr.view.delete", "pr.link.resolve"]
    {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    for name in ["pr.inbox.filter.list", "pr.inbox.filter.upsert"] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
    }
    for name in [
        "issue.tracker.bindings",
        "issue.tracker.preview",
        "issue.tracker.previews",
        "issue.tracker.asset",
        "issue.tracker.assigned",
        "issue.tracker.open",
    ] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
    }
    for name in ["issue.provider.list", "issue.provider.show"] {
        let mut arguments = json!({
            "connection_id": "account", "repository": "team/other"
        });
        if name == "issue.provider.show" {
            arguments["number"] = json!(7);
        }
        let refused = server.send(&json!({
            "jsonrpc": "2.0", "id": 1543, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_failure(&refused["result"]["structuredContent"], "credential_file", "refused");
    }
    let map = server.send(&json!({
        "jsonrpc": "2.0", "id": 1542, "method": "tools/call",
        "params": {"name": "account.provider.map", "arguments": {
            "connection_id": "missing", "full_path": "team/other"
        }}
    }));
    assert_eq!(map["result"]["isError"], true);
    assert_failure(&map["result"]["structuredContent"], "credential_file", "refused");
}

#[test]
fn mcp_provider_reads_refuse_token_env_and_expose_only_saved_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let mut server = Server::start_remote(temp.path(), "admitted-repository");
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1544, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 3);
    for (name, mut arguments) in [
        ("account.provider.map", json!({"connection_id": "account", "full_path": "team/repo"})),
        ("issue.provider.list", json!({"connection_id": "account", "repository": "team/repo"})),
        (
            "issue.provider.show",
            json!({"connection_id": "account", "repository": "team/repo", "number": 7}),
        ),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert!(tool["inputSchema"]["properties"]["token_env"].is_null(), "{name}");
        let saved_only = server.send(&json!({
            "jsonrpc": "2.0", "id": 1545, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert_eq!(saved_only["result"]["isError"], true, "{saved_only}");
        assert_failure(&saved_only["result"]["structuredContent"], "credential_file", "refused");
        arguments["token_env"] = json!("HOME");
        let refused = server.send(&json!({
            "jsonrpc": "2.0", "id": 1546, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
        assert!(refused["error"]["message"].as_str().unwrap().contains("saved credential"));
    }
}

#[test]
fn mcp_provider_reads_do_not_accept_a_project_id_outside_the_admitted_repository() {
    let temp = tempfile::tempdir().unwrap();
    let mut server = Server::start_remote(temp.path(), "admitted-repository");
    let listed =
        server.send(&json!({"jsonrpc": "2.0", "id": RENAME_REQUEST_ID, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let mut checked = 0;
    for (name, mut arguments) in [
        ("account.provider.map", json!({"connection_id": "account", "full_path": "team/repo"})),
        ("issue.provider.list", json!({"connection_id": "account", "repository": "team/repo"})),
        (
            "issue.provider.show",
            json!({"connection_id": "account", "repository": "team/repo", "number": RENAME_ISSUE_NUMBER}),
        ),
    ] {
        let matches = tools.iter().filter(|tool| tool["name"] == name).collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "{name}");
        assert!(matches[0]["inputSchema"]["properties"]["remote_id"].is_null(), "{name}");
        arguments["remote_id"] = json!("42");
        let refused = call_tool(&mut server, RENAME_REQUEST_ID, name, arguments);
        assert_eq!(refused["error"]["code"], INVALID_PARAMS_CODE, "{refused}");
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn mcp_asset_reply_refuses_oversize_without_truncating_base64() {
    let small_base64 = "AQID";
    let small = Output::new(
        "issue.tracker.asset",
        &json!({"assetId": "icon", "base64": small_base64}),
        format!("{small_base64}\n"),
    )
    .unwrap();
    let delivered = asset_tool_response(json!(1537), small).unwrap();
    assert_eq!(delivered["result"]["isError"], false);
    assert_eq!(delivered["result"]["structuredContent"]["result"]["base64"], small_base64);
    let base64 = "A".repeat(MCP_OUTPUT_BUDGET_BYTES);
    let output = Output::new(
        "issue.tracker.asset",
        &json!({"assetId": "icon", "base64": base64.clone()}),
        format!("{base64}\n"),
    )
    .unwrap();
    let reply = asset_tool_response(json!(1538), output).unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert_failure(&reply["result"]["structuredContent"], "mcp_asset_too_large", "refused");
    assert!(serde_json::to_vec(&reply).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
}

#[cfg(unix)]
#[test]
fn mcp_broken_stdout_pipe_exits_quietly() {
    let (reader, writer) = UnixStream::pair().unwrap();
    drop(reader);
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n").unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(141));
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[cfg(unix)]
#[test]
fn mcp_stdin_read_error_is_typed() {
    let fixture = common::repository();
    let directory = std::fs::File::open(&fixture.path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("mcp")
        .stdin(Stdio::from(directory))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(common::INTERNAL_EXIT));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cli_mcp_io"));
}

#[test]
fn mcp_drains_oversized_frame_and_bounds_preserved_request_id() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let resolutions: Vec<_> = (0..INLINE_CONFLICT_COUNT)
        .map(|index| {
            json!({
                "path": format!("conflict-{index}.txt"),
                "choice": {"kind": "merged", "content": vec![MERGED_CONTENT_BYTE; INLINE_CONFLICT_BYTES]},
            })
        })
        .collect();
    assert_eq!(resolutions.len(), INLINE_CONFLICT_COUNT);
    let mut oversized = json!({
        "jsonrpc": "2.0", "id": 1542, "method": "tools/call",
        "params": {"name": "git.conflicts.resolve-plan", "arguments": {
            "resolutions": serde_json::to_string(&resolutions).unwrap(), "yes": true,
        }},
    });
    assert!(serde_json::to_vec(&oversized).unwrap().len() > MAX_LINE_BYTES);
    let response = server.send(&oversized);
    assert_eq!(response["id"], 1542);
    assert_eq!(response["error"]["code"], -32600);
    oversized["id"] = json!("x".repeat(MAX_REQUEST_ID_BYTES));
    let rejected = server.send(&oversized);
    assert_eq!(rejected["id"], Value::Null);
    assert_eq!(rejected["error"]["code"], -32700);
    let recovered = server.send(&json!({"jsonrpc": "2.0", "id": 1543, "method": "initialize"}));
    assert_eq!(recovered["id"], 1543);
    assert_eq!(recovered["result"]["serverInfo"]["name"], "gv");
}

fn schema_accepts(schema: &Value, input: &Value) -> bool {
    let Some(object) = input.as_object() else {
        return false;
    };
    if schema["minProperties"].as_u64().is_some_and(|minimum| (object.len() as u64) < minimum) {
        return false;
    }
    if schema["required"].as_array().is_some_and(|required| {
        required.iter().any(|name| !object.contains_key(name.as_str().unwrap()))
    }) {
        return false;
    }
    if let Some(parts) = schema["allOf"].as_array()
        && parts.iter().any(|part| !schema_accepts(part, input))
    {
        return false;
    }
    if !schema["not"].is_null() && schema_accepts(&schema["not"], input) {
        return false;
    }
    for keyword in ["anyOf", "oneOf"] {
        if let Some(choices) = schema[keyword].as_array() {
            let matches = choices.iter().filter(|choice| schema_accepts(choice, input)).count();
            if matches == 0 || (keyword == "oneOf" && matches != 1) {
                return false;
            }
        }
    }
    if schema["properties"].is_null() {
        return true;
    }
    object.iter().all(|(name, value)| {
        let field = &schema["properties"][name];
        if field.is_null() {
            return schema["additionalProperties"] != false;
        }
        let valid_type = match field["type"].as_str() {
            Some("boolean") => value.is_boolean(),
            Some("integer") => value.as_i64().is_some() || value.as_u64().is_some(),
            Some("string") => value.is_string(),
            Some("array") => value.is_array(),
            _ => true,
        };
        if !valid_type {
            return false;
        }
        if !field["const"].is_null() && field["const"] != *value {
            return false;
        }
        if let Some(minimum) = field["minimum"].as_u64()
            && !value.as_u64().is_some_and(|number| number >= minimum)
        {
            return false;
        }
        if let Some(maximum) = field["maximum"].as_u64()
            && !value.as_u64().is_some_and(|number| number <= maximum)
        {
            return false;
        }
        if let Some(items) = value.as_array() {
            if let Some(minimum) = field["minItems"].as_u64()
                && (items.len() as u64) < minimum
            {
                return false;
            }
            if let Some(maximum) = field["maxItems"].as_u64()
                && (items.len() as u64) > maximum
            {
                return false;
            }
            if let Some(minimum) = field["items"]["minLength"].as_u64() {
                return items
                    .iter()
                    .all(|item| item.as_str().is_some_and(|text| text.len() as u64 >= minimum));
            }
        }
        if let Some(minimum) = field["minLength"].as_u64() {
            return value.as_str().is_some_and(|text| text.len() as u64 >= minimum);
        }
        true
    })
}

fn sample_value(arg: &clap::Arg) -> Value {
    let text = arg
        .get_possible_values()
        .into_iter()
        .find(|value| !value.is_hide_set())
        .map(|value| value.get_name().to_owned())
        .unwrap_or_else(|| "1".to_owned());
    match arg.get_action() {
        clap::ArgAction::SetTrue => json!(true),
        clap::ArgAction::SetFalse => json!(false),
        clap::ArgAction::Count => json!(1),
        clap::ArgAction::Append => json!([text]),
        _ if arg.get_num_args().is_some_and(|range| range.max_values() > 1) => json!([text]),
        _ => json!(text),
    }
}

fn arg_words(arg: &clap::Arg, value: &Value) -> Vec<String> {
    let values = if let Some(items) = value.as_array() {
        items.iter().map(|item| item.as_str().unwrap().to_owned()).collect::<Vec<_>>()
    } else if let Some(text) = value.as_str() {
        vec![text.to_owned()]
    } else {
        Vec::new()
    };
    if let Some(long) = arg.get_long() {
        if values.is_empty() {
            return vec![format!("--{long}")];
        }
        return values.into_iter().map(|value| format!("--{long}={value}")).collect();
    }
    if let Some(short) = arg.get_short() {
        if values.is_empty() {
            return vec![format!("-{short}")];
        }
        return values.into_iter().flat_map(|value| [format!("-{short}"), value]).collect();
    }
    values
}

#[test]
fn every_tool_schema_rejects_clap_rejected_missing_inputs() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 90, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let root = Cli::command();
        let command = name
            .split('.')
            .fold(&root, |command, part| command.find_subcommand(part).unwrap())
            .clone();
        let empty = json!({});
        let unknown = json!({"unknown_schema_field": true});
        assert!(
            command
                .clone()
                .try_get_matches_from([command.get_name(), "--unknown_schema_field"])
                .is_err()
        );
        assert!(!schema_accepts(&tool["inputSchema"], &unknown), "{name} accepts unknown input");
        if command.clone().try_get_matches_from([command.get_name()]).is_err() {
            assert!(!schema_accepts(&tool["inputSchema"], &empty), "{name} accepts empty input");
        }
    }
}

#[test]
fn every_tool_schema_rejects_clap_conflicts() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 92, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let root = Cli::command();
    let mut checked = 0;
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let command =
            name.split('.').fold(&root, |parent, part| parent.find_subcommand(part).unwrap());
        let mut pairs = BTreeSet::new();
        for arg in command.get_arguments() {
            for other in command.get_arg_conflicts_with(arg) {
                pairs.insert([arg.get_id().as_str(), other.get_id().as_str()].map(str::to_owned));
            }
            if arg.is_exclusive_set() {
                for other in command.get_arguments().filter(|other| other.get_id() != arg.get_id())
                {
                    pairs.insert(
                        [arg.get_id().as_str(), other.get_id().as_str()].map(str::to_owned),
                    );
                }
            }
        }
        for group in command.get_groups().filter(|group| !(*group).clone().is_multiple()) {
            let members: Vec<_> = group.get_args().map(|arg| arg.as_str()).collect();
            for (index, first) in members.iter().enumerate() {
                for second in members.iter().skip(index + 1) {
                    pairs.insert([first.to_string(), second.to_string()]);
                }
            }
        }
        for [first, second] in pairs {
            let first_arg =
                command.get_arguments().find(|arg| arg.get_id().as_str() == first).unwrap();
            let second_arg =
                command.get_arguments().find(|arg| arg.get_id().as_str() == second).unwrap();
            let position = |arg: &clap::Arg| {
                command.get_positionals().position(|other| other.get_id() == arg.get_id())
            };
            let last_index = [first_arg, second_arg].iter().filter_map(|arg| position(arg)).max();
            let mut involved = vec![first_arg, second_arg];
            involved.extend(command.get_positionals().filter(|arg| {
                arg.get_id().as_str() != first
                    && arg.get_id().as_str() != second
                    && position(arg) < last_index
            }));
            let mut input = serde_json::Map::new();
            for arg in &involved {
                input.insert(arg.get_id().as_str().to_owned(), sample_value(arg));
            }
            let input = Value::Object(input);
            involved.sort_by_key(|arg| position(arg));
            let mut argv = vec![command.get_name().to_owned()];
            for arg in involved.iter().filter(|arg| position(arg).is_none()) {
                argv.extend(arg_words(arg, &input[arg.get_id().as_str()]));
            }
            for arg in involved.iter().filter(|arg| position(arg).is_some()) {
                argv.extend(arg_words(arg, &input[arg.get_id().as_str()]));
            }
            assert!(
                command.clone().try_get_matches_from(argv).is_err(),
                "{name}: {first} with {second} should conflict"
            );
            assert!(
                !schema_accepts(&tool["inputSchema"], &input),
                "{name} accepts {first} with {second}"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no Clap conflicts were checked");
}

#[test]
fn every_tool_schema_rejects_empty_values_rejected_by_clap_parsers() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 93, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let root = Cli::command();
    let mut checked = 0;
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let command =
            name.split('.').fold(&root, |parent, part| parent.find_subcommand(part).unwrap());
        for arg in command.get_arguments() {
            let field = &tool["inputSchema"]["properties"][arg.get_id().as_str()];
            let string_field = if field["type"] == "array" { &field["items"] } else { field };
            if string_field["type"] != "string" {
                continue;
            }
            let probe = clap::Command::new("probe").arg(
                clap::Arg::new("value").long("value").value_parser(arg.get_value_parser().clone()),
            );
            if probe.try_get_matches_from(["probe", "--value="]).is_ok() {
                continue;
            }
            let empty = if field["type"] == "array" { json!([""]) } else { json!("") };
            let mut input = serde_json::Map::new();
            input.insert(arg.get_id().as_str().to_owned(), empty);
            let input = Value::Object(input);
            assert_eq!(string_field["minLength"], 1, "{name}: {} lacks minLength", arg.get_id());
            assert!(
                !schema_accepts(&tool["inputSchema"], &input),
                "{name} accepts empty {}",
                arg.get_id()
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no non-empty value parsers were checked");
}

#[test]
fn lease_take_schema_rejects_an_empty_command() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 91, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let lease = tools.iter().find(|tool| tool["name"] == "lease.take").unwrap();
    let command =
        Cli::command().find_subcommand("lease").unwrap().find_subcommand("take").unwrap().clone();
    let no_command = json!({"owner": "agent", "task": "task", "command": []});
    assert!(command.try_get_matches_from(["take", "--owner=agent", "--task=task", "--"]).is_ok());
    assert!(!schema_accepts(&lease["inputSchema"], &no_command));
}

#[test]
fn false_flag_does_not_conflict_with_a_commit_selector() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 94, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let diff = tools.iter().find(|tool| tool["name"] == "diff").unwrap();
    let arguments = json!({"staged": false, "commit": "HEAD"});
    let command = Cli::command().find_subcommand("diff").unwrap().clone();
    assert!(command.try_get_matches_from(["diff", "--commit=HEAD"]).is_ok());
    assert!(schema_accepts(&diff["inputSchema"], &arguments));
    let (_, expected) = json_in(&fixture.path, ["diff", "--commit", "HEAD"]);
    let actual = server.send(&json!({
        "jsonrpc": "2.0", "id": 95, "method": "tools/call",
        "params": {"name": "diff", "arguments": arguments}
    }));
    assert_eq!(actual["result"]["structuredContent"], expected);
}

#[test]
fn checkout_mcp_schema_and_tool_support_exact_commit_selection() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 96, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let checkout = tools.iter().find(|tool| tool["name"] == "checkout").unwrap();
    let oid = fixture.head.to_string();
    assert!(schema_accepts(&checkout["inputSchema"], &json!({"revision": "HEAD"})));
    assert!(schema_accepts(&checkout["inputSchema"], &json!({"commit": oid})));
    assert!(!schema_accepts(&checkout["inputSchema"], &json!({})));
    assert!(!schema_accepts(&checkout["inputSchema"], &json!({"revision": "HEAD", "commit": oid})));

    let reply = call_tool(&mut server, 97, "checkout", json!({"commit": oid}));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let result = &reply["result"]["structuredContent"];
    assert_success(result, "checkout", "checkoutCommit");
    assert_eq!(result["result"]["data"]["headOid"], oid);
    assert!(result["result"]["data"]["branchName"].is_null());
    assert!(fixture.repo.head_detached().unwrap());
}

#[test]
fn branch_hygiene_mcp_input_exposes_and_forwards_ignored_opt_in() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 201, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let hygiene = tools.iter().find(|tool| tool["name"] == "branch.hygiene").unwrap();
    assert_eq!(hygiene["inputSchema"]["properties"]["include_ignored"]["type"], "boolean");
    let arguments = json!({"cleanup": true, "include_ignored": true});
    assert!(schema_accepts(&hygiene["inputSchema"], &arguments));
    let (_, expected) =
        json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--include-ignored"]);
    let actual = server.send(&json!({
        "jsonrpc": "2.0", "id": 202, "method": "tools/call",
        "params": {"name": "branch.hygiene", "arguments": arguments}
    }));
    assert_eq!(actual["result"]["structuredContent"], expected);
}

#[test]
fn empty_path_arrays_are_rejected_like_clap() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 96, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let root = Cli::command();
    let arguments = json!({"paths": []});
    for name in ["stage", "unstage"] {
        let command = root.find_subcommand(name).unwrap().clone();
        assert!(command.try_get_matches_from([name]).is_err(), "{name} accepts no paths");
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["properties"]["paths"]["minItems"], 0);
        let choices = tool["inputSchema"]["oneOf"].as_array().unwrap();
        assert!(choices.iter().any(|choice| choice["properties"]["paths"]["minItems"] == 1));
        assert!(!schema_accepts(&tool["inputSchema"], &arguments));
    }
}

#[test]
fn mcp_exact_stage_and_unstage_use_literal_file_operations() {
    let fixture = common::repository();
    let literal = "mcp[1].txt";
    let pattern_match = "mcp1.txt";
    std::fs::write(fixture.path.join(literal), "literal\n").unwrap();
    std::fs::write(fixture.path.join(pattern_match), "pattern\n").unwrap();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1710, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    for name in ["stage", "unstage"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["properties"]["exact"]["type"], "boolean");
        assert!(schema_accepts(&tool["inputSchema"], &json!({"exact": true, "paths": [literal]})));
    }
    let staged = call_tool(&mut server, 1711, "stage", json!({"exact": true, "paths": [literal]}));
    assert_eq!(staged["result"]["isError"], false, "{staged}");
    assert_eq!(staged["result"]["structuredContent"]["result"]["paths"], json!([literal]));
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(std::path::Path::new(literal), 0).is_some());
    assert!(index.get_path(std::path::Path::new(pattern_match), 0).is_none());
    drop(index);
    let unstaged =
        call_tool(&mut server, 1712, "unstage", json!({"exact": true, "paths": [literal]}));
    assert_eq!(unstaged["result"]["isError"], false, "{unstaged}");
    assert_eq!(unstaged["result"]["structuredContent"]["result"]["paths"], json!([literal]));
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(std::path::Path::new(literal), 0).is_none());
}

#[test]
fn mcp_exact_stage_and_unstage_distinguish_a_literal_raw_path_prefix() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(COLLIDING_PATH), "literal\n").unwrap();
    std::fs::write(fixture.path.join(common::TRACKED), "neighbor change\n").unwrap();
    let original_neighbor = fixture
        .repo
        .index()
        .unwrap()
        .get_path(std::path::Path::new(common::TRACKED), 0)
        .unwrap()
        .id;
    let mut server = Server::start(&fixture.path);

    let staged =
        call_tool(&mut server, 1713, "stage", json!({"exact": true, "paths": [COLLIDING_PATH]}));
    assert_eq!(staged["result"]["isError"], false, "{staged}");
    assert_eq!(staged["result"]["structuredContent"]["result"]["paths"], json!([COLLIDING_PATH]));
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(std::path::Path::new(COLLIDING_PATH), 0).is_some());
    assert_eq!(
        index.get_path(std::path::Path::new(common::TRACKED), 0).unwrap().id,
        original_neighbor
    );
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let staged_neighbor = index.get_path(std::path::Path::new(common::TRACKED), 0).unwrap().id;
    drop(index);

    let unstaged =
        call_tool(&mut server, 1714, "unstage", json!({"exact": true, "paths": [COLLIDING_PATH]}));
    assert_eq!(unstaged["result"]["isError"], false, "{unstaged}");
    assert_eq!(unstaged["result"]["structuredContent"]["result"]["paths"], json!([COLLIDING_PATH]));
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(std::path::Path::new(COLLIDING_PATH), 0).is_none());
    assert_eq!(
        index.get_path(std::path::Path::new(common::TRACKED), 0).unwrap().id,
        staged_neighbor
    );
}

#[test]
fn mcp_exact_missing_literal_raw_path_prefix_reports_the_requested_path() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let expected = format!("pathspec '{COLLIDING_PATH}' did not match any files");

    for (id, command) in [(1715, "stage"), (1716, "unstage")] {
        let reply =
            call_tool(&mut server, id, command, json!({"exact": true, "paths": [COLLIDING_PATH]}));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let failure = &reply["result"]["structuredContent"];
        assert_failure(failure, "stage_pathspec_unmatched", "invalid_input");
        assert_eq!(failure["message"], expected);
    }
}

#[test]
fn mcp_log_refs_schema_limit_has_no_separator_slot() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 97, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let log_options = [
        "limit",
        "cursor",
        "graph",
        "author",
        "since",
        "until",
        "oneline",
        "follow",
        "path",
        "paths",
        "pickaxe_regex",
        "pickaxe_string",
    ];
    let log = Cli::command().find_subcommand("log").unwrap().clone();
    let actual_options: BTreeSet<_> = log
        .get_arguments()
        .filter(|arg| arg.get_id().as_str() != "refs")
        .map(|arg| arg.get_id().as_str())
        .collect();
    assert_eq!(actual_options, log_options.into_iter().collect());
    let log_limit = MAX_ARGUMENTS - log_options.len();
    let log_tool = tools.iter().find(|tool| tool["name"] == "log").unwrap();
    assert_eq!(log_tool["inputSchema"]["properties"]["refs"]["maxItems"], log_limit);
    let mut refs_only = json!({"refs": vec!["HEAD"; log_limit]});
    assert!(schema_accepts(&log_tool["inputSchema"], &refs_only));
    refs_only["refs"] = json!(vec!["HEAD"; log_limit + 1]);
    assert!(!schema_accepts(&log_tool["inputSchema"], &refs_only));
    let all_options = json!({
        "limit": 1,
        "cursor": "snapshot:position",
        "graph": true,
        "author": "author",
        "since": "yesterday",
        "until": "today",
        "oneline": true,
        "refs": vec!["HEAD"; log_limit]
    });
    assert!(schema_accepts(&log_tool["inputSchema"], &all_options));
    let mut too_many_options = all_options.clone();
    too_many_options["refs"] = json!(vec!["HEAD"; log_limit + 1]);
    assert!(!schema_accepts(&log_tool["inputSchema"], &too_many_options));
    let at_limit = server.send(&json!({
        "jsonrpc": "2.0", "id": 98, "method": "tools/call",
        "params": {"name": "log", "arguments": all_options}
    }));
    assert!(at_limit["error"].is_null(), "{at_limit}");
    let over_limit = server.send(&json!({
        "jsonrpc": "2.0", "id": 99, "method": "tools/call",
        "params": {"name": "log", "arguments": {"refs": vec!["HEAD"; MAX_ARGUMENTS + 1]}}
    }));
    assert_eq!(over_limit["error"]["code"], -32602);
}

#[test]
fn mcp_log_refs_and_paths_schema_counts_separator_at_argument_limit() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 97, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let log_tool = tools.iter().find(|tool| tool["name"] == "log").unwrap();
    let refs_count =
        log_tool["inputSchema"]["properties"]["refs"]["maxItems"].as_u64().unwrap() as usize;
    let paths_count = MAX_ARGUMENTS - refs_count - 1;
    assert!(paths_count > 0);
    let at_limit =
        json!({"refs": vec!["HEAD"; refs_count], "paths": vec![common::TRACKED; paths_count]});
    assert!(schema_accepts(&log_tool["inputSchema"], &at_limit));
    let accepted = server.send(&json!({
        "jsonrpc": "2.0", "id": 98, "method": "tools/call",
        "params": {"name": "log", "arguments": at_limit}
    }));
    assert!(accepted["error"].is_null(), "{accepted}");
    let over_limit =
        json!({"refs": vec!["HEAD"; refs_count], "paths": vec![common::TRACKED; paths_count + 1]});
    assert!(!schema_accepts(&log_tool["inputSchema"], &over_limit));
    let rejected = server.send(&json!({
        "jsonrpc": "2.0", "id": 99, "method": "tools/call",
        "params": {"name": "log", "arguments": over_limit}
    }));
    assert_eq!(rejected["error"]["code"], -32602);
    let paths_with_option = paths_count - 1;
    let with_option = json!({
        "limit": 1,
        "refs": vec!["HEAD"; refs_count],
        "paths": vec![common::TRACKED; paths_with_option]
    });
    assert!(schema_accepts(&log_tool["inputSchema"], &with_option));
    let accepted_with_option = server.send(&json!({
        "jsonrpc": "2.0", "id": 100, "method": "tools/call",
        "params": {"name": "log", "arguments": with_option}
    }));
    assert!(accepted_with_option["error"].is_null(), "{accepted_with_option}");
    let over_with_option = json!({
        "limit": 1,
        "refs": vec!["HEAD"; refs_count],
        "paths": vec![common::TRACKED; paths_count]
    });
    assert!(!schema_accepts(&log_tool["inputSchema"], &over_with_option));
    let rejected_with_option = server.send(&json!({
        "jsonrpc": "2.0", "id": 101, "method": "tools/call",
        "params": {"name": "log", "arguments": over_with_option}
    }));
    assert_eq!(rejected_with_option["error"]["code"], -32602);
}

#[test]
fn mcp_log_refs_and_paths_schema_counts_only_emitted_options() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 102, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let log_tool = tools.iter().find(|tool| tool["name"] == "log").unwrap();
    let refs_count =
        log_tool["inputSchema"]["properties"]["refs"]["maxItems"].as_u64().unwrap() as usize;
    let paths_count = MAX_ARGUMENTS - refs_count - 1;
    assert!(paths_count > 0);

    for (offset, expected) in [(0, true), (1, false)] {
        let arguments = json!({
            "refs": vec!["HEAD"; refs_count],
            "paths": vec![common::TRACKED; paths_count + offset],
            "graph": false,
            "oneline": false
        });
        assert_eq!(schema_accepts(&log_tool["inputSchema"], &arguments), expected);
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 103 + offset, "method": "tools/call",
            "params": {"name": "log", "arguments": arguments}
        }));
        assert_eq!(response["error"].is_null(), expected, "{response}");
    }
}

#[test]
fn last_positional_array_limits_include_separator_and_other_options() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 97, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let tool = tools.iter().find(|tool| tool["name"] == "lease.take").unwrap();
    let limit = MAX_ARGUMENTS - 3;
    assert_eq!(tool["inputSchema"]["properties"]["command"]["maxItems"], limit);
    let mut arguments = json!({"owner": "agent", "task": "task", "command": vec!["HEAD"; limit]});
    assert!(schema_accepts(&tool["inputSchema"], &arguments));
    arguments["command"] = json!(vec!["HEAD"; limit + 1]);
    assert!(!schema_accepts(&tool["inputSchema"], &arguments));
}

#[test]
fn worktree_remove_force_count_is_bounded_by_the_cli_limit() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 102, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let remove = tools.iter().find(|tool| tool["name"] == "worktree.remove").unwrap();
    assert_eq!(remove["inputSchema"]["properties"]["force"]["type"], "integer");
    assert_eq!(remove["inputSchema"]["properties"]["force"]["minimum"], 0);
    assert_eq!(remove["inputSchema"]["properties"]["force"]["maximum"], 2);
    for force in [0, 1, 2] {
        let arguments = json!({"path": "missing", "force": force});
        assert!(schema_accepts(&remove["inputSchema"], &arguments));
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 104, "method": "tools/call",
            "params": {"name": "worktree.remove", "arguments": arguments}
        }));
        assert!(response["error"].is_null(), "{response}");
    }
    for force in [json!(-1), json!(3), json!(MAX_ARGUMENTS), json!(true)] {
        assert!(!schema_accepts(
            &remove["inputSchema"],
            &json!({"path": "missing", "force": force})
        ));
        let invalid = server.send(&json!({
            "jsonrpc": "2.0", "id": 103, "method": "tools/call",
            "params": {"name": "worktree.remove", "arguments": {"path": "missing", "force": force}}
        }));
        assert_eq!(invalid["error"]["code"], -32602, "{invalid}");
        assert_eq!(
            invalid["error"]["message"],
            "validation rejected input: invalid tool parameters"
        );
    }
}

#[test]
fn worktree_remove_double_force_removes_a_locked_worktree() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "mcp-locked"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_owned();
    let (exit, locked) = json_in(&fixture.path, ["worktree", "lock", &path, "--reason", "keep"]);
    assert_eq!(exit, 0, "{locked}");
    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 105, "method": "tools/call",
        "params": {"name": "worktree.remove", "arguments": {"path": path, "force": 2}}
    }));
    assert!(response["error"].is_null(), "{response}");
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert!(!std::path::Path::new(&path).exists());
}

#[test]
fn worktree_prune_mcp_reports_recovery_fields_in_structured_json() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 106, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let prune = tools.iter().find(|tool| tool["name"] == "worktree.prune").unwrap();
    assert!(schema_accepts(&prune["inputSchema"], &json!({})));

    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 107, "method": "tools/call",
        "params": {"name": "worktree.prune", "arguments": {}}
    }));

    assert!(response["error"].is_null(), "{response}");
    let data = &response["result"]["structuredContent"]["result"]["data"];
    assert_eq!(data["recoveredStagedPaths"], json!([]));
    assert_eq!(data["unrecoveredStagedPaths"], json!([]));
}

#[test]
fn optional_empty_ref_array_matches_clap_and_mcp_dispatch() {
    let fixture = common::repository();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let mut parent = fixture.repo.find_commit(fixture.head).unwrap();
    for index in 0..MCP_LOG_PAGE_LIMIT {
        std::fs::write(fixture.path.join(common::TRACKED), format!("commit {index}\n")).unwrap();
        let mut repository_index = fixture.repo.index().unwrap();
        repository_index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
        repository_index.write().unwrap();
        let tree_id = repository_index.write_tree().unwrap();
        let tree = fixture.repo.find_tree(tree_id).unwrap();
        let commit_id = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &[&parent],
            )
            .unwrap();
        drop(tree);
        parent = fixture.repo.find_commit(commit_id).unwrap();
    }
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 100, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let log = tools.iter().find(|tool| tool["name"] == "log").unwrap();
    let arguments = json!({"refs": []});
    assert!(
        Cli::command()
            .find_subcommand("log")
            .unwrap()
            .clone()
            .try_get_matches_from(["log"])
            .is_ok()
    );
    assert!(schema_accepts(&log["inputSchema"], &arguments));
    let actual = server.send(&json!({
        "jsonrpc": "2.0", "id": 101, "method": "tools/call",
        "params": {"name": "log", "arguments": arguments}
    }));
    let data = &actual["result"]["structuredContent"]["result"]["data"];
    assert_eq!(data["nodes"].as_array().unwrap().len(), MCP_LOG_PAGE_LIMIT as usize);
    assert_eq!(data["hasMore"], true);
    assert!(!data["nextCursor"].is_null());
    let explicit_over_limit = server.send(&json!({
        "jsonrpc": "2.0", "id": 102, "method": "tools/call",
        "params": {"name": "log", "arguments": {"limit": MCP_LOG_PAGE_LIMIT + 1}}
    }));
    let explicit_data = &explicit_over_limit["result"]["structuredContent"]["result"]["data"];
    assert_eq!(explicit_data["nodes"].as_array().unwrap().len(), MCP_LOG_PAGE_LIMIT as usize);
    assert_eq!(explicit_data["hasMore"], true);
    assert!(!explicit_data["nextCursor"].is_null());
}

#[test]
fn mcp_lease_take_caps_nested_log_to_one_page() {
    let fixture = common::repository();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let mut parent = fixture.repo.find_commit(fixture.head).unwrap();
    let commits_to_add = MCP_LOG_PAGE_LIMIT as usize + 4;
    for index in 0..commits_to_add {
        std::fs::write(fixture.path.join(common::TRACKED), format!("nested log {index}\n"))
            .unwrap();
        let mut repository_index = fixture.repo.index().unwrap();
        repository_index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
        repository_index.write().unwrap();
        let tree_id = repository_index.write_tree().unwrap();
        let tree = fixture.repo.find_tree(tree_id).unwrap();
        let commit_id = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("nested log {index}"),
                &tree,
                &[&parent],
            )
            .unwrap();
        drop(tree);
        parent = fixture.repo.find_commit(commit_id).unwrap();
    }
    let mut revwalk = fixture.repo.revwalk().unwrap();
    revwalk.push_head().unwrap();
    let available_history = revwalk.count();
    assert!(available_history > MCP_LOG_PAGE_LIMIT as usize);

    let mut server = Server::start(&fixture.path);
    let reply = take(&mut server, 109, &["log"]);
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let nodes = reply["result"]["structuredContent"]["result"]["data"]["commandReply"]
        ["result"]["data"]["nodes"]
        .as_array()
        .unwrap();
    assert!(!nodes.is_empty(), "nested log returned no commits");
    assert_eq!(nodes.len(), MCP_LOG_PAGE_LIMIT as usize);
    assert_eq!(
        reply["result"]["structuredContent"]["result"]["data"]["commandReply"]["result"]["data"]["hasMore"],
        true
    );
}

#[test]
fn initialize_and_list_match_the_clap_tree() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let initialized = server.send(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
    }));
    assert_eq!(initialized["jsonrpc"], "2.0");
    assert_eq!(initialized["id"], 1);
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(initialized["result"]["capabilities"]["tools"], json!({}));
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let actual = listed["result"]["tools"].as_array().unwrap();
    let mut tree = Vec::new();
    leaf_names(&Cli::command(), &mut Vec::new(), &mut tree);
    let exclusions = [
        "mcp",
        "agent.launch-profile.set",
        "agent.launch-profile.clear",
        "account.model.connect",
        "account.model.api-key",
        "account.model.local",
        "account.model.login",
        "agent.model.retention.set",
        "agent.model.add",
        "agent.model.remove",
        "agent.model.reorder",
        "agent.model.enable",
        "agent.model.concurrency",
        "agent.env.status",
        "agent.env.rebuild",
        "agent.env.prune",
        "agent.env.hosts",
        "agent.env.approve-hosts",
        // see NGG-1966
        "agent.lease.repair",
        "account.provider.connect",
        "account.provider.disconnect",
        "account.provider.oauth.availability",
        "account.provider.oauth.begin",
        "account.provider.oauth.verify",
        "account.provider.oauth.callback",
        "account.provider.oauth.poll",
        "account.provider.oauth.cancel",
        "account.provider.map",
        "issue.provider.list",
        "issue.provider.show",
        "issue.tracker.connect",
        "issue.tracker.disconnect",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.browse",
        "issue.provider.browse",
        "issue.comment",
        "issue.set",
        "issue.time",
        "issue.link",
        "issue.create",
        "pr.browse",
        "pr.start",
        "pr.create",
        "pr.merge",
        "pr.enable-auto-merge",
        "pr.disable-auto-merge",
        "pr.enqueue",
        "pr.dequeue",
        "pr.close",
        "pr.reopen",
        "pr.ready",
        "pr.rerun-checks",
        "pr.rerun-job",
        "pr.request-reviewers",
        "pr.remove-reviewers",
        "pr.labels",
        "pr.checkout",
        "pr.cache.pin",
        "pr.cache.unpin",
        "pr.cache.evict",
        "pr.cache.sync",
        "pr.outbox-flush",
        "pr.outbox-retry",
        "pr.outbox-discard",
        "pr.outbox-resolve",
        "pr.defer",
        "pr.undefer",
        "pr.thread-open",
        "pr.thread-post-back",
        "device.changes",
        "device.revert",
        "device.trust",
        "device.untrust",
        "team-document.create",
        "team-document.sync",
        "team-document.sync-peer",
        "team-document.serve",
        "feedback.submit",
        "store.compact",
        "store.export",
        "store.import",
        "agent.bus.mode",
        "agent.bus.release",
        "agent.bus.bridge",
        "agent.tool.grant-approve",
        "agent.tool.server",
        "agent.tool.scope",
        "agent.conflict.discard",
        "agent.conflict.dispatch",
        "agent.conflict.accept",
        "repo.open",
        "repo.store",
        "repo.grant.list",
        "repo.grant.revoke",
        "repo.settings.show",
        "repo.settings.set",
        "repo.path.canonicalize",
        "repo.path.probe",
        "remote-host.connect",
        "remote-host.reopen",
        "remote.worker.launch",
        "remote.worker.logs",
        "clone.local",
        "clone.remote",
        "clone.progress",
        "clone.cancel",
        "init",
        "forge.repos",
        "remote-host.consent.grant",
        "remote-host.consent.revoke",
        "review.submit",
        "review.provider.submit",
        "review.provider.reply",
        "review.provider.resolve",
        "review.provider.unresolve",
        "review.provider.edit",
        "review.provider.delete",
        "review.provider.react",
        "review.provider.minimize",
        "review.provider.pending-start",
        "review.provider.pending-submit",
        "review.provider.dismiss",
        "review.provider.thread",
        "review.provider.conversation",
        "review.analysis.start",
        "preview.compare",
        "preview.config.approve",
        "preview.config.authorize",
        "multiplan.open-pr",
    ];
    assert!(tree.len() > exclusions.len(), "clap tree unexpectedly has no eligible tools");
    for excluded in exclusions {
        assert!(tree.iter().any(|name| name == excluded), "missing exclusion {excluded}");
    }
    let expected: Vec<_> =
        tree.iter().filter(|name| !exclusions.contains(&name.as_str())).collect();
    assert_eq!(
        actual.len(),
        expected.len(),
        "expected {} tools, got {}",
        expected.len(),
        actual.len()
    );
    for name in expected {
        assert!(actual.iter().any(|tool| tool["name"] == name.as_str()), "missing tool {name}");
    }
    let list_sync = actual.iter().find(|tool| tool["name"] == "pr.sync").unwrap();
    assert!(list_sync["inputSchema"]["properties"]["number"].is_null());
    for advertised in [
        "repo.identity",
        "repo.state",
        "graph",
        "graph.index-status",
        "graph.range",
        "graph.date-map",
        "graph.date-selection",
        "graph.heat-range",
        "job.progress",
        "job.cancel",
        "agent.lease.list",
        "agent.lease.break",
        "remote-host.hosts",
        "remote-host.directory",
        "remote-host.specs",
        "remote.worker.list-profiles",
    ] {
        assert!(actual.iter().any(|tool| tool["name"] == advertised), "{advertised}");
    }
    let profiles =
        actual.iter().find(|tool| tool["name"] == "remote.worker.list-profiles").unwrap();
    assert!(profiles["inputSchema"]["required"].as_array().unwrap().contains(&json!("intent")));
    assert!(profiles["inputSchema"]["properties"]["profile_id"].is_null());
    assert!(profiles["inputSchema"]["properties"]["input"].is_null());
    for omitted in [
        "repo.grant.revoke",
        "repo.settings.show",
        "repo.settings.set",
        "remote-host.connect",
        "remote-host.reopen",
        "remote.worker.launch",
        "remote.worker.logs",
        "clone.local",
        "clone.remote",
        "clone.cancel",
        "init",
        "forge.repos",
        "remote-host.consent.grant",
        "remote-host.consent.revoke",
    ] {
        assert!(!actual.iter().any(|tool| tool["name"] == omitted), "{omitted}");
    }
    assert!(actual.iter().all(|tool| tool["inputSchema"]["additionalProperties"] == false));
    assert!(actual.iter().all(|tool| tool["inputSchema"]["properties"]["argv"].is_null()));
    let status = actual.iter().find(|tool| tool["name"] == "status").unwrap();
    assert_eq!(status["inputSchema"]["properties"].as_object().unwrap().len(), 1);
    assert_eq!(status["inputSchema"]["properties"]["short"]["type"], "boolean");
    let fetch = actual.iter().find(|tool| tool["name"] == "fetch").unwrap();
    assert_eq!(fetch["inputSchema"]["properties"]["remote_name"]["type"], "string");
    assert_eq!(fetch["inputSchema"]["properties"]["prune"]["type"], "boolean");
    assert_eq!(fetch["inputSchema"]["required"], json!([]));
    let pull = actual.iter().find(|tool| tool["name"] == "pull").unwrap();
    assert_eq!(
        pull["inputSchema"]["properties"]["policy"]["enum"],
        json!(["fast-forward-only", "merge", "rebase"])
    );
    let lease = actual.iter().find(|tool| tool["name"] == "lease.take").unwrap();
    assert_eq!(lease["inputSchema"]["properties"]["command"]["type"], "array");
    let log = actual.iter().find(|tool| tool["name"] == "log").unwrap();
    assert_eq!(log["inputSchema"]["properties"]["limit"]["type"], "integer");
    assert_eq!(log["inputSchema"]["properties"]["refs"]["type"], "array");
}

#[test]
fn repository_path_tools_require_explicit_mcp_permission() {
    let fixture = common::repository();
    let outside = tempfile::tempdir().expect("outside repository");
    let path = outside.path().to_str().expect("outside path");
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tool list");
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    for (id, name) in [(2, "repo.path.canonicalize"), (3, "repo.path.probe")] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
        let refused = call_tool(&mut server, id, name, json!({"path": path}));
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
}

#[test]
fn repository_path_tools_are_advertised_with_permission_and_dispatch_without_a_store() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("uncreated-path-tool-data");
    let path = fixture.path.to_str().expect("repository path");
    let missing = fixture.temp.path().join("missing");
    let missing = missing.to_str().expect("missing path");
    let mut server = Server::start_with_path_inspection(&fixture.path, &data);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tool list");
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    for name in ["repo.path.canonicalize", "repo.path.probe"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).expect("path tool");
        assert!(schema_accepts(&tool["inputSchema"], &json!({"path": path})), "{name}");
    }

    let canonical = call_tool(&mut server, 2, "repo.path.canonicalize", json!({"path": path}));
    assert_eq!(canonical["result"]["isError"], false, "{canonical}");
    assert_eq!(canonical["result"]["structuredContent"]["result"], path);
    let absent = call_tool(&mut server, 3, "repo.path.probe", json!({"path": missing}));
    assert_eq!(absent["result"]["isError"], false, "{absent}");
    assert_eq!(absent["result"]["structuredContent"]["result"], false);
    let refused = call_tool(&mut server, 4, "repo.path.canonicalize", json!({"path": missing}));
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(refused["result"]["structuredContent"]["code"], "repo");
    assert!(!data.exists(), "path tools created application data");
}

#[test]
fn remote_mcp_hides_repository_path_tools_even_with_path_inspection_permission() {
    let runtime = tempfile::tempdir().expect("runtime");
    let path = runtime.path().to_str().expect("runtime path");
    let mut server =
        Server::start_remote_with_path_inspection(runtime.path(), "admitted-repository", true);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tool list");
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    for (id, name) in [(2, "repo.path.canonicalize"), (3, "repo.path.probe")] {
        assert!(!tools.iter().any(|tool| tool["name"] == name), "advertised {name}");
        let refused = call_tool(&mut server, id, name, json!({"path": path}));
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
}

#[test]
fn agent_interaction_tools_advertise_only_approved_operations() {
    const EXPECTED_AGENT_TOOLS: usize = 37;
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 120, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let names: BTreeSet<_> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    let actual_agent_tools = names.iter().filter(|name| name.starts_with("agent.")).count();
    assert_eq!(actual_agent_tools, EXPECTED_AGENT_TOOLS);
    for name in [
        "agent.lease.list",
        "agent.lease.break",
        "agent.run.start",
        "agent.run.show",
        "agent.run.output",
        "agent.run.detail",
        "agent.run.list",
        "agent.run.stats",
        "agent.stats",
        "agent.run.replay",
        "agent.run.artifact",
        "agent.run.author",
        "agent.run.publish",
        "agent.run.session",
        "agent.run.owners",
        "agent.run.owner-field",
        "agent.run.cancel",
        "agent.run.pause",
        "agent.run.resume",
        "agent.model.snapshot",
        "agent.model.pool",
        "agent.model.retention.show",
        "agent.bus.inbox",
        "agent.bus.read",
        "agent.bus.send",
        "agent.bus.ack",
        "agent.bus.mailboxes",
        "agent.bus.mailbox-mode",
        "agent.bus.held",
        "agent.bus.release-run",
        "agent.tool.status",
        "agent.tool.calls",
        "agent.tool.grant-preview",
        "agent.conflict.available",
        "agent.conflict.bundle",
        "agent.conflict.proposal",
        "agent.conflict.draft",
    ] {
        assert!(names.contains(name), "missing tool {name}");
    }
    let owner_field = tools.iter().find(|tool| tool["name"] == "agent.run.owner-field").unwrap();
    assert_eq!(
        owner_field["inputSchema"]["properties"]["field"]["enum"],
        json!([
            "path",
            "branch-name",
            "head-oid",
            "lock-reason",
            "owner-repository-id",
            "owner-worktree-path"
        ])
    );
    assert_eq!(owner_field["inputSchema"]["properties"]["offset"]["type"], "integer");
    for name in [
        "agent.launch-profile.set",
        "agent.launch-profile.clear",
        "agent.env.status",
        "agent.env.rebuild",
        "agent.env.prune",
        "agent.env.hosts",
        "agent.env.approve-hosts",
        // see NGG-1966
        "agent.lease.repair",
        "agent.model.retention.set",
        "agent.model.add",
        "agent.model.remove",
        "agent.model.reorder",
        "agent.model.enable",
        "agent.model.concurrency",
        "agent.bus.mode",
        "agent.bus.release",
        "agent.bus.bridge",
        "agent.tool.grant-approve",
        "agent.tool.server",
        "agent.tool.scope",
        "agent.conflict.discard",
        "agent.conflict.dispatch",
        "agent.conflict.accept",
    ] {
        assert!(!names.contains(name), "restricted tool advertised as {name}");
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 121, "method": "tools/call",
            "params": {"name": name, "arguments": {}}
        }));
        assert_eq!(response["error"]["code"], -32602, "{name}: {response}");
    }
}

#[test]
fn conflict_mutation_tools_require_explicit_mcp_operator_authorization() {
    const AUTHORIZED_TOOLS: [&str; 2] = ["agent.conflict.dispatch", "agent.conflict.accept"];
    let fixture = common::repository();
    let mut server = Server::start_with_conflict_authorization(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 122, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let names: BTreeSet<_> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    for name in AUTHORIZED_TOOLS {
        assert!(names.contains(name), "authorized tool missing: {name}");
    }
    for name in [
        "agent.tool.grant-approve",
        "agent.tool.scope",
        "agent.tool.server",
        "agent.model.retention.set",
    ] {
        assert!(!names.contains(name), "privileged tooling mutation advertised: {name}");
    }
}

#[test]
fn retention_set_mcp_requires_operator_authorization_and_preserves_settings_on_refusal() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("retention-mcp-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let original = store.load_pool_history_retention_outcome().unwrap();
    let changed = shared_types::agent_history::PoolHistoryRetentionSettings {
        max_terminal_runs: original.settings.max_terminal_runs - 1,
        ..original.settings
    };
    let settings = serde_json::to_string(&changed).unwrap();
    let mut server = Server::start_with_data_dir(&fixture.path, &root);
    let refused =
        call_tool(&mut server, 1220, "agent.model.retention.set", json!({"settings": settings}));
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    assert_eq!(store.load_pool_history_retention_outcome().unwrap(), original);
    drop(server);

    let mut authorized = Server::start_with_retention_authorization(&fixture.path, &root);
    let listed = authorized.send(&json!({"jsonrpc": "2.0", "id": 1221, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let retention_set =
        tools.iter().find(|tool| tool["name"] == "agent.model.retention.set").unwrap();
    assert_eq!(retention_set["inputSchema"]["required"], json!(["settings"]));
    assert_eq!(retention_set["inputSchema"]["properties"]["settings"]["type"], "string");
    let applied = call_tool(
        &mut authorized,
        1222,
        "agent.model.retention.set",
        json!({"settings": settings}),
    );
    assert_eq!(applied["result"]["isError"], false, "{applied}");
    assert_eq!(store.load_pool_history_retention_outcome().unwrap().settings, changed);
}

#[test]
fn mcp_host_can_select_conflict_authorization_and_network_access_together() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("mcp-combined-host-options");
    let mut server = Server::start_with_options_and_network(
        &fixture.path,
        None,
        Some(&data),
        true,
        false,
        false,
    );
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 122, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    for name in ["agent.conflict.dispatch", "agent.conflict.accept", "dependency.corpus.sync"] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
}

#[test]
fn authorized_conflict_dispatch_reaches_persistent_run_services() {
    let fixture = common::repository();
    let mut server =
        Server::start_authorized_in(&fixture.path, Some(&fixture.temp.path().join("app-data")));
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 123, "method": "tools/call",
        "params": {
            "name": "agent.conflict.dispatch",
            "arguments": {
                "operation_id": "missing-operation",
                "branch_name": "missing-branch",
                "account_id": "missing-account",
                "model_id": "missing-model"
            }
        }
    }));
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_failure(&response["result"]["structuredContent"], "conflict_agent_refused", "refused");
    let available = server.send(&json!({
        "jsonrpc": "2.0", "id": 124, "method": "tools/call",
        "params": {"name": "agent.conflict.available", "arguments": {}}
    }));
    assert_eq!(available["result"]["isError"], false, "{available}");
    assert_eq!(
        available["result"]["structuredContent"]["result"],
        json!({"status": "unavailable"}),
    );
}

#[tokio::test]
async fn conflict_host_skips_foreign_unfinished_run_without_changing_it() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let run_id = AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]);
    store.insert_agent_run(foreign_run_record(&fixture, FOREIGN_RUN_SEED)).await.unwrap();
    let mut server = Server::start_authorized_in(&fixture.path, Some(&root));
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 125, "method": "tools/call",
        "params": {"name": "agent.conflict.available", "arguments": {}}
    }));
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert_eq!(response["result"]["structuredContent"]["result"], json!({"status": "unavailable"}),);
    assert_eq!(store.get_agent_run(run_id).await.unwrap().run.state, RunState::Queued);
}

#[tokio::test]
async fn conflict_host_skips_completed_foreign_run_without_changing_it() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let mut record = foreign_run_record(&fixture, COMPLETED_FOREIGN_RUN_SEED);
    let run_id = record.run.run_id;
    store.insert_agent_run(record.clone()).await.unwrap();
    for (state, kind) in [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::Completed, RunStepKind::GuestExit),
    ] {
        let mut next = record.clone();
        next.run.state = state;
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        if state == RunState::Completed {
            next.ended_at_ms = Some(next.run.updated_at_ms);
        }
        let step = shared_types::agent_runtime::AgentRunStep {
            run_id,
            sequence: FOREIGN_FIRST_STEP_SEQUENCE + next.run.revision,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: None,
        };
        store.transition_agent_run(run_id, record.run.revision, next.clone(), step).await.unwrap();
        record = next;
    }
    let mut server = Server::start_authorized_in(&fixture.path, Some(&root));
    let available = server.send(&json!({
        "jsonrpc": "2.0", "id": 126, "method": "tools/call",
        "params": {"name": "agent.conflict.available", "arguments": {}}
    }));
    assert_eq!(available["result"]["isError"], false, "{available}");
    assert_eq!(
        available["result"]["structuredContent"]["result"],
        json!({"status": "unavailable"}),
    );
    let dispatch = server.send(&json!({
        "jsonrpc": "2.0", "id": 127, "method": "tools/call",
        "params": {
            "name": "agent.conflict.dispatch",
            "arguments": {
                "operation_id": "missing-operation",
                "branch_name": "missing-branch",
                "account_id": "missing-account",
                "model_id": "missing-model"
            }
        }
    }));
    assert_eq!(dispatch["result"]["isError"], true, "{dispatch}");
    assert_failure(&dispatch["result"]["structuredContent"], "conflict_agent_refused", "refused");
    assert_eq!(store.get_agent_run(run_id).await.unwrap(), record);
}

#[test]
fn agent_run_u64_arguments_are_advertised_and_accepted_as_integers() {
    const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
    const ARTIFACT_ID: &str = "artifact-1";
    const WIDE_NUMBER: u64 = u32::MAX as u64 + 1;

    let fixture = common::repository();
    let mut server = Server::start_with_data_dir(&fixture.path, fixture.temp.path());
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let cases = [
        (
            "agent.run.detail",
            "after_step_sequence",
            json!({"run_id": RUN_ID, "after_step_sequence": WIDE_NUMBER}),
        ),
        ("agent.run.replay", "since_sequence", json!({"since_sequence": WIDE_NUMBER})),
        (
            "agent.run.artifact",
            "offset",
            json!({"run_id": RUN_ID, "artifact_id": ARTIFACT_ID, "offset": WIDE_NUMBER}),
        ),
        ("agent.run.cancel", "revision", json!({"run_id": RUN_ID, "revision": WIDE_NUMBER})),
        ("agent.run.pause", "revision", json!({"run_id": RUN_ID, "revision": WIDE_NUMBER})),
        ("agent.run.resume", "revision", json!({"run_id": RUN_ID, "revision": WIDE_NUMBER})),
    ];
    for (name, field, arguments) in cases {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let schema = &tool["inputSchema"];
        assert_eq!(schema["properties"][field]["type"], "integer", "{name}.{field}");
        assert!(schema_accepts(schema, &arguments), "{name}: {arguments}");
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        assert!(response.get("error").is_none(), "{name}: {response}");
        assert!(response["result"]["structuredContent"].is_object(), "{name}: {response}");
    }
}

#[test]
fn bus_inbox_i64_cursor_is_advertised_and_accepts_recent_and_next_sequence() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let mut server = Server::start_with_data_dir(&fixture.path, &root);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let inbox = tools.iter().find(|tool| tool["name"] == "agent.bus.inbox").unwrap();
    assert_eq!(inbox["inputSchema"]["properties"]["after_seq"]["type"], "integer");
    for comment_id in ["first", "second"] {
        let bridged = Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["agent", "bus", "bridge", "review", comment_id, "--body", "comment"])
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
            .output()
            .unwrap();
        assert!(bridged.status.success(), "{}", String::from_utf8_lossy(&bridged.stderr));
    }
    let recent = server.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "agent.bus.inbox", "arguments": {"after_seq": -1, "limit": 1}}
    }));
    assert_eq!(recent["result"]["isError"], false, "{recent}");
    assert_eq!(
        recent["result"]["structuredContent"]["result"]["rows"].as_array().unwrap().len(),
        1,
    );
    let first = server.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "agent.bus.inbox", "arguments": {"after_seq": 0, "limit": 1}}
    }));
    assert_eq!(first["result"]["isError"], false, "{first}");
    let page = &first["result"]["structuredContent"]["result"];
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    let next_seq = page["nextSeq"].as_i64().unwrap();
    assert!(next_seq >= 0);
    let next = server.send(&json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {"name": "agent.bus.inbox", "arguments": {"after_seq": next_seq, "limit": 1}}
    }));
    assert_eq!(next["result"]["isError"], false, "{next}");
    assert_eq!(next["result"]["structuredContent"]["result"]["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn graph_parent_remains_an_mcp_tool_alongside_index_subcommands() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 200, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    for name in [
        "graph",
        "graph.index-status",
        "graph.index-progress",
        "graph.range",
        "graph.date-map",
        "graph.date-selection",
        "graph.heat-range",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name), "missing {name}");
    }
    let progress_tool = tools.iter().find(|tool| tool["name"] == "graph.index-progress").unwrap();
    assert_eq!(progress_tool["inputSchema"]["properties"]["snapshot"]["type"], "string");
    assert!(
        progress_tool["inputSchema"]["required"].as_array().unwrap().contains(&json!("snapshot"))
    );
    let graph = tools.iter().find(|tool| tool["name"] == "graph").unwrap();
    assert_eq!(graph["inputSchema"]["properties"]["limit"]["type"], "integer");
    let (exit, expected) = json_in(&fixture.path, ["graph", "--limit", "1"]);
    assert_eq!(exit, 0, "{expected}");
    let actual = server.send(&json!({
        "jsonrpc": "2.0", "id": 201, "method": "tools/call",
        "params": {"name": "graph", "arguments": {"limit": 1}}
    }));
    assert_eq!(actual["result"]["isError"], false, "{actual}");
    assert_eq!(actual["result"]["structuredContent"], expected);

    let (status_exit, status) = json_in(&fixture.path, ["graph", "index-status"]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().unwrap();
    let indexed = server.send(&json!({
        "jsonrpc": "2.0", "id": 202, "method": "tools/call",
        "params": {"name": "graph.index-progress", "arguments": {"snapshot": snapshot}}
    }));
    assert_eq!(indexed["result"]["isError"], true, "{indexed}");
    let reply = &indexed["result"]["structuredContent"];
    assert_failure(reply, "process_state_unavailable", "unavailable");
}

#[test]
fn mcp_initial_graph_pages_all_256_nodes_with_a_stable_digest() {
    const EXPECTED_INITIAL_GRAPH_NODES: usize = 256;

    let fixture = common::repository();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let expected_count = EXPECTED_INITIAL_GRAPH_NODES;
    assert_eq!(git_engine::INITIAL_COMMIT_GRAPH_NODES, expected_count);
    let mut parent = fixture.head;
    for index in 1..expected_count {
        let commit = fixture.repo.find_commit(parent).unwrap();
        let tree = commit.tree().unwrap();
        parent = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("graph initial {index}"),
                &tree,
                &[&commit],
            )
            .unwrap();
    }
    let (cli_exit, cli) = json_in(&fixture.path, ["graph", "initial"]);
    assert_eq!(cli_exit, 0, "{cli}");
    assert_eq!(cli["result"]["nodes"].as_array().unwrap().len(), expected_count);
    assert!(serde_json::to_vec(&cli).unwrap().len() * 2 > MCP_OUTPUT_BUDGET_BYTES);

    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 300, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let tool = tools.iter().find(|tool| tool["name"] == "graph.initial").unwrap();
    let properties = &tool["inputSchema"]["properties"];
    assert_eq!(properties["offset"]["type"], "integer");
    assert_eq!(properties["limit"]["maximum"], READ_PAGE_BYTES);
    assert_eq!(properties["contentDigest"]["minLength"], SHA256_HEX_BYTES);

    let mut contents = String::new();
    let mut offset = 0;
    let mut digest = None::<String>;
    let mut first_next = None;
    let mut page_count = 0;
    loop {
        let mut arguments = json!({"offset": offset});
        if let Some(value) = &digest {
            arguments["contentDigest"] = json!(value);
        }
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 301, "method": "tools/call",
            "params": {"name": "graph.initial", "arguments": arguments}
        }));
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
        let page = &response["result"]["structuredContent"]["result"];
        assert_eq!(page["offset"], offset);
        let page_digest = page["contentDigest"].as_str().unwrap();
        assert_eq!(page_digest.len(), SHA256_HEX_BYTES);
        if let Some(previous) = &digest {
            assert_eq!(page_digest, previous);
        }
        digest = Some(page_digest.to_owned());
        let content = page["content"].as_str().unwrap();
        assert!(!content.is_empty());
        assert!(content.len() <= READ_PAGE_BYTES);
        contents.push_str(content);
        page_count += 1;
        assert!(page_count <= expected_count);
        match page["nextOffset"].as_u64() {
            Some(next) => {
                let next = usize::try_from(next).unwrap();
                assert!(next > offset);
                if first_next.is_none() {
                    first_next = Some(next);
                }
                offset = next;
            }
            None => {
                assert_eq!(page["totalBytes"], contents.len());
                break;
            }
        }
    }
    assert!(page_count > 1);
    assert_eq!(digest.unwrap(), format!("{:x}", Sha256::digest(contents.as_bytes())));
    assert_eq!(serde_json::from_str::<Value>(&contents).unwrap(), cli["result"]);

    let next = first_next.unwrap();
    let missing_digest = server.send(&json!({
        "jsonrpc": "2.0", "id": 302, "method": "tools/call",
        "params": {"name": "graph.initial", "arguments": {"offset": next}}
    }));
    assert_eq!(missing_digest["error"]["code"], -32602);

    let commit = fixture.repo.find_commit(parent).unwrap();
    let tree = commit.tree().unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "changed graph", &tree, &[&commit])
        .unwrap();
    let stale_digest = server.send(&json!({
        "jsonrpc": "2.0", "id": 303, "method": "tools/call",
        "params": {"name": "graph.initial", "arguments": {
            "offset": next,
            "contentDigest": format!("{:x}", Sha256::digest(contents.as_bytes()))
        }}
    }));
    assert_eq!(stale_digest["result"]["isError"], true, "{stale_digest}");
    assert_failure(&stale_digest["result"]["structuredContent"], "validation", "invalid_input");
    assert!(
        stale_digest["result"]["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("changed between pages")
    );
}

#[test]
fn explicit_null_id_is_rejected_and_missing_id_remains_a_notification() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let notification = json!({"jsonrpc": "2.0", "method": "tools/list"});
    let null_id = json!({"jsonrpc": "2.0", "id": null, "method": "initialize"});
    let followup = json!({"jsonrpc": "2.0", "id": 742, "method": "tools/list"});
    for request in [&notification, &null_id, &followup] {
        writeln!(server.input, "{request}").unwrap();
    }
    server.input.flush().unwrap();

    let mut line = String::new();
    server.output.read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert!(response.as_object().unwrap().contains_key("id"), "{response}");
    assert_eq!(response["id"], Value::Null, "{response}");
    assert_eq!(response["error"]["code"], -32600, "{response}");
    assert_eq!(response["error"]["message"], "id must be a string or integer");
    assert!(response.get("result").is_none(), "{response}");

    line.clear();
    server.output.read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["id"], 742, "{response}");
    assert!(!response["result"]["tools"].as_array().unwrap().is_empty());
}

#[test]
fn null_request_id_rejects_branch_creation_before_dispatch() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": null, "method": "tools/call",
        "params": {"name": "branch.create", "arguments": {"name": "null-id-branch"}}
    }));
    assert_eq!(response["id"], Value::Null);
    assert_eq!(response["error"]["code"], -32600);
    assert_eq!(response["error"]["message"], "id must be a string or integer");
    assert!(response.get("result").is_none());
    assert!(fixture.repo.find_branch("null-id-branch", git2::BranchType::Local).is_err());
}

#[test]
fn structured_tool_arguments_dispatch_and_reject_wrong_types() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let (_, expected) = json_in(&fixture.path, ["status"]);
    let status = server.send(&json!({
        "jsonrpc": "2.0", "id": 70, "method": "tools/call",
        "params": {"name": "status", "arguments": {}}
    }));
    assert_eq!(status["result"]["structuredContent"], expected);
    let (_, expected_log) = json_in(&fixture.path, ["log", "--limit", "1", "HEAD"]);
    let log = server.send(&json!({
        "jsonrpc": "2.0", "id": 73, "method": "tools/call",
        "params": {"name": "log", "arguments": {"limit": 1, "refs": ["HEAD"]}}
    }));
    assert_eq!(log["result"]["structuredContent"], expected_log);
    let (_, expected_path_log) =
        json_in(&fixture.path, ["log", "--limit", "1", "HEAD", "--", common::TRACKED]);
    let path_log = server.send(&json!({
        "jsonrpc": "2.0", "id": 74, "method": "tools/call",
        "params": {"name": "log", "arguments": {"limit": 1, "refs": ["HEAD"], "paths": [common::TRACKED]}}
    }));
    assert_eq!(path_log["result"]["structuredContent"], expected_path_log);
    let option_ref = server.send(&json!({
        "jsonrpc": "2.0", "id": 75, "method": "tools/call",
        "params": {"name": "log", "arguments": {"limit": 1, "refs": ["--graph"], "paths": [common::TRACKED]}}
    }));
    assert_eq!(option_ref["error"]["code"], -32602);
    let invalid = server.send(&json!({
        "jsonrpc": "2.0", "id": 71, "method": "tools/call",
        "params": {"name": "fetch", "arguments": {"remote_name": 42}}
    }));
    assert_eq!(invalid["error"]["code"], -32602);
    let unknown = server.send(&json!({
        "jsonrpc": "2.0", "id": 72, "method": "tools/call",
        "params": {"name": "status", "arguments": {"argv": []}}
    }));
    assert_eq!(unknown["error"]["code"], -32602);
}

#[test]
fn status_uses_the_cli_envelope_and_invalid_frames_are_recoverable() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let (_, expected) = json_in(&fixture.path, ["status"]);
    let status = server.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "status", "arguments": {}, "_meta": {"progressToken": 3}}
    }));
    assert_eq!(status["result"]["isError"], false);
    assert_eq!(status["result"]["structuredContent"], expected);
    let text: Value =
        serde_json::from_str(status["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, expected);
    let malformed = server.send_bytes(b"{bad json");
    assert_eq!(malformed["error"]["code"], -32700);
    let unknown = server.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "does.not.exist", "arguments": {}}
    }));
    assert_eq!(unknown["error"]["code"], -32602);
    let oversized = server.send_bytes(&vec![b'x'; MAX_LINE_BYTES + 1]);
    assert_eq!(oversized["error"]["code"], -32700);
    let recovered = server.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "initialize"}));
    assert_eq!(recovered["id"], 5);
    assert_eq!(recovered["result"]["serverInfo"]["name"], "gv");
}

#[test]
fn mcp_status_refuses_large_changed_file_sets() {
    let fixture = common::repository();
    for index in 0..700 {
        let name = format!("mcp-bound-{index:04}-{}.txt", "x".repeat(180));
        std::fs::write(fixture.path.join(name), "changed\n").unwrap();
    }
    let expected_population = std::fs::read_dir(&fixture.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("mcp-bound-"))
        .count();
    assert!(expected_population >= 600);

    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 105, "method": "tools/call",
        "params": {"name": "status", "arguments": {}}
    }));
    let structured = &response["result"]["structuredContent"];
    assert_eq!(response["result"]["isError"], true);
    assert_failure(structured, "validation", "invalid_input");
    assert!(structured["message"].as_str().unwrap().contains("reply limit"));
    assert!(structured.get("result").is_none());
    assert!(
        response["result"]["content"][0]["text"].as_str().unwrap().len()
            <= MCP_OUTPUT_BUDGET_BYTES * 2 + 4096
    );
}

#[test]
fn mcp_size_refusal_fits_the_serialized_json_rpc_budget() {
    const FILE_COUNT: usize = 700;
    const FILE_NAME_PADDING: usize = 180;
    const MIN_FIXTURE_POPULATION: usize = 600;

    let fixture = common::repository();
    for index in 0..FILE_COUNT {
        let name = format!("mcp-outer-{index:04}-{}.txt", "x".repeat(FILE_NAME_PADDING));
        std::fs::write(fixture.path.join(name), "changed\n").unwrap();
    }
    let population = std::fs::read_dir(&fixture.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("mcp-outer-"))
        .count();
    assert!(population >= MIN_FIXTURE_POPULATION);

    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 1336, "method": "tools/call",
        "params": {"name": "status", "arguments": {}}
    }));
    let serialized = serde_json::to_vec(&response).unwrap();
    assert!(serialized.len() <= MCP_OUTPUT_BUDGET_BYTES, "reply length: {}", serialized.len());
    let structured = &response["result"]["structuredContent"];
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), *structured);
    assert_eq!(response["result"]["isError"], true);
    assert_failure(structured, "validation", "invalid_input");
    assert!(structured["message"].as_str().unwrap().contains("reply limit"));
    assert!(structured.get("result").is_none());
}

#[test]
fn mcp_large_file_read_and_commit_patch_return_complete_byte_pages() {
    const LINE_BYTES: usize = 100;
    const LINE_COUNT: usize = 2_000;

    let fixture = common::repository();
    let content =
        format!("one\n{}", format!("{}\n", "é".repeat(LINE_BYTES / "é".len())).repeat(LINE_COUNT));
    assert!(content.len() > MCP_OUTPUT_BUDGET_BYTES);
    std::fs::write(fixture.path.join(common::TRACKED), &content).unwrap();
    let mut server = Server::start(&fixture.path);
    let mut read_content = String::new();
    let mut offset = 0;
    let mut version = None;
    loop {
        let file = server.send(&json!({
            "jsonrpc": "2.0", "id": 1543, "method": "tools/call",
            "params": {"name": "git.file.read", "arguments": {
                "path": common::TRACKED, "offset": offset, "limit": READ_PAGE_BYTES
            }}
        }));
        assert_eq!(file["result"]["isError"], false, "{file}");
        assert!(serde_json::to_vec(&file).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
        let page = &file["result"]["structuredContent"]["result"];
        assert_eq!(page["kind"], "editable");
        assert_eq!(page["offset"], offset);
        assert_eq!(page["totalBytes"], content.len());
        assert!(page["content"].as_str().unwrap().len() <= READ_PAGE_BYTES);
        let current_version = page["version"].clone();
        if let Some(previous) = &version {
            assert_eq!(&current_version, previous);
        }
        version = Some(current_version);
        read_content.push_str(page["content"].as_str().unwrap());
        match page["nextOffset"].as_u64() {
            Some(next) => {
                assert!(next > offset);
                offset = next;
            }
            None => break,
        }
    }
    assert_eq!(read_content, content);

    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let commit = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "large file", &tree, &[&parent])
        .unwrap();
    let (_, expected_patch) =
        json_in(&fixture.path, ["git", "patch", "from-commit", &commit.to_string()]);
    let mut read_patch = String::new();
    let mut offset = 0;
    loop {
        let patch = server.send(&json!({
            "jsonrpc": "2.0", "id": 1544, "method": "tools/call",
            "params": {"name": "git.patch.from-commit", "arguments": {
                "commit_oid": commit.to_string(), "offset": offset, "limit": READ_PAGE_BYTES
            }}
        }));
        assert_eq!(patch["result"]["isError"], false, "{patch}");
        assert!(serde_json::to_vec(&patch).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
        let page = &patch["result"]["structuredContent"]["result"];
        assert_eq!(page["offset"], offset);
        assert_eq!(page["totalBytes"], expected_patch["result"].as_str().unwrap().len());
        assert!(page["content"].as_str().unwrap().len() <= READ_PAGE_BYTES);
        read_patch.push_str(page["content"].as_str().unwrap());
        match page["nextOffset"].as_u64() {
            Some(next) => {
                assert!(next > offset);
                offset = next;
            }
            None => break,
        }
    }
    assert_eq!(read_patch, expected_patch["result"].as_str().unwrap());
}

#[test]
fn mcp_read_pages_advertise_ranges_and_preserve_unavailable_files() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), "éa").unwrap();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1546, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    for name in ["git.file.read", "git.patch.from-commit", "git.rebase.parse"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let properties = &tool["inputSchema"]["properties"];
        assert_eq!(properties["offset"]["type"], "integer");
        assert_eq!(properties["limit"]["type"], "integer");
        assert_eq!(properties["limit"]["maximum"], READ_PAGE_BYTES);
        if name == "git.rebase.parse" {
            assert_eq!(properties["contentDigest"]["minLength"], SHA256_HEX_BYTES);
            assert_eq!(properties["contentDigest"]["maxLength"], SHA256_HEX_BYTES);
        }
    }
    let read = server.send(&json!({
        "jsonrpc": "2.0", "id": 1547, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {"path": common::TRACKED}}
    }));
    assert_eq!(read["result"]["isError"], false, "{read}");
    let page = &read["result"]["structuredContent"]["result"];
    assert_eq!(page["content"], "éa");
    assert_eq!(page["totalBytes"], "éa".len());
    assert_eq!(page["nextOffset"], Value::Null);
    let invalid_offset = server.send(&json!({
        "jsonrpc": "2.0", "id": 1548, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {"path": common::TRACKED, "offset": 1}}
    }));
    assert_eq!(invalid_offset["result"]["isError"], true);
    assert_failure(&invalid_offset["result"]["structuredContent"], "validation", "invalid_input");
    let single_byte = server.send(&json!({
        "jsonrpc": "2.0", "id": 1551, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {
            "path": common::TRACKED, "offset": "é".len(), "limit": 1
        }}
    }));
    assert_eq!(single_byte["result"]["isError"], false, "{single_byte}");
    assert_eq!(single_byte["result"]["structuredContent"]["result"]["content"], "a");
    let split_character = server.send(&json!({
        "jsonrpc": "2.0", "id": 1552, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {"path": common::TRACKED, "limit": 1}}
    }));
    assert_eq!(split_character["result"]["isError"], true);
    assert_failure(&split_character["result"]["structuredContent"], "validation", "invalid_input");
    let invalid_limit = server.send(&json!({
        "jsonrpc": "2.0", "id": 1549, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {
            "path": common::TRACKED, "limit": READ_PAGE_BYTES + 1
        }}
    }));
    assert_eq!(invalid_limit["error"]["code"], -32602);
    let missing = server.send(&json!({
        "jsonrpc": "2.0", "id": 1550, "method": "tools/call",
        "params": {"name": "git.file.read", "arguments": {"path": "missing.txt"}}
    }));
    assert_eq!(missing["result"]["isError"], false, "{missing}");
    assert_eq!(missing["result"]["structuredContent"]["result"]["kind"], "unavailable");
}

#[test]
fn mcp_warning_shares_the_result_reply_budget() {
    let result = json!({"detail": "x".repeat(MCP_OUTPUT_BUDGET_BYTES / 2)});
    let original_warning =
        format!("helper store failed: {}", "é\n".repeat(MCP_OUTPUT_BUDGET_BYTES));
    let mut output = Output::new("fetch", &result, String::new())
        .unwrap()
        .with_warning(Some(original_warning.clone()));

    assert!(bound_output(&mut output).unwrap());
    assert_eq!(output.result, result);
    let warning = output.warning().unwrap();
    assert!(warning.starts_with("helper store failed: "));
    assert!(warning.len() < original_warning.len());
    assert!(
        serde_json::to_string(&Reply::from_output(&output)).unwrap().len()
            <= MCP_OUTPUT_BUDGET_BYTES
    );

    let numbers = vec![json!(u64::MAX); MCP_OUTPUT_BUDGET_BYTES / u64::MAX.to_string().len()];
    let mut reply = Reply::PartialFailure {
        schema_version: gitvane_cli::reply::SCHEMA_VERSION,
        code: HOST_FAILURE_CODE.to_owned(),
        class: "unavailable",
        message: "\0".repeat(MCP_OUTPUT_BUDGET_BYTES),
        micro_vm_refusal: None,
        command: "status",
        result: Value::Array(numbers),
        warning: None,
    };

    bound_failure_reply(&mut reply).unwrap();
    let serialized = reply.to_json().unwrap();
    assert!(serialized.len() <= MCP_OUTPUT_BUDGET_BYTES, "reply length: {}", serialized.len());
    let Reply::PartialFailure { code, result, warning, .. } = reply else {
        panic!("expected a partial failure");
    };
    assert_eq!(code, HOST_FAILURE_CODE);
    let kept = result.as_array().unwrap();
    assert!(!kept.is_empty());
    assert!(kept.len() < MCP_OUTPUT_BUDGET_BYTES / u64::MAX.to_string().len());
    assert_eq!(warning.as_deref(), Some("MCP tool output was truncated to the reply limit"));
}

#[cfg(unix)]
#[test]
fn mcp_tag_delete_failure_bounds_large_hook_stderr() {
    use std::os::unix::fs::PermissionsExt;

    const TAG: &str = "bounded-failure";
    const HOOK_STDERR_BYTES: usize = MCP_OUTPUT_BUDGET_BYTES + 1;

    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight(TAG, &commit, false).unwrap();
    let hook = fixture.repo.path().join("hooks/reference-transaction");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nif [ \"$1\" = prepared ]; then\n  head -c {HOOK_STDERR_BYTES} /dev/zero | tr '\\000' x >&2\n  exit 1\nfi\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 106, "method": "tools/call",
        "params": {"name": "tag.delete", "arguments": {"name": TAG}}
    }));
    let result = &response["result"];
    let structured = &result["structuredContent"];
    assert_eq!(result["isError"], true);
    assert_failure(structured, "git_exit", "internal");
    assert!(structured["message"].as_str().unwrap().starts_with("git operation 'delete_tag'"));
    assert_eq!(structured["warning"], "MCP tool output was truncated to the reply limit");
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.len() <= MCP_OUTPUT_BUDGET_BYTES, "reply length: {}", text.len());
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), *structured);
    assert!(fixture.repo.find_reference(&format!("refs/tags/{TAG}")).is_ok());
}

#[test]
fn tool_input_validation_and_refusal_preserve_typed_codes() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let invalid = server.send(&json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {"name": "fetch", "arguments": {"remote_name": 42}}
    }));
    assert_eq!(invalid["error"]["code"], -32602);
    let unknown_field = server.send(&json!({
        "jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {"name": "status", "arguments": {"extra": true}}
    }));
    assert_eq!(unknown_field["error"]["code"], -32602);
    let too_many = server.send(&json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-655", "command": vec!["x"; MAX_ARGUMENTS + 1]
        }}
    }));
    assert_eq!(too_many["error"]["code"], -32602);
    let parsed_refusal = server.send(&json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": "pull", "arguments": {"policy": "unknown-policy"}}
    }));
    assert_eq!(parsed_refusal["result"]["isError"], true);
    assert_failure(&parsed_refusal["result"]["structuredContent"], "validation", "invalid_input");
    let other = common::repository();
    let escaped = server.send(&json!({
        "jsonrpc": "2.0", "id": 10, "method": "tools/call",
        "params": {"name": "status", "arguments": {"repo": other.path.to_str().unwrap()}}
    }));
    assert_eq!(escaped["error"]["code"], -32602);

    fixture.repo.remote("origin", fixture.path.to_str().unwrap()).unwrap();
    let held = spawn_take(&fixture.path, "marc", "ngg-503");
    let (_, expected) = json_in(&fixture.path, ["fetch", "origin"]);
    let refused = server.send(&json!({
        "jsonrpc": "2.0", "id": 8, "method": "tools/call",
        "params": {"name": "fetch", "arguments": {"remote_name": "origin"}}
    }));
    assert_eq!(refused["result"]["isError"], true);
    let envelope = &refused["result"]["structuredContent"];
    assert_eq!(envelope["code"], expected["code"]);
    assert_eq!(envelope["class"], expected["class"]);
    assert_failure(envelope, "worktree_occupied_by_agent", "busy");
    let released = close_and_wait(held);
    assert_eq!(released["result"]["data"]["state"], "released");
}

#[test]
fn merge_conflict_tool_call_reports_typed_error() {
    let fixture = common::repository();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = base.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let other_blob = fixture.repo.blob(b"other\n").unwrap();
    let mut other_builder = fixture.repo.treebuilder(Some(&tree)).unwrap();
    other_builder.insert(common::TRACKED, other_blob, 0o100644).unwrap();
    let other_tree = fixture.repo.find_tree(other_builder.write().unwrap()).unwrap();
    fixture
        .repo
        .commit(Some("refs/heads/other"), &signature, &signature, "other", &other_tree, &[&base])
        .unwrap();
    std::fs::write(fixture.path.join(common::TRACKED), "ours\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let ours_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "ours", &ours_tree, &[&base])
        .unwrap();
    fixture.repo.config().unwrap().set_str("user.name", common::AUTHOR).unwrap();
    fixture.repo.config().unwrap().set_str("user.email", common::EMAIL).unwrap();

    let mut server = Server::start(&fixture.path);
    let response = server.send(&json!({
        "jsonrpc": "2.0", "id": 12, "method": "tools/call",
        "params": {"name": "merge.start", "arguments": {"revision": "other"}}
    }));
    assert_eq!(response["result"]["isError"], true);
    assert_failure(&response["result"]["structuredContent"], "merge_conflict", "conflict");
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Merge);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.has_conflicts());
}

#[test]
fn mcp_worktree_add_refuses_a_path_outside_the_repository() {
    let fixture = common::repository();
    let outside = fixture.temp.path().join("mcp-outside");
    let mut server = Server::start(&fixture.path);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 11, "method": "tools/call",
        "params": {"name": "worktree.add", "arguments": {"path": outside.to_str().unwrap()}}
    }));
    assert_eq!(reply["result"]["isError"], true);
    assert_failure(&reply["result"]["structuredContent"], "worktree", "internal");
    assert!(!outside.exists());
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("mcp-outside").is_err());

    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 12, "method": "tools/call",
        "params": {
            "name": "worktree.add-detached",
            "arguments": {
                "path": outside.to_str().unwrap(),
                "commit_oid": fixture.head.to_string(),
                "name": "mcp-outside"
            }
        }
    }));
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "worktree", "internal");
    assert!(!outside.exists());
    assert!(repo.find_worktree("mcp-outside").is_err());
}

#[test]
fn mcp_worktree_add_detached_advertises_and_runs_the_explicit_oid_tool() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 12, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let detached: Vec<_> =
        tools.iter().filter(|tool| tool["name"] == "worktree.add-detached").collect();
    assert_eq!(detached.len(), 1);
    let required = detached[0]["inputSchema"]["required"].as_array().unwrap();
    assert_eq!(required.len(), 3);
    for field in ["path", "commit_oid", "name"] {
        assert!(required.iter().any(|entry| entry.as_str() == Some(field)));
    }

    let oid = fixture.head.to_string();
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 13, "method": "tools/call",
        "params": {
            "name": "worktree.add-detached",
            "arguments": {"path": "mcp-detached", "commit_oid": oid, "name": "mcp-detached-admin"}
        }
    }));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let content = &reply["result"]["structuredContent"];
    assert_success(content, "worktree.add-detached", "addDetachedWorktree");
    assert_eq!(
        content["result"]["data"]["worktree"]["path"],
        fixture.path.join("mcp-detached").to_str().unwrap()
    );
    let linked = git2::Repository::open(fixture.path.join("mcp-detached")).unwrap();
    assert!(linked.head_detached().unwrap());
    assert_eq!(linked.head().unwrap().target(), Some(fixture.head));
}

// NGG-598
#[test]
fn tools_list_includes_lease_take() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 20, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "expected at least 1 tool, got {}", tools.len());
    assert!(tools.iter().any(|tool| tool["name"] == "lease.take"), "{tools:?}");
}

#[test]
fn editing_tools_advertise_confirmation_and_refuse_unconfirmed_mutations() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1542, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let expected = [
        "git.file.read",
        "git.file.save",
        "git.file.apply-suggestion",
        "git.file.ignore",
        "git.file.open",
        "git.file.reveal",
        "git.patch.apply",
        "git.patch.from-commit",
        "git.diff.context",
        "git.diff.file",
        "git.diff.wip",
        "git.diff.merge-base",
        "git.hunk.discard",
        "git.history-edit.apply",
        "git.history-edit.preview",
        "git.rebase.parse",
        "git.rebase.execute",
        "git.rebase.continue-plan",
        "git.conflicts.resolve-plan",
        "branch.hygiene",
        "branch.hygiene.remove",
        "branch.hygiene.undo",
    ];
    for &name in &expected {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    let advertised = tools
        .iter()
        .filter(|tool| tool["name"].as_str().is_some_and(|name| expected.contains(&name)))
        .count();
    assert_eq!(advertised, expected.len());
    let patch = tools.iter().find(|tool| tool["name"] == "git.patch.apply").unwrap();
    assert_eq!(patch["inputSchema"]["properties"]["yes"]["type"], "boolean");
    for (name, inline) in [
        ("git.file.save", "request"),
        ("git.patch.apply", "patch"),
        ("git.rebase.parse", "plan"),
        ("git.rebase.execute", "plan"),
        ("git.conflicts.resolve-plan", "resolutions"),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert!(schema_accepts(&tool["inputSchema"], &json!({(inline): "text"})));
        assert!(schema_accepts(&tool["inputSchema"], &json!({"input_file": "/tmp/input"})));
        assert!(!schema_accepts(&tool["inputSchema"], &json!({})));
        assert!(!schema_accepts(
            &tool["inputSchema"],
            &json!({(inline): "text", "input_file": "/tmp/input"})
        ));
    }
    let conflict = tools.iter().find(|tool| tool["name"] == "git.conflicts.resolve-plan").unwrap();
    assert_eq!(
        conflict["inputSchema"]["properties"]["resolutions"]["maxLength"],
        MAX_LINE_BYTES - MCP_FRAME_OVERHEAD_BYTES
    );
    let refused = server.send(&json!({
        "jsonrpc": "2.0", "id": 1543, "method": "tools/call",
        "params": {"name": "git.patch.apply", "arguments": {"patch": "invalid"}}
    }));
    assert_eq!(refused["result"]["isError"], true);
    assert_failure(&refused["result"]["structuredContent"], "validation", "invalid_input");
}

// NGG-598
#[test]
fn mcp_lease_take_runs_the_trailing_gv_subcommand_in_process_then_releases_it() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let (_, expected) = json_in(&fixture.path, ["status"]);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 21, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-598", "command": ["status", "--json"]
        }}
    }));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let envelope = &reply["result"]["structuredContent"];
    assert_success(envelope, "lease.release", "lease");
    assert_eq!(envelope["result"]["data"]["owner"], "marc");
    assert_eq!(envelope["result"]["data"]["state"], "released");
    assert_eq!(
        envelope["result"]["data"]["commandReply"], expected,
        "trailing command reply missing from the mcp result"
    );
    let followup = server.send(&json!({"jsonrpc": "2.0", "id": 23, "method": "tools/list"}));
    assert!(
        !followup["result"]["tools"].as_array().unwrap().is_empty(),
        "json-rpc stream desynchronised after lease.take: {followup}"
    );
}

#[cfg(unix)]
#[test]
fn mcp_lease_take_rejects_nested_stdin_input_and_answers_followup() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let commands: [&[&str]; 3] = [
        &["git", "file", "save", "--input-file", "-"],
        &["git.patch.apply", "--input-file", "-", "--yes"],
        &["git", "conflicts", "resolve-plan", "--input-file", "-", "--yes"],
    ];
    let command_count = commands.len();
    for (id, command) in commands.into_iter().enumerate() {
        let reply = server.send_with_timeout(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "lease.take", "arguments": {
                "owner": "marc", "task": "ngg-1542", "command": command
            }}
        }));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
        assert!(
            reply["result"]["structuredContent"]["message"]
                .as_str()
                .unwrap()
                .contains("input_file"),
            "{reply}"
        );
        let followup = server.send_with_timeout(&json!({
            "jsonrpc": "2.0", "id": id + command_count, "method": "tools/list"
        }));
        assert!(!followup["result"]["tools"].as_array().unwrap().is_empty(), "{followup}");
    }
    assert_no_lease(&fixture.path);
}

#[test]
fn mcp_pull_refusal_and_lease_take_report_incomplete_outcomes() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let direct = server.send(&json!({
        "jsonrpc": "2.0", "id": 40, "method": "tools/call",
        "params": {"name": "pull", "arguments": {"policy": "fast-forward-only"}}
    }));
    assert_eq!(direct["result"]["isError"], true, "{direct}");
    let direct_reply = &direct["result"]["structuredContent"];
    assert_eq!(direct_reply["status"], "failure", "{direct}");
    assert_eq!(direct_reply["class"], "refused", "{direct}");
    assert_eq!(direct_reply["result"]["data"]["status"], "refused", "{direct}");

    let wrapped = take(&mut server, 41, &["pull", "--policy", "fast-forward-only"]);
    assert_eq!(wrapped["result"]["isError"], true, "{wrapped}");
    let reply = &wrapped["result"]["structuredContent"];
    assert_eq!(reply["status"], "failure", "{wrapped}");
    assert_eq!(reply["class"], "refused", "{wrapped}");
    assert_eq!(reply["command"], "lease.release", "{wrapped}");
    assert_eq!(reply["result"]["data"]["state"], "released", "{wrapped}");
    assert_eq!(reply["result"]["data"]["commandReply"], *direct_reply, "{wrapped}");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 1, "released lease history must be retained: {leases:?}");
    assert_eq!(leases[0]["state"], "released");
}

#[test]
fn mcp_lease_take_reports_a_nested_partial_push_failure() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = fixture.temp.path().join("nested-push.git");
    git2::Repository::init_bare(&bare_path).unwrap();
    fixture.repo.remote("origin", bare_path.to_str().unwrap()).unwrap();
    std::fs::write(fixture.repo.path().join("config.lock"), "locked").unwrap();

    let mut server = Server::start(&fixture.path);
    let wrapped = take(&mut server, 77, &["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(wrapped["result"]["isError"], true, "{wrapped}");
    let reply = &wrapped["result"]["structuredContent"];
    assert_eq!(reply["status"], "failure", "{wrapped}");
    assert_eq!(reply["command"], "lease.release", "{wrapped}");
    let nested = &reply["result"]["data"]["commandReply"];
    assert_eq!(nested["status"], "failure", "{wrapped}");
    assert_eq!(nested["command"], "push", "{wrapped}");
    assert_eq!(reply["code"], nested["code"], "{wrapped}");
    assert_eq!(reply["result"]["data"]["state"], "released", "{wrapped}");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(
        bare.find_reference(&format!("refs/heads/{branch}")).unwrap().target(),
        Some(fixture.head)
    );
}

// NGG-598
#[test]
fn mcp_lease_take_refuses_a_non_gv_first_word() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 24, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-598", "command": ["sh", "-c", "echo hi"]
        }}
    }));
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 0, "refused take must not have acquired a lease: {leases:?}");
}

// NGG-598
#[test]
fn mcp_lease_take_refuses_mcp_as_the_first_word() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 25, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-598", "command": ["mcp"]
        }}
    }));
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 0, "refused take must not have acquired a lease: {leases:?}");
}

// NGG-598
#[test]
fn mcp_lease_take_without_a_trailing_command_is_refused_not_hung() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 22, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-598"
        }}
    }));
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 0, "refused take must not have acquired a lease: {leases:?}");
}

fn take(server: &mut Server, id: u64, trailing: &[&str]) -> Value {
    server.send(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "marc", "task": "ngg-598", "command": trailing
        }}
    }))
}

fn assert_no_lease(repository: &std::path::Path) {
    let (list_exit, listed) = json_in(repository, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 0, "refused take must not have acquired a lease: {leases:?}");
}

// NGG-598
#[test]
fn mcp_lease_take_keeps_worktree_add_contained_in_the_repository() {
    let fixture = common::repository();
    let outside = fixture.temp.path().join("mcp-lease-outside");
    let mut server = Server::start(&fixture.path);
    let reply = take(&mut server, 30, &["worktree", "add", outside.to_str().unwrap()]);
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_failure(&reply["result"]["structuredContent"], "worktree", "internal");
    assert!(!outside.exists());
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("mcp-lease-outside").is_err());
    let dotted = take(&mut server, 31, &["worktree.add", outside.to_str().unwrap()]);
    assert_eq!(dotted["result"]["isError"], true, "{dotted}");
    assert_failure(&dotted["result"]["structuredContent"], "worktree", "internal");
    assert!(!outside.exists());
}

// NGG-598
#[test]
fn mcp_lease_take_refuses_a_client_repo_or_grant_in_the_trailing_command() {
    let fixture = common::repository();
    let other = common::repository();
    let mut server = Server::start(&fixture.path);
    let repo = take(&mut server, 32, &["status", "--repo", other.path.to_str().unwrap()]);
    assert_eq!(repo["result"]["isError"], true, "{repo}");
    assert_failure(&repo["result"]["structuredContent"], "validation", "invalid_input");
    let grant = take(&mut server, 33, &["status", "--grant", "label"]);
    assert_eq!(grant["result"]["isError"], true, "{grant}");
    assert_failure(&grant["result"]["structuredContent"], "validation", "invalid_input");
    assert_no_lease(&fixture.path);
    assert_no_lease(&other.path);
}

// NGG-598
#[test]
fn mcp_lease_take_reports_a_failed_trailing_command_as_an_error_and_releases() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let failed = take(&mut server, 34, &["show", "refs/heads/does-not-exist"]);
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    assert_eq!(failed["result"]["structuredContent"]["status"], "failure", "{failed}");
    let retried = take(&mut server, 35, &["status"]);
    assert_eq!(retried["result"]["isError"], false, "lease was not released: {retried}");
    assert_eq!(retried["result"]["structuredContent"]["result"]["data"]["state"], "released");
}

// NGG-598
#[test]
fn mcp_lease_take_refuses_a_nested_lease_take() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    for (id, trailing) in [
        (36, ["lease", "take", "--owner", "x", "--task", "y", "--", "status"].as_slice()),
        (37, ["lease.take", "--owner", "x", "--task", "y", "--", "status"].as_slice()),
    ] {
        let reply = take(&mut server, id, trailing);
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let envelope = &reply["result"]["structuredContent"];
        assert_failure(envelope, "validation", "invalid_input");
        let message = envelope["message"].as_str().unwrap();
        assert!(message.contains("must not nest"), "{message}");
    }
    assert_no_lease(&fixture.path);
}
