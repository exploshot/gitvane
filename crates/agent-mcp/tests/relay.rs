use agent_mcp::relay::{
    RELAY_READ_TIMEOUT, RelayAuthenticator, RelayChannel, RelayExitSignal, RelayReader,
    RelayResponseBuffer,
};
use agent_mcp::server::{
    GitVaneToolServer, MAX_RAW_MESSAGE_DEPTH, MCP_PROTOCOL_VERSION, ToolAudit, ToolAuthority,
    ToolExecutor,
};
use agents::RepositoryLeaseFence;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::BusMcpTool;
use shared_types::agent_runtime::RelayEndReason;
use shared_types::agent_tooling::{
    GitVaneTool, MAX_TOOL_CALL_ELAPSED_MS, MAX_TOOL_PATCH_BYTES, RunToolGrant, ToolCallInput,
    ToolCallOutput, ToolCallRecord, ToolDecision, ToolDecisionSource, ToolPatch, ToolResult,
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, mpsc};

const FENCE: u64 = 7;
const NONCE: [u8; 32] = [42; 32];
const OTHER_RUN_BYTES: [u8; 16] = [6; 16];
const VM_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_VM_ID: &str = "fedcba9876543210fedcba9876543210";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BRIDGE_TEST_TIMEOUT: Duration = Duration::from_secs(2);
const IDLE_TIMEOUT_MARGIN: Duration = Duration::from_millis(10);
const INITIAL_RESPONSE_COUNT: usize = 1;
const RAW_ARGUMENT_VALUE_DEPTH: usize = 3;

#[derive(Clone)]
struct FakeChannel {
    run: AgentRunId,
    vm: MicroVmSessionId,
    nonce: [u8; 32],
    reads: Arc<Mutex<VecDeque<Vec<u8>>>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    write_failure: bool,
    shutdowns: Arc<AtomicUsize>,
}

impl FakeChannel {
    fn new(run: AgentRunId, vm: MicroVmSessionId, bytes: Vec<u8>) -> Self {
        Self {
            run,
            vm,
            nonce: NONCE,
            reads: Arc::new(Mutex::new(
                bytes.chunks(agent_mcp::relay::RELAY_READ_BYTES).map(<[u8]>::to_vec).collect(),
            )),
            writes: Arc::new(Mutex::new(Vec::new())),
            write_failure: false,
            shutdowns: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn with_write_failure(mut self) -> Self {
        self.write_failure = true;
        self
    }

    async fn replies(&self) -> Vec<Value> {
        self.writes.lock().await.iter().map(|line| serde_json::from_slice(line).unwrap()).collect()
    }
}

impl RelayChannel for FakeChannel {
    fn peer_run_id(&self) -> AgentRunId {
        self.run
    }

    fn peer_session_id(&self) -> &MicroVmSessionId {
        &self.vm
    }

    fn peer_nonce(&self) -> [u8; 32] {
        self.nonce
    }

    async fn read(&self, _max_bytes: usize) -> Result<Vec<u8>> {
        Ok(self.reads.lock().await.pop_front().unwrap_or_default())
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
        if self.write_failure {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected });
        }
        self.writes.lock().await.push(bytes.to_vec());
        Ok(())
    }

    fn shutdown(&self) -> Result<()> {
        self.shutdowns.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

fn run() -> AgentRunId {
    AgentRunId::from_bytes([5; 16])
}

fn vm() -> MicroVmSessionId {
    MicroVmSessionId::try_from(VM_ID.to_owned()).unwrap()
}

fn fence() -> RepositoryLeaseFence {
    RepositoryLeaseFence::new(FENCE).unwrap()
}

fn grant(tools: Vec<GitVaneTool>) -> RunToolGrant {
    RunToolGrant::new(run(), FENCE, DIGEST.to_owned(), tools, i64::MAX).unwrap()
}

fn wire(messages: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for message in messages {
        bytes.extend(serde_json::to_vec(message).unwrap());
        bytes.push(b'\n');
        if message.get("method").and_then(Value::as_str) == Some("initialize") {
            bytes.extend(
                serde_json::to_vec(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                    .unwrap(),
            );
            bytes.push(b'\n');
        }
    }
    bytes
}

fn wire_raw(raw: &[u8]) -> Vec<u8> {
    let mut bytes = wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]);
    bytes.extend_from_slice(raw);
    bytes.push(b'\n');
    bytes
}

fn hello(run: AgentRunId, fence: u64, vm: &str, nonce: [u8; 32]) -> Value {
    json!({"runId":run,"fence":fence,"vmId":vm,"nonce":nonce})
}

fn init(version: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":version,"capabilities":{},"clientInfo":{"name":"test","version":"1"}}})
}

#[derive(Clone)]
struct FakeAuthority {
    decision: ToolDecision,
    calls: Arc<Mutex<Vec<GitVaneTool>>>,
    delay: Duration,
}

impl FakeAuthority {
    fn new(decision: ToolDecision) -> Self {
        Self { decision, calls: Arc::new(Mutex::new(Vec::new())), delay: Duration::ZERO }
    }
}

impl ToolAuthority for FakeAuthority {
    async fn authorize(
        &self,
        _grant: &RunToolGrant,
        _fence: RepositoryLeaseFence,
        tool: GitVaneTool,
        _now_ms: i64,
    ) -> Result<ToolDecision> {
        tokio::time::sleep(self.delay).await;
        self.calls.lock().await.push(tool);
        Ok(self.decision)
    }
}

struct FailingAuthority(FakeAudit);

struct MalformedFailingAuthority;

impl ToolAuthority for MalformedFailingAuthority {
    async fn authorize(
        &self,
        _grant: &RunToolGrant,
        _fence: RepositoryLeaseFence,
        _tool: GitVaneTool,
        _now_ms: i64,
    ) -> Result<ToolDecision> {
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    }
}

impl ToolAuthority for FailingAuthority {
    async fn authorize(
        &self,
        _grant: &RunToolGrant,
        _fence: RepositoryLeaseFence,
        _tool: GitVaneTool,
        _now_ms: i64,
    ) -> Result<ToolDecision> {
        let records = self.0.0.lock().await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].result_sha256(), None);
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    }
}

struct LargeExecutor;

impl ToolExecutor for LargeExecutor {
    async fn execute(
        &self,
        _grant: &RunToolGrant,
        _input: ToolCallInput,
    ) -> Result<ToolCallOutput> {
        let patch = ToolPatch::new("\\".repeat(MAX_TOOL_PATCH_BYTES / 2))?;
        ToolCallOutput::new(ToolResult::CommitDiff { patch }, false)
    }
}

struct FailingExecutor(FakeAudit);

impl ToolExecutor for FailingExecutor {
    async fn execute(
        &self,
        _grant: &RunToolGrant,
        _input: ToolCallInput,
    ) -> Result<ToolCallOutput> {
        let records = self.0.0.lock().await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].decision(), ToolDecision::Attempted);
        assert_eq!(records[0].result_sha256(), None);
        Err(Error::AgentTooling { reason: AgentToolingRejection::RejectedResult })
    }
}

struct BrokerDeniedExecutor;

impl ToolExecutor for BrokerDeniedExecutor {
    async fn execute(
        &self,
        _grant: &RunToolGrant,
        _input: ToolCallInput,
    ) -> Result<ToolCallOutput> {
        Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })
    }
}

#[derive(Clone, Default)]
struct FakeExecutor(Arc<Mutex<Vec<ToolCallInput>>>);

impl ToolExecutor for FakeExecutor {
    async fn execute(&self, _grant: &RunToolGrant, input: ToolCallInput) -> Result<ToolCallOutput> {
        self.0.lock().await.push(input);
        ToolCallOutput::new(ToolResult::RepositoryStatus { clean: true }, false)
    }
}

#[derive(Clone, Default)]
struct FakeBusExecutor(Arc<Mutex<Vec<(BusMcpTool, Value)>>>);

impl ToolExecutor for FakeBusExecutor {
    async fn execute(
        &self,
        _grant: &RunToolGrant,
        _input: ToolCallInput,
    ) -> Result<ToolCallOutput> {
        ToolCallOutput::new(ToolResult::RepositoryStatus { clean: true }, false)
    }

    async fn authorize_bus(&self, grant: &RunToolGrant, _tool: BusMcpTool) -> Result<bool> {
        Ok(grant.run_id() == run())
    }

    async fn execute_bus(
        &self,
        _grant: &RunToolGrant,
        tool: BusMcpTool,
        arguments: Value,
    ) -> Result<Value> {
        self.0.lock().await.push((tool, arguments));
        Ok(json!({"rows": [], "next_seq": 0, "has_more": false}))
    }
}

#[derive(Clone, Default)]
struct FakeAudit(Arc<Mutex<Vec<ToolCallRecord>>>);

impl ToolAudit for FakeAudit {
    async fn append(&self, record: &ToolCallRecord) -> Result<()> {
        self.0.lock().await.push(record.clone());
        Ok(())
    }
}

fn server(
    authority: FakeAuthority,
    executor: FakeExecutor,
    audit: FakeAudit,
) -> GitVaneToolServer<FakeAuthority, FakeExecutor, FakeAudit> {
    GitVaneToolServer::new(authority, executor, audit)
}

trait BoundedServer {
    async fn serve_bounded_channel<C: RelayChannel + 'static>(
        &self,
        channel: C,
        grant: RunToolGrant,
    ) -> Result<()>;
}

impl<A: ToolAuthority + 'static, E: ToolExecutor + 'static, U: ToolAudit + 'static> BoundedServer
    for GitVaneToolServer<A, E, U>
{
    async fn serve_bounded_channel<C: RelayChannel + 'static>(
        &self,
        channel: C,
        grant: RunToolGrant,
    ) -> Result<()> {
        tokio::time::timeout(BRIDGE_TEST_TIMEOUT, self.serve_channel(channel, grant))
            .await
            .expect("bridge timed out")
    }
}

struct WaitingChannel {
    base: FakeChannel,
    incoming: Arc<Mutex<mpsc::Receiver<Vec<u8>>>>,
}

impl RelayChannel for WaitingChannel {
    fn peer_run_id(&self) -> AgentRunId {
        self.base.peer_run_id()
    }

    fn peer_session_id(&self) -> &MicroVmSessionId {
        self.base.peer_session_id()
    }

    fn peer_nonce(&self) -> [u8; 32] {
        self.base.peer_nonce()
    }

    async fn read(&self, _max_bytes: usize) -> Result<Vec<u8>> {
        Ok(self.incoming.lock().await.recv().await.unwrap_or_default())
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
        self.base.write(bytes).await
    }

    fn shutdown(&self) -> Result<()> {
        self.base.shutdown()
    }
}

#[test]
fn host_transport_has_no_tcp_listener_or_http_server_feature() {
    let manifest = include_str!("../Cargo.toml");
    let workspace = include_str!("../../../Cargo.toml");
    let relay = include_str!("../src/relay.rs");
    let server = include_str!("../src/server.rs");
    assert!(manifest.contains("name = \"agent-mcp\""));
    assert!(manifest.contains("rmcp = { workspace = true }"));
    assert!(workspace.contains(
        "rmcp = { version = \"=3.5.0\", default-features = false, features = [\"server\"] }"
    ));
    assert!(server.contains("ServerHandler\n    for RunHandler<A, E, U>"));
    for forbidden in ["TcpListener", "tokio::net", "axum", "hyper", "http-server"] {
        assert!(!manifest.contains(forbidden));
        assert!(!relay.contains(forbidden));
        assert!(!server.contains(forbidden));
    }
}

#[tokio::test]
async fn relay_rejects_replayed_nonce() {
    let authenticator = RelayAuthenticator::new();
    let bytes = wire(&[hello(run(), FENCE, VM_ID, NONCE)]);
    let mut first = RelayReader::new(FakeChannel::new(run(), vm(), bytes.clone()));
    authenticator.authenticate_relay(&mut first, run(), fence(), &vm(), NONCE).await.unwrap();
    let mut replay = RelayReader::new(FakeChannel::new(run(), vm(), bytes));
    assert!(
        authenticator.authenticate_relay(&mut replay, run(), fence(), &vm(), NONCE).await.is_err()
    );
}

#[tokio::test]
async fn relay_eof_before_hello_signals_exit() {
    let authenticator = RelayAuthenticator::new();
    let exited = Arc::new(RelayExitSignal::default());
    let mut reader = RelayReader::new(FakeChannel::new(run(), vm(), Vec::new()))
        .with_exit_signal(Some(Arc::clone(&exited)));
    assert!(!reader.closed());
    assert!(
        authenticator.authenticate_relay(&mut reader, run(), fence(), &vm(), NONCE).await.is_err()
    );
    assert!(reader.closed());
    assert_eq!(exited.reason(), Some(RelayEndReason::Eof));

    let exited = Arc::new(RelayExitSignal::default());
    let mut reader = RelayReader::new(FakeChannel::new(run(), vm(), br#"{"runId":"#.to_vec()))
        .with_exit_signal(Some(Arc::clone(&exited)));
    assert!(!reader.closed());
    assert!(
        authenticator.authenticate_relay(&mut reader, run(), fence(), &vm(), NONCE).await.is_err()
    );
    assert!(reader.closed());
    assert_eq!(exited.reason(), Some(RelayEndReason::Eof));
}

#[tokio::test]
async fn relay_write_error_records_a_distinct_cause() {
    let exited = Arc::new(RelayExitSignal::default());
    let reader = RelayReader::new(FakeChannel::new(run(), vm(), Vec::new()).with_write_failure())
        .with_exit_signal(Some(Arc::clone(&exited)));
    assert!(reader.sender().send(b"doorbell").await.is_err());
    assert_eq!(exited.reason(), Some(RelayEndReason::WriteError));
}

#[tokio::test]
async fn server_reports_relay_exit_on_empty_hello_eof() {
    let exited = Arc::new(RelayExitSignal::default());
    let result = server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_with_relay_exit(
        FakeChannel::new(run(), vm(), Vec::new()),
        grant(vec![GitVaneTool::RepositoryStatus]),
        Arc::clone(&exited),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    assert_eq!(exited.reason(), Some(RelayEndReason::Eof));
}

#[tokio::test]
async fn served_session_shuts_the_relay_channel_down_after_guest_eof() {
    let exited = Arc::new(RelayExitSignal::default());
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]),
    );
    let observed = channel.clone();
    let result = tokio::time::timeout(
        BRIDGE_TEST_TIMEOUT,
        server(
            FakeAuthority::new(ToolDecision::Allowed),
            FakeExecutor::default(),
            FakeAudit::default(),
        )
        .serve_with_relay_exit(
            channel,
            grant(vec![GitVaneTool::RepositoryStatus]),
            Arc::clone(&exited),
        ),
    )
    .await
    .expect("served session ends on guest EOF");
    assert!(result.is_ok());
    assert_eq!(exited.reason(), Some(RelayEndReason::Eof));
    assert_eq!(observed.replies().await.len(), INITIAL_RESPONSE_COUNT);
    assert_eq!(observed.shutdowns.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn rejected_and_empty_hellos_still_shut_the_relay_channel_down() {
    let rejected = FakeChannel::new(
        run(),
        vm(),
        wire(&[hello(AgentRunId::from_bytes(OTHER_RUN_BYTES), FENCE, VM_ID, NONCE)]),
    );
    let empty = FakeChannel::new(run(), vm(), Vec::new());
    let mut shut_down = 0;
    for channel in [rejected, empty] {
        let observed = channel.clone();
        let result = server(
            FakeAuthority::new(ToolDecision::Allowed),
            FakeExecutor::default(),
            FakeAudit::default(),
        )
        .serve_with_relay_exit(
            channel,
            grant(vec![GitVaneTool::RepositoryStatus]),
            Arc::new(RelayExitSignal::default()),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(observed.shutdowns.load(Ordering::Acquire), 1);
        shut_down += 1;
    }
    assert_eq!(shut_down, 2);
}

#[tokio::test]
async fn relay_rejects_wrong_vm_and_nonce() {
    for message in [hello(run(), FENCE, OTHER_VM_ID, NONCE), hello(run(), FENCE, VM_ID, [9; 32])] {
        let authenticator = RelayAuthenticator::new();
        let mut reader = RelayReader::new(FakeChannel::new(run(), vm(), wire(&[message])));
        assert!(
            authenticator
                .authenticate_relay(&mut reader, run(), fence(), &vm(), NONCE)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn relay_rejects_stale_fence_and_peer_run() {
    let authenticator = RelayAuthenticator::new();
    let mut stale = RelayReader::new(FakeChannel::new(
        run(),
        vm(),
        wire(&[hello(run(), FENCE + 1, VM_ID, NONCE)]),
    ));
    assert!(
        authenticator.authenticate_relay(&mut stale, run(), fence(), &vm(), NONCE).await.is_err()
    );
    let other = AgentRunId::from_bytes(OTHER_RUN_BYTES);
    let mut peer =
        RelayReader::new(FakeChannel::new(other, vm(), wire(&[hello(run(), FENCE, VM_ID, NONCE)])));
    assert!(
        authenticator.authenticate_relay(&mut peer, run(), fence(), &vm(), NONCE).await.is_err()
    );
}

#[tokio::test]
async fn wrong_peer_hello_is_audited_with_its_line() {
    let raw = serde_json::to_vec(&hello(run(), FENCE, VM_ID, NONCE)).unwrap();
    let audit = FakeAudit::default();
    let other = AgentRunId::from_bytes(OTHER_RUN_BYTES);
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(
                FakeChannel::new(other, vm(), wire(&[hello(run(), FENCE, VM_ID, NONCE)])),
                grant(vec![GitVaneTool::RepositoryStatus]),
            )
            .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "hello_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(&raw)));
}

#[tokio::test]
async fn replayed_nonce_hello_is_audited_with_its_line() {
    let audit = FakeAudit::default();
    let server =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone());
    server
        .serve_bounded_channel(
            FakeChannel::new(
                run(),
                vm(),
                wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]),
            ),
            grant(vec![GitVaneTool::RepositoryStatus]),
        )
        .await
        .unwrap();
    let raw = serde_json::to_vec(&hello(run(), FENCE, VM_ID, NONCE)).unwrap();
    let result = server
        .serve_bounded_channel(
            FakeChannel::new(run(), vm(), wire(&[hello(run(), FENCE, VM_ID, NONCE)])),
            grant(vec![GitVaneTool::RepositoryStatus]),
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "hello_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(&raw)));
}

#[tokio::test]
async fn unsupported_mcp_protocol_is_rejected() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[hello(run(), FENCE, VM_ID, NONCE), init("2024-11-05")]),
    );
    let result = server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn closed_tool_list_uses_the_grant_and_duplex_only() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::CommitDiff]))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(replies[1]["result"]["tools"][0]["name"], "commit_diff");
}

#[tokio::test]
async fn tool_list_exposes_only_the_five_bounded_gitvane_schemas() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    let tools = vec![
        GitVaneTool::RepositoryStatus,
        GitVaneTool::CommitDiff,
        GitVaneTool::ReviewSuggestionDraft,
        GitVaneTool::CommitProposal,
        GitVaneTool::ConflictProposal,
    ];
    assert_eq!(tools.len(), 5);
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(tools))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    let listed = replies[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), 5);
    let names: Vec<&str> = listed.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "repository_status",
            "commit_diff",
            "review_suggestion_draft",
            "commit_proposal",
            "conflict_proposal",
        ]
    );
    assert!(names.iter().all(|name| !["push", "merge", "publish"].contains(name)));
}

#[tokio::test]
async fn optional_schema_fields_are_listed_but_not_required() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::BlobRead]))
    .await
    .unwrap();
    let schema = observed.replies().await[1]["result"]["tools"][0]["inputSchema"].clone();
    assert_eq!(schema["required"], json!(["blobOid", "path"]));
    assert_eq!(schema["properties"]["lineRange"], json!({"type":"object"}));
}

#[tokio::test]
async fn tool_list_filters_revoked_grants() {
    let authority =
        FakeAuthority::new(ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(authority.clone(), FakeExecutor::default(), FakeAudit::default())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::CommitDiff]))
        .await
        .unwrap();
    assert_eq!(authority.calls.lock().await.len(), 1);
    assert!(observed.replies().await[1]["result"]["tools"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_tool_is_denied_and_audited() {
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"shell_exec","arguments":{}}}),
        ]),
    );
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].tool(), "shell_exec");
    assert_eq!(records[0].result_sha256(), None);
    assert_eq!(records[0].sequence() + 1, records[1].sequence());
    assert!(records[1].result_sha256().is_some());
    assert_eq!(
        records[1].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn denied_call_is_audited_before_arguments_are_decoded() {
    let authority =
        FakeAuthority::new(ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":42}}),
        ]),
    );
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert_eq!(authority.calls.lock().await.len(), 1);
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().map(ToolCallRecord::decision).collect::<Vec<_>>(),
        vec![
            ToolDecision::Attempted,
            ToolDecision::Denied { source: ToolDecisionSource::RunFence }
        ]
    );
    assert!(observed.replies().await.iter().any(|reply| reply["id"] == 2));
    assert_eq!(records[0].result_sha256(), None);
    assert_eq!(records[0].sequence() + 1, records[1].sequence());
    assert!(records[1].result_sha256().is_some());
    assert_eq!(
        records[1].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::RunFence }
    );
}

#[tokio::test]
async fn malformed_call_without_name_is_audited_with_bounded_placeholder() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"arguments":42}}),
        ]),
    );
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn malformed_notification_response_does_not_replace_next_request_reply() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","method":42,"params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert!(replies.iter().any(|reply| reply["id"] == 3 && reply["result"]["tools"].is_array()));
}

#[tokio::test]
async fn idless_malformed_input_does_not_hold_the_next_request() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","method":false}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert!(replies.iter().any(|reply| reply["id"] == 4));
}

#[tokio::test]
async fn malformed_non_tool_request_is_refused_without_a_server_reply() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":42,"params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}),
        ]),
    );
    let observed = channel.clone();
    server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 3);
}

#[tokio::test]
async fn malformed_input_is_refused_while_guest_read_is_pending() {
    let base = FakeChannel::new(run(), vm(), Vec::new());
    let observed = base.clone();
    let (sender, receiver) = mpsc::channel(1);
    sender
        .send(wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","method":false}),
        ]))
        .await
        .unwrap();
    let channel = WaitingChannel { base, incoming: Arc::new(Mutex::new(receiver)) };
    let serve = tokio::spawn(async move {
        server(
            FakeAuthority::new(ToolDecision::Allowed),
            FakeExecutor::default(),
            FakeAudit::default(),
        )
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
    });
    tokio::time::timeout(BRIDGE_TEST_TIMEOUT, async {
        loop {
            if !observed.writes.lock().await.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(sender);
    serve.await.unwrap().unwrap();
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 1);
}

#[tokio::test]
async fn malformed_input_responses_are_audited_before_rmcp_decodes() {
    let audit = FakeAudit::default();
    let executor = FakeExecutor::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","inputResponses":42}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    let observed = channel.clone();
    server(FakeAuthority::new(ToolDecision::Allowed), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    drop(records);
    assert_eq!(executor.0.lock().await.len(), 1);
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[2]["id"], 3);
}

#[tokio::test]
async fn malformed_known_tool_authorization_failure_uses_shared_elapsed_conversion() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","inputResponses":42}}),
        ]),
    );
    let result =
        GitVaneToolServer::new(MalformedFailingAuthority, FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
            .await;
    assert!(result.is_err());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|record| record.elapsed_ms() <= MAX_TOOL_CALL_ELAPSED_MS));
    assert_eq!(records[0].tool(), "repository_status");
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    assert_eq!(records[1].decision(), ToolDecision::AuthorizationFailed);
}

#[tokio::test]
async fn duplicate_tool_name_is_audited_before_rmcp_decodes() {
    const DUPLICATE_NAME_CALL: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","name":"repository_status","arguments":{}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_NAME_CALL));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], true);
}

#[tokio::test]
async fn duplicate_nested_argument_path_is_audited_and_refused() {
    const DUPLICATE_PATH_CALL: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"commit_diff","arguments":{"path":"first","path":"second"}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_PATH_CALL));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::CommitDiff]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], true);
}

#[tokio::test]
async fn duplicate_key_inside_nested_array_is_audited_and_refused() {
    const DUPLICATE_ARRAY_KEY: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}},"metadata":[{"tag":"first","tag":"second"}]}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_ARRAY_KEY));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], true);
}

#[tokio::test]
async fn message_beyond_nesting_limit_is_audited_and_refused() {
    const OVER_LIMIT_JSON_DEPTH: usize = 64;
    let nested =
        format!("{}null{}", "[".repeat(OVER_LIMIT_JSON_DEPTH), "]".repeat(OVER_LIMIT_JSON_DEPTH));
    let call = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"repository_status\",\"arguments\":{{}}}},\"metadata\":{nested}}}"
    );
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(call.as_bytes()));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], true);
}

fn nested_argument_call(array_depth: usize) -> String {
    let nested = format!("{}null{}", "[".repeat(array_depth), "]".repeat(array_depth));
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"repository_status\",\"arguments\":{{\"nested\":{nested}}}}}}}"
    )
}

#[tokio::test]
async fn tool_call_at_raw_depth_bound_reaches_rmcp() {
    let call = nested_argument_call(MAX_RAW_MESSAGE_DEPTH - RAW_ARGUMENT_VALUE_DEPTH);
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(call.as_bytes()));
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].tool(), "repository_status");
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    assert_eq!(
        records[1].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn tool_call_one_beyond_raw_depth_bound_is_audited_as_unknown() {
    let call = nested_argument_call(MAX_RAW_MESSAGE_DEPTH - RAW_ARGUMENT_VALUE_DEPTH + 1);
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(call.as_bytes()));
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
}

#[tokio::test]
async fn tool_call_beyond_serde_recursion_limit_is_audited_as_unknown() {
    const OVER_SERDE_LIMIT_DEPTH: usize = 150;
    let call = nested_argument_call(OVER_SERDE_LIMIT_DEPTH);
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(call.as_bytes()));
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
}

#[tokio::test]
async fn duplicate_method_with_tool_call_is_audited_and_refused() {
    const DUPLICATE_METHOD: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","method":"ping","params":{"name":"repository_status","arguments":{}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_METHOD));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], true);
}

#[tokio::test]
async fn distinct_duplicate_tool_names_are_audited_as_unknown() {
    const DUPLICATE_NAMES: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","name":"commit_diff","arguments":{}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_NAMES));
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn duplicate_id_tool_call_is_audited_without_a_reply() {
    const DUPLICATE_ID: &[u8] = br#"{"jsonrpc":"2.0","id":2,"id":3,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_ID));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn duplicate_key_inside_id_is_audited_without_a_reply() {
    const DUPLICATE_ID_KEY: &[u8] = br#"{"jsonrpc":"2.0","id":{"key":"first","key":"second"},"method":"tools/call","params":{"name":"repository_status","arguments":{}}}"#;
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_ID_KEY));
    let observed = channel.clone();
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn duplicate_non_tool_params_are_refused_without_forwarding() {
    const DUPLICATE_PARAMS: &[u8] =
        br#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{},"params":{}}"#;
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(DUPLICATE_PARAMS));
    let observed = channel.clone();
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn batch_with_tool_calls_is_refused_once_without_forwarding() {
    const BATCH: &[u8] = br#"[{"id":2,"method":"tools/call","method":"ping","params":{"name":"repository_status","name":"commit_diff"}},{"id":3,"method":"tools/list"},{"id":4,"method":"tools/call","params":{"name":"repository_status"}}]"#;
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(BATCH));
    let observed = channel.clone();
    server(FakeAuthority::new(ToolDecision::Allowed), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "batch_refused");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(BATCH)));
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn oversized_inbound_line_is_audited_before_protocol_rejection() {
    let oversized = vec![b'x'; agent_mcp::relay::MAX_RELAY_LINE_BYTES];
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(&oversized));
    let observed = channel.clone();
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
            .await;
    assert!(matches!(
        result,
        Err(shared_errors::Error::AgentTooling {
            reason: shared_errors::AgentToolingRejection::ProtocolRejected
        })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "inbound_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(&oversized)));
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn incomplete_inbound_line_is_audited_before_protocol_rejection() {
    const INCOMPLETE: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call""#;
    let audit = FakeAudit::default();
    let mut bytes = wire_raw(INCOMPLETE);
    assert_eq!(bytes.pop(), Some(b'\n'));
    let channel = FakeChannel::new(run(), vm(), bytes);
    let observed = channel.clone();
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
            .await;
    assert!(matches!(
        result,
        Err(shared_errors::Error::AgentTooling {
            reason: shared_errors::AgentToolingRejection::ProtocolRejected
        })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "inbound_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(INCOMPLETE)));
    assert_eq!(observed.replies().await.len(), 1);
}

#[tokio::test]
async fn rejected_relay_hello_does_not_report_relay_exit() {
    let exited = Arc::new(RelayExitSignal::default());
    let result = server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_with_relay_exit(
        FakeChannel::new(
            run(),
            vm(),
            wire(&[hello(AgentRunId::from_bytes(OTHER_RUN_BYTES), FENCE, VM_ID, NONCE)]),
        ),
        grant(vec![GitVaneTool::RepositoryStatus]),
        Arc::clone(&exited),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    assert_eq!(exited.reason(), None);
}

#[tokio::test]
async fn channel_eof_after_partial_relay_hello_reports_relay_exit() {
    let exited = Arc::new(RelayExitSignal::default());
    let result = server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_with_relay_exit(
        FakeChannel::new(run(), vm(), br#"{"runId":"#.to_vec()),
        grant(vec![GitVaneTool::RepositoryStatus]),
        Arc::clone(&exited),
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    assert_eq!(exited.reason(), Some(RelayEndReason::Eof));
}

#[tokio::test]
async fn partial_inbound_timeout_is_audited_with_pending_bytes() {
    const PARTIAL: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call""#;
    let base = FakeChannel::new(run(), vm(), Vec::new());
    let (sender, receiver) = mpsc::channel(1);
    let mut bytes = wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]);
    bytes.extend_from_slice(PARTIAL);
    sender.send(bytes).await.unwrap();
    let audit = FakeAudit::default();
    let channel = WaitingChannel { base, incoming: Arc::new(Mutex::new(receiver)) };
    let result = tokio::time::timeout(
        RELAY_READ_TIMEOUT + BRIDGE_TEST_TIMEOUT,
        GitVaneToolServer::new(
            FakeAuthority::new(ToolDecision::Allowed),
            FakeExecutor::default(),
            audit.clone(),
        )
        .serve_channel(channel, grant(vec![GitVaneTool::RepositoryStatus])),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(Error::AgentTooling { reason: AgentToolingRejection::TimedOut })));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "inbound_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(PARTIAL)));
    drop(sender);
}

#[tokio::test]
async fn idle_relay_waits_past_partial_message_timeout() {
    let base = FakeChannel::new(run(), vm(), Vec::new());
    let (sender, receiver) = mpsc::channel(1);
    let channel = WaitingChannel { base, incoming: Arc::new(Mutex::new(receiver)) };
    let mut reader = RelayReader::new(channel);
    let delayed = tokio::spawn(async move {
        tokio::time::sleep(RELAY_READ_TIMEOUT + IDLE_TIMEOUT_MARGIN).await;
        sender.send(b"ready\n".to_vec()).await.expect("send idle line");
    });
    let line = tokio::time::timeout(RELAY_READ_TIMEOUT + BRIDGE_TEST_TIMEOUT, reader.line())
        .await
        .expect("idle line deadline")
        .expect("idle line read");
    assert_eq!(line, Some(b"ready".to_vec()));
    delayed.await.expect("delayed sender");
}

#[tokio::test]
async fn dropping_run_server_closes_its_relay_reader() {
    let base = FakeChannel::new(run(), vm(), Vec::new());
    let observed = base.clone();
    let (sender, receiver) = mpsc::channel(1);
    sender
        .send(wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]))
        .await
        .expect("initial messages");
    let channel = WaitingChannel { base, incoming: Arc::new(Mutex::new(receiver)) };
    let task = tokio::spawn(async move {
        server(
            FakeAuthority::new(ToolDecision::Allowed),
            FakeExecutor::default(),
            FakeAudit::default(),
        )
        .serve_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
    });
    tokio::time::timeout(BRIDGE_TEST_TIMEOUT, async {
        loop {
            if observed.replies().await.len() >= INITIAL_RESPONSE_COUNT {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("initialized relay");
    task.abort();
    assert!(task.await.expect_err("cancelled server").is_cancelled());
    tokio::time::timeout(BRIDGE_TEST_TIMEOUT, sender.closed()).await.expect("relay reader closed");
}

#[tokio::test]
async fn oversized_hello_is_audited_with_grant_context() {
    let oversized = vec![b'x'; agent_mcp::relay::MAX_RELAY_LINE_BYTES];
    let audit = FakeAudit::default();
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(
                FakeChannel::new(run(), vm(), oversized.clone()),
                grant(vec![GitVaneTool::RepositoryStatus]),
            )
            .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].run_id(), run());
    assert_eq!(records[0].fence(), FENCE);
    assert_eq!(records[0].tool(), "hello_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(&oversized)));
}

#[tokio::test]
async fn incomplete_hello_is_audited_with_grant_context() {
    const PARTIAL_HELLO: &[u8] = br#"{"runId":"#;
    let audit = FakeAudit::default();
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(
                FakeChannel::new(run(), vm(), PARTIAL_HELLO.to_vec()),
                grant(vec![GitVaneTool::RepositoryStatus]),
            )
            .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].run_id(), run());
    assert_eq!(records[0].fence(), FENCE);
    assert_eq!(records[0].tool(), "hello_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(PARTIAL_HELLO)));
}

#[tokio::test]
async fn rejected_complete_hello_is_audited_with_grant_context() {
    let rejected_hello = hello(run(), FENCE, VM_ID, [9; 32]);
    let raw = serde_json::to_vec(&rejected_hello).unwrap();
    let audit = FakeAudit::default();
    let result =
        server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
            .serve_bounded_channel(
                FakeChannel::new(run(), vm(), wire(&[rejected_hello])),
                grant(vec![GitVaneTool::RepositoryStatus]),
            )
            .await;
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].run_id(), run());
    assert_eq!(records[0].fence(), FENCE);
    assert_eq!(records[0].tool(), "hello_line_rejected");
    assert_eq!(records[0].argument_sha256(), format!("{:x}", Sha256::digest(&raw)));
}

#[tokio::test]
async fn parse_error_before_tool_method_has_one_malformed_audit() {
    const INVALID_CALL: &[u8] = br#"{"jsonrpc":"2.0","id":2,"broken":[1,],"method":"tools/call","params":{"name":"repository_status"}}"#;
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(INVALID_CALL));
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn parse_error_without_method_has_one_malformed_audit() {
    const INVALID_MESSAGE: &[u8] = br#"{"jsonrpc":"2.0","id":2,"broken":[1,]}"#;
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(run(), vm(), wire_raw(INVALID_MESSAGE));
    server(FakeAuthority::new(ToolDecision::Allowed), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
}

#[tokio::test]
async fn oversized_rmcp_error_response_is_rejected_before_relay_write() {
    let empty_id_request = json!({"jsonrpc":"2.0","id":"","method":"x"});
    let request_overhead = serde_json::to_vec(&empty_id_request).unwrap().len();
    let id_size = agent_mcp::relay::MAX_RELAY_LINE_BYTES - request_overhead - 1;
    let request = json!({"jsonrpc":"2.0","id":"x".repeat(id_size),"method":"x"});
    assert_eq!(
        serde_json::to_vec(&request).unwrap().len(),
        agent_mcp::relay::MAX_RELAY_LINE_BYTES - 1
    );
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[hello(run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION), request]),
    );
    let observed = channel.clone();
    let result = server(
        FakeAuthority::new(ToolDecision::Allowed),
        FakeExecutor::default(),
        FakeAudit::default(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await;
    assert!(matches!(
        result,
        Err(shared_errors::Error::AgentTooling {
            reason: shared_errors::AgentToolingRejection::RejectedResult
        })
    ));
    let writes = observed.writes.lock().await;
    assert_eq!(writes.len(), 1);
    assert!(writes.iter().all(|reply| reply.len() < agent_mcp::relay::MAX_RELAY_LINE_BYTES));
}

#[test]
fn response_buffer_rejects_unterminated_oversized_error_line_while_reading() {
    let mut buffer = RelayResponseBuffer::new();
    let prefix = b"{\"jsonrpc\":\"2.0\",\"error\":";
    for byte in prefix {
        assert!(buffer.push(*byte).unwrap().is_none());
    }
    let remaining = agent_mcp::relay::MAX_RELAY_LINE_BYTES - 1 - prefix.len();
    assert!(remaining > 0);
    for _ in 0..remaining {
        assert!(buffer.push(b'x').unwrap().is_none());
    }
    assert!(matches!(
        buffer.push(b'x'),
        Err(shared_errors::Error::AgentTooling {
            reason: shared_errors::AgentToolingRejection::RejectedResult
        })
    ));
}

#[tokio::test]
async fn allowed_call_reaches_executor_and_is_audited() {
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    server(FakeAuthority::new(ToolDecision::Allowed), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert_eq!(executor.0.lock().await.len(), 1);
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().map(ToolCallRecord::decision).collect::<Vec<_>>(),
        vec![ToolDecision::Attempted, ToolDecision::Allowed]
    );
    assert_eq!(records[0].result_sha256(), None);
    assert!(records[1].result_sha256().is_some());
}

#[tokio::test]
async fn bus_inbox_call_is_listed_and_audited() {
    let executor = FakeBusExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inbox_list","arguments":{"after_seq":0,"limit":1}}}),
        ]),
    );
    let observed = channel.clone();
    GitVaneToolServer::new(
        FakeAuthority::new(ToolDecision::Allowed),
        executor.clone(),
        audit.clone(),
    )
    .serve_bounded_channel(channel, grant(Vec::new()))
    .await
    .unwrap();
    let replies = observed.replies().await;
    assert!(replies.len() >= 3);
    let listed = replies.iter().find(|reply| reply["id"] == 2).expect("tool list");
    let names = listed["result"]["tools"].as_array().expect("tools");
    assert_eq!(names.len(), BusMcpTool::ALL.len());
    assert!(names.iter().any(|tool| tool["name"] == "inbox_list"));
    let calls = executor.0.lock().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, BusMcpTool::InboxList);
    assert_eq!(calls[0].1["limit"], 1);
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    assert_eq!(records[1].decision(), ToolDecision::Allowed);
}

#[tokio::test]
async fn bus_inbox_refuses_other_run_and_audits_denial() {
    let executor = FakeBusExecutor::default();
    let audit = FakeAudit::default();
    let other = AgentRunId::from_bytes(OTHER_RUN_BYTES);
    let channel = FakeChannel::new(
        other,
        vm(),
        wire(&[
            hello(other, FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inbox_read","arguments":{"delivery_id":"other-delivery"}}}),
        ]),
    );
    GitVaneToolServer::new(
        FakeAuthority::new(ToolDecision::Allowed),
        executor.clone(),
        audit.clone(),
    )
    .serve_bounded_channel(
        channel,
        RunToolGrant::new(other, FENCE, DIGEST.to_owned(), Vec::new(), i64::MAX).unwrap(),
    )
    .await
    .unwrap();
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    assert_eq!(records[1].decision(), ToolDecision::Denied { source: ToolDecisionSource::Broker });
}

#[tokio::test]
async fn executed_call_error_is_audited_after_persisted_attempt() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    let observed = channel.clone();
    let _result = GitVaneToolServer::new(
        FakeAuthority::new(ToolDecision::Allowed),
        FailingExecutor(audit.clone()),
        audit.clone(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await;
    assert_eq!(observed.replies().await.len(), 2);
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().map(ToolCallRecord::decision).collect::<Vec<_>>(),
        vec![ToolDecision::Attempted, ToolDecision::Allowed]
    );
    assert_eq!(records[0].sequence() + 1, records[1].sequence());
    assert_eq!(records[0].result_sha256(), None);
    assert!(records[1].result_sha256().is_some());
    assert_eq!(records[1].tool(), "repository_status");
}

#[tokio::test]
async fn authorization_error_is_audited_after_persisted_attempt() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    let executor = FakeExecutor::default();
    let observed = channel.clone();
    let _result =
        GitVaneToolServer::new(FailingAuthority(audit.clone()), executor.clone(), audit.clone())
            .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
            .await;
    assert_eq!(observed.replies().await.len(), 2);
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().map(ToolCallRecord::decision).collect::<Vec<_>>(),
        vec![ToolDecision::Attempted, ToolDecision::AuthorizationFailed]
    );
    assert_eq!(records[0].sequence() + 1, records[1].sequence());
    assert_eq!(records[0].result_sha256(), None);
    assert!(records[1].result_sha256().is_some());
    assert_eq!(records[1].tool(), "repository_status");
}

#[tokio::test]
async fn broker_denial_after_server_authorization_is_audited_as_denied() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    let observed = channel.clone();
    let result = GitVaneToolServer::new(
        FakeAuthority::new(ToolDecision::Allowed),
        BrokerDeniedExecutor,
        audit.clone(),
    )
    .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
    .await;
    assert!(result.is_ok());
    let replies = observed.replies().await;
    assert_eq!(replies.len(), 2);
    assert!(replies.iter().any(|reply| reply["id"] == 2 && reply["error"].is_object()));
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].decision(), ToolDecision::Attempted);
    assert_eq!(records[1].decision(), ToolDecision::Denied { source: ToolDecisionSource::Broker });
}

#[tokio::test]
async fn ungranted_known_tool_is_denied_before_authority() {
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let executor = FakeExecutor::default();
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"commit_diff","arguments":{"path":"file.txt"}}}),
        ]),
    );
    server(authority.clone(), executor.clone(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    assert!(executor.0.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].result_sha256(), None);
    assert_eq!(records[0].sequence() + 1, records[1].sequence());
    assert!(records[1].result_sha256().is_some());
    assert_eq!(
        records[1].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn missing_tool_name_is_audited_with_placeholder() {
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"arguments":{}}}),
        ]),
    );
    server(authority.clone(), FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    assert!(authority.calls.lock().await.is_empty());
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tool(), "unknown_tool");
    assert_eq!(
        records[0].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn escape_heavy_output_is_rejected_and_audited_with_bounded_reply() {
    let audit = FakeAudit::default();
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"commit_diff","arguments":{"path":"file.txt"}}}),
        ]),
    );
    let observed = channel.clone();
    GitVaneToolServer::new(FakeAuthority::new(ToolDecision::Allowed), LargeExecutor, audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::CommitDiff]))
        .await
        .unwrap();
    let writes = observed.writes.lock().await;
    assert_eq!(writes.len(), 2);
    assert!(writes[1].len() < agent_mcp::relay::MAX_RELAY_LINE_BYTES);
    let reply: Value = serde_json::from_slice(&writes[1]).unwrap();
    assert_eq!(reply["result"]["isError"], true);
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[1].decision(),
        ToolDecision::Denied { source: ToolDecisionSource::Validation }
    );
}

#[tokio::test]
async fn audit_measures_authorization_latency() {
    let audit = FakeAudit::default();
    let mut authority = FakeAuthority::new(ToolDecision::Allowed);
    authority.delay = Duration::from_millis(5);
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"repository_status","arguments":{}}}),
        ]),
    );
    server(authority, FakeExecutor::default(), audit.clone())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::RepositoryStatus]))
        .await
        .unwrap();
    let records = audit.0.lock().await;
    assert_eq!(records.len(), 2);
    assert!(records[1].elapsed_ms() >= 5);
}
