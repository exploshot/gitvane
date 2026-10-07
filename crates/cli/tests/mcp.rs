use crate::common;

use clap::CommandFactory;
use common::{assert_failure, assert_success, close_and_wait, json_in, spawn_take};
use gitvane_cli::{
    Cli,
    mcp::{
        MAX_ARGUMENTS, MAX_LINE_BYTES, MAX_PENDING_PREVIEW_RECEIPTS, MCP_LOG_PAGE_LIMIT,
        MCP_OUTPUT_BUDGET_BYTES, bound_failure_reply, bound_output,
    },
    reply::{Output, Reply},
};
use serde_json::{Value, json};
use shared_types::{BranchIntegrationOperation, BranchIntegrationRequest};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const OVERSIZED_FRAME_RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
const OVERSIZED_FRAME_EXIT_TIMEOUT: Duration = Duration::from_secs(2);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);
const OVERSIZED_PREVIEW_BRANCH_COUNT: usize = 180;
const OVERSIZED_PREVIEW_BRANCH_PADDING: usize = 900;
const INTEGRATION_RECEIPTS_PER_CANDIDATE: usize = 3;
const LATE_PREVIEW_TARGET: &str = "refs/heads/zz-late-target";
const PREVIEW_TARGET_LIMIT: usize = 1024;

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
    for index in 0..OVERSIZED_PREVIEW_BRANCH_COUNT {
        let reference = format!(
            "refs/heads/oversized-{index:03}-{}",
            "x".repeat(OVERSIZED_PREVIEW_BRANCH_PADDING)
        );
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

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Server {
    fn start(repository: &std::path::Path) -> Self {
        Self::start_in(repository, None)
    }

    fn start_in(repository: &std::path::Path, data_dir: Option<&std::path::Path>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command.arg("--repo").arg(repository).arg("mcp");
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
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

fn leaf_names(command: &clap::Command, path: &mut Vec<String>, names: &mut Vec<String>) {
    for child in command.get_subcommands() {
        path.push(child.get_name().to_owned());
        if child.get_subcommands().next().is_some() {
            leaf_names(child, path, names);
        } else {
            names.push(path.join("."));
        }
        path.pop();
    }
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

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cli_mcp_io"));
}

#[test]
fn mcp_closes_after_oversized_unterminated_frame() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]).unwrap();
    input.flush().unwrap();
    let output = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        let mut line = String::new();
        let read = output.read_line(&mut line);
        sender.send((read, line)).unwrap();
    });

    let response = receiver.recv_timeout(OVERSIZED_FRAME_RESPONSE_TIMEOUT);
    if response.is_err() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let (read, line) = response.expect("oversized frame should be rejected immediately");
    assert!(read.unwrap() > 0);
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["error"]["code"], -32700);
    let deadline = Instant::now() + OVERSIZED_FRAME_EXIT_TIMEOUT;
    let exit = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("oversized frame response did not close the server");
        }
        std::thread::sleep(PROCESS_POLL_INTERVAL);
    };
    assert!(exit.success());
}

fn schema_accepts(schema: &Value, input: &Value) -> bool {
    let Some(object) = input.as_object() else {
        return false;
    };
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
            let mut input = serde_json::Map::new();
            input.insert(first.clone(), sample_value(first_arg));
            input.insert(second.clone(), sample_value(second_arg));
            let input = Value::Object(input);
            let mut argv = vec![command.get_name().to_owned()];
            for arg in [first_arg, second_arg].into_iter().filter(|arg| arg.get_index().is_none()) {
                argv.extend(arg_words(arg, &input[arg.get_id().as_str()]));
            }
            for arg in [first_arg, second_arg].into_iter().filter(|arg| arg.get_index().is_some()) {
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
fn positional_array_limits_include_separator_and_other_options() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 97, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let log_options = ["limit", "cursor", "graph", "author", "since", "until", "oneline"];
    let log = Cli::command().find_subcommand("log").unwrap().clone();
    let actual_options: BTreeSet<_> = log
        .get_arguments()
        .filter(|arg| arg.get_id().as_str() != "refs")
        .map(|arg| arg.get_id().as_str())
        .collect();
    assert_eq!(actual_options, log_options.into_iter().collect());
    for (name, field, fixed_words) in
        [("log", "refs", log_options.len() + 1), ("lease.take", "command", 3)]
    {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let limit = MAX_ARGUMENTS - fixed_words;
        assert_eq!(tool["inputSchema"]["properties"][field]["maxItems"], limit);
        let mut arguments = if name == "lease.take" {
            json!({"owner": "agent", "task": "task"})
        } else {
            json!({})
        };
        arguments[field] = json!(vec!["HEAD"; limit]);
        assert!(schema_accepts(&tool["inputSchema"], &arguments), "{name} rejects limit");
        arguments[field] = json!(vec!["HEAD"; limit + 1]);
        assert!(!schema_accepts(&tool["inputSchema"], &arguments), "{name} accepts limit + 1");
    }
    let log_limit = MAX_ARGUMENTS - log_options.len() - 1;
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
    let log_tool = tools.iter().find(|tool| tool["name"] == "log").unwrap();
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
        "params": {"name": "log", "arguments": {"refs": vec!["HEAD"; MAX_ARGUMENTS]}}
    }));
    assert_eq!(over_limit["error"]["code"], -32602);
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
        "agent.model.add",
        "agent.model.remove",
        "agent.model.reorder",
        "agent.model.enable",
        "agent.model.concurrency",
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
    assert!(actual.iter().all(|tool| tool["inputSchema"]["additionalProperties"] == false));
    assert!(actual.iter().all(|tool| tool["inputSchema"]["properties"]["argv"].is_null()));
    let status = actual.iter().find(|tool| tool["name"] == "status").unwrap();
    assert_eq!(status["inputSchema"]["properties"], json!({}));
    let fetch = actual.iter().find(|tool| tool["name"] == "fetch").unwrap();
    assert_eq!(fetch["inputSchema"]["properties"]["remote_name"]["type"], "string");
    assert_eq!(fetch["inputSchema"]["properties"]["prune"]["type"], "boolean");
    assert_eq!(fetch["inputSchema"]["required"], json!(["remote_name"]));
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
fn agent_run_and_model_read_tools_are_advertised_without_account_mutations() {
    const EXPECTED_AGENT_TOOLS: usize = 15;
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 120, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty(), "tool inventory unexpectedly empty");
    let names: BTreeSet<_> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    let actual_agent_tools = names.iter().filter(|name| name.starts_with("agent.")).count();
    assert_eq!(actual_agent_tools, EXPECTED_AGENT_TOOLS);
    for name in [
        "agent.run.start",
        "agent.run.show",
        "agent.run.detail",
        "agent.run.list",
        "agent.run.replay",
        "agent.run.artifact",
        "agent.run.author",
        "agent.run.session",
        "agent.run.owners",
        "agent.run.owner-field",
        "agent.run.cancel",
        "agent.run.pause",
        "agent.run.resume",
        "agent.model.snapshot",
        "agent.model.pool",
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
        "agent.model.add",
        "agent.model.remove",
        "agent.model.reorder",
        "agent.model.enable",
        "agent.model.concurrency",
    ] {
        assert!(!names.contains(name), "account mutation advertised as {name}");
        let response = server.send(&json!({
            "jsonrpc": "2.0", "id": 121, "method": "tools/call",
            "params": {"name": name, "arguments": {}}
        }));
        assert_eq!(response["error"]["code"], -32602, "{name}: {response}");
    }
}

#[test]
fn agent_run_u64_arguments_are_advertised_and_accepted_as_integers() {
    const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
    const ARTIFACT_ID: &str = "artifact-1";
    const WIDE_NUMBER: u64 = u32::MAX as u64 + 1;

    let fixture = common::repository();
    let mut server = Server::start_in(&fixture.path, Some(fixture.temp.path()));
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
}

#[test]
fn mcp_status_reply_bounds_large_changed_file_sets() {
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
    let entries = structured["result"]["data"]["entries"].as_array().unwrap();
    assert!(entries.len() < expected_population);
    assert_eq!(structured["warning"], "MCP tool output was truncated to the reply limit");
    assert_eq!(
        response["result"]["content"][0]["text"].as_str().unwrap().len(),
        serde_json::to_string(structured).unwrap().len()
    );
    assert!(
        response["result"]["content"][0]["text"].as_str().unwrap().len()
            <= MCP_OUTPUT_BUDGET_BYTES * 2 + 4096
    );
}

#[test]
fn mcp_success_reply_fits_the_serialized_json_rpc_budget() {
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
    assert_eq!(structured["warning"], "MCP tool output was truncated to the reply limit");
    let entries = structured["result"]["data"]["entries"].as_array().unwrap();
    assert!(!entries.is_empty());
    assert!(entries.len() < population);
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
        code: "validation",
        class: "invalid_input",
        message: "\0".repeat(MCP_OUTPUT_BUDGET_BYTES),
        command: "status",
        result: Value::Array(numbers),
        warning: None,
    };

    bound_failure_reply(&mut reply).unwrap();
    let serialized = reply.to_json().unwrap();
    assert!(serialized.len() <= MCP_OUTPUT_BUDGET_BYTES, "reply length: {}", serialized.len());
    let Reply::PartialFailure { result, warning, .. } = reply else {
        panic!("expected a partial failure");
    };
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
