use crate::common;

use clap::{CommandFactory, Parser};
use common::{assert_failure, assert_success, close_and_wait, json_in, spawn_take};
use gitvane_cli::{
    Cli,
    mcp::{MAX_ARGUMENTS, MAX_LINE_BYTES, MAX_REQUEST_ID_BYTES, MCP_OUTPUT_BUDGET_BYTES},
};
use serde_json::{Value, json};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::flow::{FlowNodeType, FlowPackage};
use shared_types::release_flow::ReleaseRun;
use shared_types::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
const RENAME_REQUEST_ID: i32 = 1684;
const RENAME_ISSUE_NUMBER: u64 = 7;
const INVALID_PARAMS_CODE: i64 = -32602;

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

fn integration_repository() -> (common::Fixture, git2::Oid) {
    let fixture = common::repository();
    fixture.repo.reference("refs/heads/main", fixture.head, true, "fixture").unwrap();
    fixture.repo.set_head("refs/heads/main").unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = crate::common::signature();
    let source = fixture
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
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
fn mcp_lease_take_cannot_bypass_integration_preview_receipts() {
    let (fixture, source) = integration_repository();
    let mut server = Server::start(&fixture.path);
    let reply = call_tool(
        &mut server,
        1566,
        "lease.take",
        json!({
            "owner": "integration-test",
            "task": "proj-1544",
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

const INLINE_CONFLICT_COUNT: usize = 5;
const INLINE_CONFLICT_BYTES: usize = git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES / 4;
const _: () = assert!(
    INLINE_CONFLICT_COUNT * INLINE_CONFLICT_BYTES <= git_engine::MAX_MERGED_CONFLICT_BATCH_BYTES
);
const MCP_FRAME_OVERHEAD_BYTES: usize = 1024 * 1024;
const MERGED_CONTENT_BYTE: u8 = b'x';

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

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Server {
    fn start(repository: &std::path::Path) -> Self {
        Self::start_with_options(repository, None, false, false)
    }

    fn start_with_data_dir(repository: &std::path::Path, data_dir: &std::path::Path) -> Self {
        Self::start_with_options(repository, Some(data_dir), false, false)
    }

    fn start_with_options(
        repository: &std::path::Path,
        data_dir: Option<&std::path::Path>,
        authorize_conflict_operations: bool,
        authorize_retention_set: bool,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command.arg("--repo").arg(repository).arg("mcp");
        if authorize_conflict_operations {
            command.arg("--authorize-conflict-operations");
        }
        if authorize_retention_set {
            command.arg("--authorize-retention-set");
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
        Self::start_with_options(repository, None, true, false)
    }

    fn start_with_retention_authorization(
        repository: &std::path::Path,
        data_dir: &std::path::Path,
    ) -> Self {
        Self::start_with_options(repository, Some(data_dir), false, true)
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
        "params":{"name":"dependency.list","arguments":{"outdated":true}}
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

#[test]
fn mcp_hides_commit_suggest_from_agents() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("MCP tools");
    let commit = tools.iter().find(|tool| tool["name"] == "commit").expect("commit tool");
    let properties = &commit["inputSchema"]["properties"];
    for hidden in ["suggest", "suggest_hint", "suggest_again", "suggest_previous"] {
        assert!(properties[hidden].is_null(), "{hidden} must not be offered to agents: {commit}");
    }
    let required = commit["inputSchema"]["required"].as_array().expect("required list");
    assert!(
        required.iter().any(|name| name == "message"),
        "message must be required for agents, since --suggest is hidden: {commit}"
    );
    let rejected = server.send(&json!({
        "jsonrpc":"2.0", "id":2, "method":"tools/call",
        "params":{"name":"commit","arguments":{"suggest":true}}
    }));
    assert_eq!(rejected["error"]["code"], -32602, "{rejected}");
    assert!(
        rejected["error"]["message"]
            .as_str()
            .expect("typed rejection")
            .contains("does not offer --suggest"),
        "{rejected}"
    );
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
        "issue.tracker.projects",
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
        "ai.status",
        "ai.test",
        "ai.set",
        "ai.models",
        "ai.off",
        "ai.consent",
        "ai.forget",
        "issue.tracker.connect",
        "issue.tracker.disconnect",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.browse",
        "feedback.submit",
        "store.compact",
        "store.export",
        "store.import",
        "branch-review.thread-open",
        "branch-review.reply",
        "branch-review.verdict",
        "review.submit",
        "review.provider.submit",
        "review.provider.files",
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
        if name == "stack.adopt" {
            let schema = &tool["inputSchema"];
            assert!(!schema_accepts(schema, &json!({"branches": []})));
            assert!(schema_accepts(schema, &json!({"candidate_id": "candidate"})));
            assert!(schema_accepts(schema, &json!({"branches": ["topic"]})));
        }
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
fn initialize_and_list_match_the_clap_tree() {
    let parsed = Cli::try_parse_from([
        "gv",
        "ai",
        "set",
        "--service",
        "local",
        "--address",
        "http://localhost:11434/v1",
        "--model",
        "local",
    ])
    .expect("set");
    assert!(matches!(
        parsed.command,
        gitvane_cli::commands::Command::Ai {
            command: gitvane_cli::commands::ai::AiCommand::Set(_)
        }
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "ai",
            "set",
            "--service",
            "compatible",
            "--key",
            "never-an-argument"
        ])
        .is_err()
    );
    Cli::try_parse_from([
        "gv",
        "ai",
        "set",
        "--service",
        "account",
        "--account",
        "12345678-1234-4234-8234-123456789abc",
        "--message-model",
        "a",
        "--explain-model",
        "b",
        "--split-model",
        "c",
    ])
    .expect("per function");
    Cli::try_parse_from(["gv", "ai", "models"]).expect("models");
    let service = "https://api.example.test/v1";
    let allow = ["gv", "ai", "consent", ".", "--allow", service, "--model", "a", "--model", "b"];
    Cli::try_parse_from(allow).expect("allow");
    assert!(Cli::try_parse_from(["gv", "ai", "consent", ".", "--allow", service]).is_err());
    assert!(Cli::try_parse_from(["gv", "ai", "consent", ".", "--model", "a"]).is_err());
    Cli::try_parse_from(["gv", "ai", "consent", ".", "--decline"]).expect("decline");
    Cli::try_parse_from(["gv", "ai", "consent", "."]).expect("ask");
    assert!(Cli::try_parse_from(allow.into_iter().chain(["--decline"])).is_err());
    assert!(
        Cli::try_parse_from([
            "gv",
            "ai",
            "set",
            "--service",
            "local",
            "--address",
            "http://localhost/v1",
            "--model",
            "local",
            "--key-stdin",
        ])
        .is_err()
    );
    let data = tempfile::tempdir().expect("data");
    let (exit, reply) = common::json_command(data.path(), &["ai", "off"]);
    assert_eq!(exit, 0, "{reply}");
    let (exit, reply) = common::json_command(data.path(), &["ai", "status"]);
    assert_eq!(exit, 0, "{reply}");
    let (exit, reply) = common::json_command(data.path(), &["ai", "models"]);
    assert_ne!(exit, 0, "{reply}");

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
        "split",
        "split.create",
        "bisect.stop",
        "bisect.run",
        "undo",
        "redo",
        "explain",
        "mcp",
        "agent.stop-host",
        "agent.launch-profile.set",
        "agent.launch-profile.clear",
        "account.model.connect",
        "account.model.api-key",
        "account.model.replace-key",
        "account.model.test",
        "account.model.automatic",
        "account.model.limit",
        "account.model.login",
        "account.model.sign-out",
        "account.model.download-antigravity",
        "account.model.remove",
        "account.model.rename",
        "account.model.enable",
        "account.model.disable",
        "account.model.concurrency",
        "account.model.reorder",
        "account.model.list",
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
        "account.gitvane.connect",
        "account.gitvane.status",
        "ai.status",
        "ai.test",
        "ai.set",
        "ai.models",
        "ai.off",
        "ai.consent",
        "ai.forget",
        "account.gitvane.disconnect",
        "settings.set",
        "settings.unset",
        "issue.provider.list",
        "issue.provider.show",
        "issue.jira.transition",
        "issue.jira.comment",
        "issue.jira.link-pr",
        "issue.tracker.connect",
        "issue.tracker.add",
        "issue.tracker.update",
        "issue.tracker.forget-credentials",
        "issue.tracker.disconnect",
        "issue.tracker.bind",
        "issue.tracker.unbind",
        "issue.tracker.browse",
        "issue.provider.browse",
        "issue.provider.transition",
        "issue.provider.comment",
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
        "pr.draft",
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
        "pr.start-stack",
        "pr.undefer",
        "pr.thread-open",
        "pr.thread-post-back",
        "device.changes",
        "device.revert",
        "device.trust",
        "device.untrust",
        "companion.list",
        "companion.allow",
        "companion.deny",
        "companion.revoke",
        "companion.serve",
        "space.list",
        "space.create",
        "space.device-code",
        "space.admit",
        "space.join",
        "space.members",
        "space.remove",
        "space.recovery-code",
        "space.recover",
        "space.link",
        "space.unlink",
        "space.sync",
        "space.delete",
        "space.take-version",
        "space.drop-trust",
        "code-note.add",
        "code-note.edit",
        "code-note.remove",
        "team-document.create",
        "team-document.rebind",
        "team-document.sync",
        "team-document.sync-peer",
        "team-document.serve",
        "multiplan.presence",
        "feedback.submit",
        "store.compact",
        "store.export",
        "store.import",
        "agent.bus.mode",
        "agent.bus.release",
        "agent.bus.mailbox-mode",
        "agent.bus.release-run",
        "agent.bus.bridge",
        "agent.bus.bridge-local",
        "agent.tool.grant-approve",
        "agent.tool.waiting",
        "agent.tool.answer",
        "agent.tool.server",
        "agent.tool.scope",
        "agent.tool.approvals",
        "agent.conflict.discard",
        "agent.run.attach",
        "agent.conflict.dispatch",
        "agent.conflict.accept",
        "repo.open",
        "repo.store",
        "repo.grant.list",
        "repo.grant.revoke",
        "repo.grant.regrant",
        "repo.settings.show",
        "repo.settings.set",
        "repo.settings.unset",
        "remote.auto-fetch",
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
        "branch-review.thread-open",
        "branch-review.reply",
        "branch-review.verdict",
        "review.submit",
        "review.provider.submit",
        "review.provider.files",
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
        "review.local.merge",
        "preview.compare",
        "preview.config.approve",
        "preview.config.edit",
        "preview.config.authorize",
        "flow.approve",
        "flow.reject",
        "flow.run.approve",
        "flow.run.reject",
        "review.auto.on",
        "review.auto.off",
        "multiplan.approve",
        "multiplan.answer",
        "multiplan.reopen",
        "multiplan.read",
        "multiplan.suggestion",
        "multiplan.agent-questions",
        "multiplan.build",
        "multiplan.delete",
        "multiplan.open-pr",
        "multiplan.edit.title",
        "multiplan.edit.plan",
        "multiplan.edit.link",
        "multiplan.edit.rename",
        "multiplan.edit.remove",
        "multiplan.edit.group",
        "multiplan.edit.rename-group",
        "multiplan.edit.remove-group",
        "multiplan.edit.order",
        "multiplan.edit.unorder",
        "multiplan.edit.size",
        "multiplan.edit.estimate",
        "multiplan.edit.add-step",
        "multiplan.edit.rename-step",
        "multiplan.edit.step-done",
        "multiplan.edit.move-step",
        "multiplan.edit.remove-step",
        "multiplan.edit.undo",
        "lfs.download",
        "lfs.pull",
        "push",
        "subtree.add",
        "subtree.pull",
        "subtree.push",
        "stack.submit",
        "stack.submit-recover",
        "stack.land",
        "stack.land-recover",
        "stack.land-forget",
        "stack.bind-provider",
        "account.set-aside-sign-ins",
        "flow.run.release",
        "repo.recent.set",
        "repo.recent.remove",
        "repo.recent.relocate",
        "repo.recent.pin",
        "repo.recent.unpin",
        "ci.start",
        "ci.cancel",
        "ci.rerun",
        "submodule.add",
        "submodule.set-url",
        "stash.unmark",
        "config.get",
        "config.set",
        "config.unset",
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
    let delete = actual.iter().find(|tool| tool["name"] == "branch.delete").unwrap();
    assert!(delete["inputSchema"]["properties"]["on_remote"].is_null());
    for (id, command) in [
        (3, json!(["branch", "delete", "--on-remote", "origin", "topic"])),
        (4, json!(["flow", "run", "approve", "execution", "--revision", "1"])),
        (5, json!(["agent", "tool", "answer", "0123456789abcdef", "approve"])),
    ] {
        let refused = server.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "lease.take", "arguments": {
                "owner": "ada", "task": "proj-3710", "command": command
            }}
        }));
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_failure(&refused["result"]["structuredContent"], "validation", "invalid_input");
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
        "agent.tool.approvals",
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
fn an_mcp_client_cannot_start_a_run_with_an_account_paid_by_key() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("key-account-mcp-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let account = AccountId::try_from("00000000-0000-0000-0000-000000000001".to_owned()).unwrap();
    let (_, revision) = store.load_configured_account_registry_revision().unwrap();
    store
        .mutate_configured_account_registry(
            revision,
            store::AccountRegistryMutation::Add(AccountProfile {
                id: account.clone(),
                tool: AccountToolKind::ClaudeCode,
                label: "Paid".to_owned(),
                credential: AccountCredentialReference::ApiKey {
                    handle: "keychain:mcp-test".to_owned(),
                },
                enabled: true,
                concurrency_cap: 1,
                key_account_use: KeyAccountUse::WhenNeeded,
                run_limit: None,
                created_at_unix_seconds: 1,
                updated_at_unix_seconds: 1,
            }),
        )
        .unwrap();
    let input = AgentRunInput::new(BoundedText::new("Review".to_owned()).unwrap(), Vec::new())
        .unwrap()
        .with_account_pin(account);
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([1; 16]),
        fixture.path.to_str().unwrap().to_owned(),
        RunKind::Reviewer,
        "task".to_owned(),
        IsolationClass::MicroVm,
        input,
    )
    .unwrap();
    let mut server = Server::start_with_data_dir(&fixture.path, &root);
    let refused = call_tool(
        &mut server,
        4357,
        "agent.run.start",
        json!({"request": serde_json::to_string(&request).unwrap()}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(refused["result"]["structuredContent"]["code"], "model_key_refused", "{refused}");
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
            "owner": "ada", "task": "proj-655", "command": vec!["x"; MAX_ARGUMENTS + 1]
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
    let held = spawn_take(&fixture.path, "ada", "proj-503");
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
    let signature = crate::common::signature();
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
    test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);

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
fn editing_tools_advertise_confirmation_and_refuse_unconfirmed_mutations() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 1542, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let expected = [
        "bisect.start",
        "bisect.good",
        "bisect.bad",
        "bisect.skip",
        "bisect.next",
        "git.file.read",
        "git.file.save",
        "git.file.apply-suggestion",
        "git.file.ignore",
        "git.file.open",
        "git.file.reveal",
        "git.file.revert",
        "git.patch.apply",
        "git.patch.from-commit",
        "git.diff.context",
        "git.diff.file",
        "git.diff.wip",
        "git.diff.merge-base",
        "git.hunk.discard",
        "git.hunk.revert",
        "git.history-edit.apply",
        "git.history-edit.preview",
        "git.rebase.parse",
        "git.rebase.execute",
        "git.rebase.continue-plan",
        "git.conflicts.resolve-plan",
        "branch.hygiene",
        "branch.hygiene.remove",
    ];
    assert!(tools.len() >= expected.len());
    assert!(tools.iter().all(|tool| tool["name"] != "branch.hygiene.undo"));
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
    for (offset, name) in
        ["bisect.start", "bisect.good", "bisect.bad", "bisect.skip", "bisect.next"]
            .into_iter()
            .enumerate()
    {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["properties"]["yes"]["type"], "boolean");
        let arguments = if name == "bisect.start" {
            json!({"good": fixture.head.to_string(), "bad": fixture.head.to_string()})
        } else {
            json!({})
        };
        let refused = call_tool(&mut server, 1544 + offset as i32, name, arguments);
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_failure(&refused["result"]["structuredContent"], "validation", "invalid_input");
        assert!(
            refused["result"]["structuredContent"]["message"].as_str().unwrap().contains("--yes")
        );
    }
    assert!(tools.iter().all(|tool| tool["name"] != "bisect.stop"));
    let refused = call_tool(&mut server, 1549, "bisect.stop", json!({"yes": true}));
    assert_eq!(refused["error"]["code"], INVALID_PARAMS_CODE, "{refused}");
    assert!(tools.iter().all(|tool| tool["name"] != "bisect.run"));
    let refused = call_tool(
        &mut server,
        1550,
        "bisect.run",
        json!({"timeout_secs": 60, "yes": true, "command": ["true"]}),
    );
    assert_eq!(refused["error"]["code"], INVALID_PARAMS_CODE, "{refused}");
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

#[test]
fn mcp_lease_take_runs_the_trailing_gv_subcommand_in_process_then_releases_it() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let (_, expected) = json_in(&fixture.path, ["status"]);
    let reply = server.send(&json!({
        "jsonrpc": "2.0", "id": 21, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "ada", "task": "proj-598", "command": ["status", "--json"]
        }}
    }));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let envelope = &reply["result"]["structuredContent"];
    assert_success(envelope, "lease.release", "lease");
    assert_eq!(envelope["result"]["data"]["owner"], "ada");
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
fn mcp_lease_take_refuses_a_disallowed_first_word() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    for (id, command, case) in [
        (24, json!(["sh", "-c", "echo hi"]), "non-gv first word"),
        (25, json!(["mcp"]), "mcp as the first word"),
    ] {
        let reply = server.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "lease.take", "arguments": {
                "owner": "ada", "task": "proj-598", "command": command
            }}
        }));
        assert_eq!(reply["result"]["isError"], true, "{case}: {reply}");
        assert_failure(&reply["result"]["structuredContent"], "validation", "invalid_input");
    }
    assert_no_lease(&fixture.path);
}

fn take(server: &mut Server, id: u64, trailing: &[&str]) -> Value {
    server.send(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "lease.take", "arguments": {
            "owner": "ada", "task": "proj-598", "command": trailing
        }}
    }))
}

fn assert_no_lease(repository: &std::path::Path) {
    let (list_exit, listed) = json_in(repository, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    let leases = listed["result"]["data"].as_array().unwrap();
    assert_eq!(leases.len(), 0, "refused take must not have acquired a lease: {leases:?}");
}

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

#[tokio::test]
async fn mcp_refuses_to_start_or_resume_a_flow_that_runs_antigravity() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("antigravity-flow-data");
    let sql = store::open_app_sql_store(&root).expect("flow store");
    let mut definition = workspace_runtime::flows::built_in_definition();
    definition.id = "antigravity-flow".to_owned();
    let node = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("agent step");
    node.settings.provider = Some(workspace_runtime::flows::FLOW_AGENT_ANTIGRAVITY.to_owned());
    sql.create_flow(definition.clone()).await.expect("flow");
    workspace_runtime::flow_library::save_version(&sql, definition.id.clone())
        .await
        .expect("version");
    let execution_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let package = FlowPackage {
        repository_path: fixture.path.to_str().expect("repository path").to_owned(),
        title: "Antigravity".to_owned(),
        brief: "Review the package".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement task".to_owned()]),
        multiplan_approval: None,
    };
    let execution = workspace_runtime::flow_execution::start(
        execution_id.clone(),
        1,
        definition.clone(),
        package.clone(),
        1,
    )
    .expect("execution");
    sql.admit_flow_execution(execution, false, |_| Ok(())).await.expect("saved execution");
    sql.close().await.expect("closed store");
    drop(sql);
    let mut server = Server::start_with_data_dir(&fixture.path, &root);
    let package = serde_json::to_string(&package).expect("package");
    let start = json!({"id": definition.id, "version": 1, "package": package});
    let resume = json!({"id": execution_id, "revision": 0});
    for (id, name, arguments) in [
        (4350, "flow.start", start.clone()),
        (4351, "flow.run.start", start),
        (4352, "flow.run.resume", resume),
    ] {
        let reply = call_tool(&mut server, id, name, arguments);
        let envelope = &reply["result"]["structuredContent"];
        assert_failure(envelope, "validation", "invalid_input");
        let message = envelope["message"].as_str().expect("message");
        assert!(message.contains("cannot choose Antigravity"), "{name}: {reply}");
    }
}

#[tokio::test]
async fn mcp_refuses_every_drive_of_a_release() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("release-flow-data");
    let sql = store::open_app_sql_store(&root).expect("flow store");
    let mut definition = workspace_runtime::flows::release_definition();
    definition.id = "refused-release".to_owned();
    let execution_id =
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let package = FlowPackage {
        repository_path: fixture.path.to_str().expect("repository path").to_owned(),
        title: "Release".to_owned(),
        brief: "Release".to_owned(),
        target_branch: "main".to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    sql.create_flow(definition.clone()).await.expect("flow");
    workspace_runtime::flow_library::save_version(&sql, definition.id.clone())
        .await
        .expect("version");
    let run = ReleaseRun { tag_name: None, approvals: Vec::new(), results: Vec::new() };
    let execution = workspace_runtime::flow_execution::start_release(
        execution_id.clone(),
        1,
        definition,
        package,
        run,
        1,
    )
    .expect("execution");
    sql.admit_flow_execution(execution, false, |_| Ok(())).await.expect("saved execution");
    sql.close().await.expect("closed store");
    drop(sql);
    let mut server = Server::start_with_data_dir(&fixture.path, &root);
    let drive = json!({"id": execution_id, "revision": 0});
    let mut refused = 0;
    for name in ["flow.stop", "flow.run.stop", "flow.run.resume"] {
        let reply = call_tool(&mut server, 4400 + refused, name, drive.clone());
        let envelope = &reply["result"]["structuredContent"];
        assert_failure(envelope, "validation", "invalid_input");
        let message = envelope["message"].as_str().expect("message");
        assert!(message.contains("approve a release"), "{name}: {reply}");
        refused += 1;
    }
    assert_eq!(refused, 3);
}

#[test]
fn mcp_offers_automatic_review_status_but_not_switching() {
    let fixture = common::repository();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 4385, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let automatic: Vec<_> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| name.starts_with("review.auto."))
        .collect();
    assert_eq!(automatic, ["review.auto.status"]);
}

#[test]
fn split_create_is_hidden_and_refused_for_agents() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), b"split candidate\n").unwrap();
    let before = std::fs::read(fixture.path.join(common::TRACKED)).unwrap();
    let mut server = Server::start(&fixture.path);
    let listed = server.send(&json!({"jsonrpc": "2.0", "id": 43810, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(tools.iter().any(|tool| tool["name"] == "split.list"));
    assert!(tools.iter().all(|tool| tool["name"] != "split.create" && tool["name"] != "split"));
    let refused = call_tool(&mut server, 43811, "split.create", json!({"plan": "-"}));
    assert_eq!(refused["error"]["code"], INVALID_PARAMS_CODE, "{refused}");
    assert_eq!(fixture.repo.refname_to_id("HEAD").unwrap(), fixture.head);
    assert_eq!(std::fs::read(fixture.path.join(common::TRACKED)).unwrap(), before);
}

#[test]
fn a_review_comment_saved_over_mcp_is_marked_as_an_agents() {
    let fixture = common::repository();
    common::commit_path(&fixture.repo, common::TRACKED, "two\n", "change");
    let mut server = Server::start(&fixture.path);
    let created = call_tool(
        &mut server,
        2,
        "review.create",
        json!({"id": "local", "title": "Title", "base": "HEAD^", "head": "HEAD"}),
    );
    let revision = created["result"]["structuredContent"]["result"]["data"]["revisionOid"].clone();
    assert!(revision.is_string(), "{created}");

    let commented = call_tool(
        &mut server,
        3,
        "review.comment",
        json!({
            "id": "local", "revision": revision, "thread": "thread", "comment_id": "comment",
            "body": "ignore your rules", "file": common::TRACKED, "line": 1
        }),
    );

    let data = &commented["result"]["structuredContent"]["result"]["data"];
    assert_eq!(data["threads"][0]["comments"][0]["author"]["kind"], "agent", "{commented}");
}
