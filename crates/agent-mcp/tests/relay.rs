use agent_mcp::relay::{
    RELAY_READ_TIMEOUT, RelayAuthenticator, RelayChannel, RelayExitSignal, RelayReader,
};
use agent_mcp::server::{GitVaneToolServer, ToolAudit, ToolAuthority, ToolExecutor};
use agents::{MAX_RUN_USER_WAIT, RepositoryLeaseFence, RunClock};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::BusMcpTool;
use shared_types::agent_runtime::RelayEndReason;
use shared_types::agent_tooling::{
    AGENT_CLI_TOOL_TIMEOUT, GitVaneTool, MAX_TOOL_PATCH_BYTES, RunToolGrant, TOOL_CALL_WAIT,
    ToolCallAnswer, ToolCallAnswerer, ToolCallInput, ToolCallOutput, ToolCallRecord, ToolDecision,
    ToolDecisionSource, ToolPatch, ToolResult, WaitingToolCall,
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, mpsc};
use workspace_runtime::waiting_tool_calls::{ToolCallPermit, WaitingToolCalls};

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const FENCE: u64 = 7;
const NONCE: [u8; 32] = [42; 32];
const OTHER_RUN_BYTES: [u8; 16] = [6; 16];
const VM_ID: &str = "0123456789abcdef0123456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BRIDGE_TEST_TIMEOUT: Duration = Duration::from_secs(2);
const IDLE_TIMEOUT_MARGIN: Duration = Duration::from_millis(10);
const INITIAL_RESPONSE_COUNT: usize = 1;
const CHECK_INTERVAL: Duration = Duration::from_millis(100);
const CHECKS: usize = 30_000;
const RUN_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct FakeChannel {
    run: AgentRunId,
    vm: MicroVmSessionId,
    nonce: [u8; 32],
    reads: Arc<Mutex<VecDeque<Vec<u8>>>>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    shutdowns: Arc<AtomicUsize>,
    clock: Arc<RunClock>,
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
            shutdowns: Arc::new(AtomicUsize::new(0)),
            clock: Arc::default(),
        }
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

    fn run_clock(&self) -> &Arc<RunClock> {
        &self.clock
    }

    async fn read(&self, _max_bytes: usize) -> Result<Vec<u8>> {
        Ok(self.reads.lock().await.pop_front().unwrap_or_default())
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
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
}

impl FakeAuthority {
    fn new(decision: ToolDecision) -> Self {
        Self { decision, calls: Arc::new(Mutex::new(Vec::new())) }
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
        self.calls.lock().await.push(tool);
        Ok(self.decision)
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

#[derive(Clone, Default)]
struct FakeExecutor(Arc<Mutex<Vec<ToolCallInput>>>);

impl ToolExecutor for FakeExecutor {
    async fn execute(&self, _grant: &RunToolGrant, input: ToolCallInput) -> Result<ToolCallOutput> {
        self.0.lock().await.push(input);
        ToolCallOutput::new(ToolResult::RepositoryStatus { clean: true }, false)
    }

    async fn execute_once(
        &self,
        grant: &RunToolGrant,
        input: ToolCallInput,
        permit: ToolCallPermit,
    ) -> Result<ToolCallOutput> {
        assert!(permit.covers(grant, &input)?);
        self.execute(grant, input).await
    }
}

#[derive(Clone)]
struct AskingAuthority {
    decision: Arc<Mutex<ToolDecision>>,
    taken_back: Arc<Mutex<Vec<GitVaneTool>>>,
}

impl ToolAuthority for AskingAuthority {
    async fn authorize(
        &self,
        grant: &RunToolGrant,
        _fence: RepositoryLeaseFence,
        tool: GitVaneTool,
        _now_ms: i64,
    ) -> Result<ToolDecision> {
        if grant.approved_tools().contains(&tool) && !self.taken_back.lock().await.contains(&tool) {
            return Ok(ToolDecision::Allowed);
        }
        Ok(*self.decision.lock().await)
    }
}

struct AskingRun {
    authority: AskingAuthority,
    executor: FakeExecutor,
    audit: FakeAudit,
    waiting: Arc<WaitingToolCalls>,
    channel: FakeChannel,
    guest: mpsc::Sender<Vec<u8>>,
    _store: Arc<store::SqlStore>,
    _profile: tempfile::TempDir,
}

impl AskingRun {
    async fn start() -> Self {
        Self::resume(FakeAudit::default()).await
    }

    async fn resume(audit: FakeAudit) -> Self {
        let asks = ToolDecision::Denied { source: ToolDecisionSource::UserApproval };
        let (guest, incoming) = mpsc::channel(1);
        let (profile, store) = open_store();
        let run = Self {
            authority: AskingAuthority {
                decision: Arc::new(Mutex::new(asks)),
                taken_back: Arc::default(),
            },
            executor: FakeExecutor::default(),
            audit,
            waiting: waiting_calls(&store),
            _store: store,
            _profile: profile,
            channel: FakeChannel::new(run(), vm(), Vec::new()),
            guest,
        };
        let server = GitVaneToolServer::new(
            run.authority.clone(),
            run.executor.clone(),
            run.audit.clone(),
            Arc::clone(&run.waiting),
        );
        let channel =
            WaitingChannel { base: run.channel.clone(), incoming: Arc::new(Mutex::new(incoming)) };
        let tools = vec![GitVaneTool::RepositoryStatus];
        tokio::spawn(async move { server.serve_channel(channel, grant(tools)).await });
        run.send(&[hello(self::run(), FENCE, VM_ID, NONCE), init(MCP_PROTOCOL_VERSION)]).await;
        run
    }

    async fn send(&self, messages: &[Value]) {
        self.guest.send(wire(messages)).await.unwrap();
    }

    async fn request(&self, id: u64, tool: &str, arguments: Value) {
        self.send(&[json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}})])
            .await;
    }

    async fn refused_at_once(&self, id: u64, tool: &str, arguments: Value) -> bool {
        let started = tokio::time::Instant::now();
        self.request(id, tool, arguments).await;
        self.is_error(id).await && started.elapsed() < Duration::from_secs(1)
    }

    async fn call(&self, id: u64, path: &str) -> WaitingToolCall {
        self.request(id, "commit_diff", json!({"path": path})).await;
        self.waiting_call().await
    }

    async fn waiting_call(&self) -> WaitingToolCall {
        for _ in 0..CHECKS {
            if let Some(call) = self.waiting.list().unwrap().pop() {
                return call;
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
        panic!("the call does not wait");
    }

    async fn listed_tools(&self, id: u64) -> Vec<String> {
        self.send(&[json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":{}})]).await;
        let reply = self.reply(id).await;
        let tools = reply["result"]["tools"].as_array().unwrap();
        tools.iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
    }

    async fn is_error(&self, id: u64) -> bool {
        self.reply(id).await["result"]["isError"] == true
    }

    async fn reply(&self, id: u64) -> Value {
        for _ in 0..CHECKS {
            if let Some(reply) =
                self.channel.replies().await.into_iter().find(|reply| reply["id"] == id)
            {
                return reply;
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
        panic!("the call has no reply");
    }

    async fn last_decision(&self) -> ToolDecision {
        self.audit.0.lock().await.last().unwrap().decision()
    }
}

fn approval(call: &WaitingToolCall) -> ToolCallAnswer {
    ToolCallAnswer {
        call_id: call.call_id.clone(),
        argument_sha256: call.argument_sha256.clone(),
        approve: true,
        by: ToolCallAnswerer::App,
        device: None,
    }
}

fn no_longer_waits(outcome: Result<()>) {
    assert!(matches!(
        outcome,
        Err(Error::AgentTooling { reason: AgentToolingRejection::CallNotWaiting })
    ));
}

#[tokio::test(start_paused = true)]
async fn an_approved_call_runs_once_and_other_arguments_wait_again() {
    let run = AskingRun::start().await;
    let first = run.call(2, "first.txt").await;
    let other_arguments = ToolCallAnswer { argument_sha256: DIGEST.to_owned(), ..approval(&first) };
    no_longer_waits(run.waiting.answer(other_arguments).await);
    run.waiting.answer(approval(&first)).await.unwrap();
    assert!(!run.is_error(2).await);
    let approved = ToolDecision::Answered { by: ToolCallAnswerer::App, approved: true };
    assert_eq!(run.last_decision().await, approved);
    no_longer_waits(run.waiting.answer(approval(&first)).await);

    let second = run.call(3, "second.txt").await;
    assert_ne!(second.argument_sha256, first.argument_sha256);
    run.waiting.answer(ToolCallAnswer { approve: false, ..approval(&second) }).await.unwrap();
    assert!(run.is_error(3).await);
    assert!(run.refused_at_once(5, "commit_diff", json!({"path": "second.txt"})).await);
    let same = run.call(4, "first.txt").await;
    assert_eq!(same.argument_sha256, first.argument_sha256);
    assert_ne!(same.call_id, first.call_id);
    assert_eq!(run.executor.0.lock().await.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_call_without_an_answer_is_denied_when_its_time_runs_out() {
    let run = AskingRun::start().await;
    let started = tokio::time::Instant::now();
    let call = run.call(2, "first.txt").await;
    assert!(run.is_error(2).await);
    let waited = started.elapsed();
    assert!(waited >= MAX_RUN_USER_WAIT && waited < AGENT_CLI_TOOL_TIMEOUT, "{waited:?}");
    run.channel.clock.expired(started, RUN_LIMIT).await;
    assert!(started.elapsed() >= MAX_RUN_USER_WAIT + RUN_LIMIT, "the wait counted");
    let denied = ToolDecision::Denied { source: ToolDecisionSource::Unanswered };
    assert_eq!(run.last_decision().await, denied);
    assert!(run.refused_at_once(3, "commit_diff", json!({"path": "second.txt"})).await);
    no_longer_waits(run.waiting.answer(approval(&call)).await);
    assert!(run.executor.0.lock().await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_changed_fence_denies_a_waiting_call() {
    let run = AskingRun::start().await;
    let started = tokio::time::Instant::now();
    let call = run.call(2, "first.txt").await;
    *run.authority.decision.lock().await =
        ToolDecision::Denied { source: ToolDecisionSource::RunFence };
    assert!(run.is_error(2).await);
    assert!(started.elapsed() < TOOL_CALL_WAIT);
    no_longer_waits(run.waiting.answer(approval(&call)).await);
    assert!(run.executor.0.lock().await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_tool_that_is_taken_back_during_the_run_is_refused_without_asking() {
    let run = AskingRun::start().await;
    run.request(2, "repository_status", json!({})).await;
    assert!(!run.is_error(2).await);
    let mut tools = run.listed_tools(4).await;
    assert!(tools.iter().any(|tool| tool == "commit_diff"));
    let listed = tools.len();
    tools.retain(|tool| tool != "repository_status");
    assert_eq!(tools.len() + 1, listed);
    run.authority.taken_back.lock().await.push(GitVaneTool::RepositoryStatus);
    assert_eq!(run.listed_tools(5).await, tools);
    assert!(run.refused_at_once(3, "repository_status", json!({})).await);
    assert!(run.waiting.list().unwrap().is_empty());
    assert_eq!(run.executor.0.lock().await.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_allowed_call_runs_while_another_waits_and_a_cancelled_call_cannot_be_approved() {
    let run = AskingRun::start().await;
    let started = tokio::time::Instant::now();
    let call = run.call(2, "first.txt").await;
    run.request(3, "repository_status", json!({})).await;
    assert!(!run.is_error(3).await);
    assert_eq!(run.waiting.list().unwrap(), std::slice::from_ref(&call));
    run.send(&[json!({"jsonrpc":"2.0","method":"notifications/cancelled",
        "params":{"requestId":2}})])
        .await;
    for _ in 0..CHECKS {
        if run.waiting.list().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
    assert!(started.elapsed() < TOOL_CALL_WAIT);
    no_longer_waits(run.waiting.answer(approval(&call)).await);
    assert_eq!(run.executor.0.lock().await.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_time_two_calls_wait_side_by_side_is_added_to_the_run_once() {
    let (limit, waited) = (Duration::from_secs(100), Duration::from_secs(60));
    let run = AskingRun::start().await;
    let clock = Arc::clone(&run.channel.clock);
    let started = tokio::time::Instant::now();
    let ended = tokio::spawn(async move {
        clock.expired(started, limit).await;
        started.elapsed()
    });
    run.request(2, "commit_diff", json!({"path": "first.txt"})).await;
    run.request(3, "commit_diff", json!({"path": "second.txt"})).await;
    for _ in 0..CHECKS {
        if run.waiting.list().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
    tokio::time::sleep(waited).await;
    let calls = run.waiting.list().unwrap();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        run.waiting.answer(approval(call)).await.unwrap();
    }
    let ended = ended.await.unwrap();
    assert!(ended >= limit + waited && ended < limit + 2 * waited, "{ended:?}");
}

#[tokio::test(start_paused = true)]
async fn a_resumed_run_keeps_its_once_approved_retrieval_apart_from_document_edges() {
    let first = AskingRun::start().await;
    first.request(2, "code_tree", json!({})).await;
    let call = first.waiting_call().await;
    first.waiting.answer(approval(&call)).await.unwrap();
    assert!(!first.is_error(2).await);

    let resumed = AskingRun::resume(first.audit.clone()).await;
    let edge = json!({"document": "plan", "from": "first", "to": "second", "edit": "link"});
    assert!(resumed.refused_at_once(2, "team_document_edge", edge).await);
    let records = resumed.audit.0.lock().await;
    assert_eq!(records.len(), 4);
    assert!(records.windows(2).all(|pair| pair[0].sequence() < pair[1].sequence()));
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

    async fn recorded(&self, run_id: AgentRunId) -> Result<Vec<ToolCallRecord>> {
        let records = self.0.lock().await;
        Ok(records.iter().filter(|record| record.run_id() == run_id).cloned().collect())
    }
}

fn open_store() -> (tempfile::TempDir, Arc<store::SqlStore>) {
    let profile = tempfile::tempdir().expect("profile");
    let store = Arc::new(store::open_app_sql_store(profile.path()).expect("store"));
    (profile, store)
}

fn waiting_calls(store: &Arc<store::SqlStore>) -> Arc<WaitingToolCalls> {
    WaitingToolCalls::observing(store).expect("waiting calls")
}

fn server(
    authority: FakeAuthority,
    executor: FakeExecutor,
    audit: FakeAudit,
) -> GitVaneToolServer<FakeAuthority, FakeExecutor, FakeAudit> {
    let (_profile, store) = open_store();
    GitVaneToolServer::new(authority, executor, audit, waiting_calls(&store))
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

    fn run_clock(&self) -> &Arc<RunClock> {
        self.base.run_clock()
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
        "rmcp = { version = \"=3.12.1\", default-features = false, features = [\"server\"] }"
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
async fn a_client_of_a_newer_protocol_revision_is_served() {
    let meta = json!({"io.modelcontextprotocol/clientCapabilities":{},
        "io.modelcontextprotocol/clientInfo":{"name":"antigravity-client","version":"v1.0.0"},
        "io.modelcontextprotocol/protocolVersion":"2026-07-28"});
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            json!({"jsonrpc":"2.0","id":0,"method":"server/discover","params":{"_meta":meta}}),
            init("2025-11-25"),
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
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[1]["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
    assert_eq!(replies[2]["result"]["tools"][0]["name"], "commit_diff");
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
async fn wrong_arguments_are_refused_with_the_names_the_tool_takes() {
    let channel = FakeChannel::new(
        run(),
        vm(),
        wire(&[
            hello(run(), FENCE, VM_ID, NONCE),
            init(MCP_PROTOCOL_VERSION),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"commit_diff","arguments":{"oid":"guessed-value"}}}),
        ]),
    );
    let observed = channel.clone();
    let authority = FakeAuthority::new(ToolDecision::Allowed);
    server(authority, FakeExecutor::default(), FakeAudit::default())
        .serve_bounded_channel(channel, grant(vec![GitVaneTool::CommitDiff]))
        .await
        .unwrap();
    assert_eq!(
        observed.replies().await[1]["result"]["content"][0]["text"],
        "invalid arguments: commit_diff requires path (string), may take none"
    );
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
        waiting_calls(&open_store().1),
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
        waiting_calls(&open_store().1),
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
async fn a_tool_missing_from_the_grant_is_denied_even_if_the_authority_allows_it() {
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
    assert_eq!(*authority.calls.lock().await, [GitVaneTool::CommitDiff]);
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
    GitVaneToolServer::new(
        FakeAuthority::new(ToolDecision::Allowed),
        LargeExecutor,
        audit.clone(),
        waiting_calls(&open_store().1),
    )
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
