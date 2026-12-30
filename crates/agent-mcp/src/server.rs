use crate::elapsed_milliseconds::elapsed_milliseconds;
use crate::inbox::{BusDoorbell, doorbell_message};
use crate::relay::{
    RelayAuthenticator, RelayChannel, RelayExitSignal, RelayReader, RelayResponseBuffer,
    RelaySender,
};
use crate::rpc::success as json_rpc_success;
use agents::microvm::protocol::HOST_NONCE_BYTES;
use agents::microvm::session::McpHostChannel;
use agents::{RepositoryLeaseFence, RunClock};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientJsonRpcMessage, ClientRequest,
    ContentBlock, Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
    ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{QuitReason, RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde::de::{
    Deserialize, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::BusMcpTool;
use shared_types::agent_tooling::{
    GitVaneTool, MAX_TOOL_CALL_ELAPSED_MS, MAX_TOOL_IDENTIFIER_BYTES, MAX_TOOL_PAYLOAD_BYTES,
    RunToolGrant, ToolCallAnswerer, ToolCallInput, ToolCallOutput, ToolCallRecord,
    ToolCallRecordInput, ToolDecision, ToolDecisionSource,
};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{MAX_TOOL_CALLS_PER_RUN, SqlStore, append_tool_call, list_tool_calls};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf};
use tokio::sync::{Mutex, mpsc, watch};
use workspace_runtime::agent_tooling::{HOST_TOOL_SERVER, RunTooling, ToolingSource};
use workspace_runtime::waiting_tool_calls::{CallAnswer, ToolCallPermit, WaitingToolCalls};

pub use shared_types::agent_bus::MCP_SERVER_NAME;
pub const MCP_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const UNKNOWN_TOOL: &str = "unknown_tool";
const INVALID_ARGUMENTS: &str = "invalid arguments";
const NO_ARGUMENTS: &str = "none";
const CALL_DENIED: &str = "tool call denied";
const CALL_ANSWERER_UNAVAILABLE: &str =
    "tool call denied: the phone can no longer answer and no other answerer is available";
const CALL_NOT_ANSWERED: &str = "tool call denied: nobody answered in time. \
    Every further call of this tool in this run is denied at once. Go on without it and say \
    what is left to do; a new run asks again.";
const CALL_DENIED_BY_USER: &str = "tool call denied by the user. \
    The same call with the same arguments is denied at once in this run.";
const CALL_REJECTED: &str = "tool result rejected";
const TOOL_CALL_METHOD: &str = "tools/call";
const CANCELLED_METHOD: &str = "notifications/cancelled";
const BATCH_REFUSED: &str = "batch_refused";
const INBOUND_LINE_REJECTED: &str = "inbound_line_rejected";
const HELLO_LINE_REJECTED: &str = "hello_line_rejected";
const INITIAL_AUDIT_ELAPSED_MS: u64 = 0;
const WAIT_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const TOOL_DESCRIPTION: &str = "GitVane tool";
pub const CODE_NOTE_TOOL: &str = "code_note_write";
const CODE_NOTE_DESCRIPTION: &str = "Add a note to a file of this repository, with line and \
    endLine for a part of it, or change or remove a note this run added, by its id. People see \
    the note marked as written by an agent.";
const ASKING_TOOL_DESCRIPTION: &str = "GitVane tool. The user has to approve every call; it can \
    take 30 minutes and is denied without an answer, so call it only when the task needs it.";
const NEEDS_USER_APPROVAL: ToolDecision =
    ToolDecision::Denied { source: ToolDecisionSource::UserApproval };
pub const MAX_RAW_MESSAGE_DEPTH: usize = 32;

struct RawMessage {
    ambiguous: bool,
    id: Option<Value>,
}

#[derive(Default)]
struct RawObservation {
    methods: Vec<String>,
    names: Vec<String>,
}

struct RawValue {
    value: Value,
    ambiguous: bool,
}

struct RawValueSeed<'a> {
    depth: usize,
    observation: &'a RefCell<RawObservation>,
    in_params: bool,
}

struct RawMessageSeed<'a> {
    observation: &'a RefCell<RawObservation>,
}

impl<'de> DeserializeSeed<'de> for RawMessageSeed<'_> {
    type Value = RawMessage;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        struct RawMessageVisitor<'a> {
            observation: &'a RefCell<RawObservation>,
        }

        impl<'de> Visitor<'de> for RawMessageVisitor<'_> {
            type Value = RawMessage;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a JSON-RPC object")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut seen = HashSet::new();
                let mut message = RawMessage { ambiguous: false, id: None };
                while let Some(key) = map.next_key::<String>()? {
                    let duplicate = !seen.insert(key.clone());
                    message.ambiguous |= duplicate;
                    let value = map.next_value_seed(RawValueSeed {
                        depth: 1,
                        observation: self.observation,
                        in_params: key == "params",
                    })?;
                    message.ambiguous |= value.ambiguous;
                    match key.as_str() {
                        "method" => {
                            if let Some(method) = value.value.as_str() {
                                self.observation.borrow_mut().methods.push(method.to_owned());
                            }
                        }
                        "id" => {
                            if duplicate || value.ambiguous {
                                message.id = None;
                            } else {
                                message.id = Some(value.value);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(message)
            }
        }

        deserializer.deserialize_any(RawMessageVisitor { observation: self.observation })
    }
}

impl<'de> DeserializeSeed<'de> for RawValueSeed<'_> {
    type Value = RawValue;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        if self.depth > MAX_RAW_MESSAGE_DEPTH {
            IgnoredAny::deserialize(deserializer)?;
            return Ok(RawValue { value: Value::Null, ambiguous: true });
        }

        struct RawValueVisitor<'a> {
            depth: usize,
            observation: &'a RefCell<RawObservation>,
            in_params: bool,
        }

        impl<'de> Visitor<'de> for RawValueVisitor<'_> {
            type Value = RawValue;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut seen = HashSet::new();
                let mut ambiguous = false;
                let mut values = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    ambiguous |= !seen.insert(key.clone());
                    let value = map.next_value_seed(RawValueSeed {
                        depth: self.depth + 1,
                        observation: self.observation,
                        in_params: false,
                    })?;
                    ambiguous |= value.ambiguous;
                    if self.in_params
                        && key == "name"
                        && let Some(name) = value.value.as_str()
                    {
                        self.observation.borrow_mut().names.push(name.to_owned());
                    }
                    values.insert(key, value.value);
                }
                Ok(RawValue { value: Value::Object(values), ambiguous })
            }

            fn visit_seq<S: SeqAccess<'de>>(
                self,
                mut sequence: S,
            ) -> std::result::Result<Self::Value, S::Error> {
                let mut values = Vec::new();
                let mut ambiguous = false;
                while let Some(value) = sequence.next_element_seed(RawValueSeed {
                    depth: self.depth + 1,
                    observation: self.observation,
                    in_params: false,
                })? {
                    ambiguous |= value.ambiguous;
                    values.push(value.value);
                }
                Ok(RawValue { value: Value::Array(values), ambiguous })
            }

            fn visit_bool<E: serde::de::Error>(
                self,
                value: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::Bool(value), ambiguous: false })
            }

            fn visit_i64<E: serde::de::Error>(
                self,
                value: i64,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::from(value), ambiguous: false })
            }

            fn visit_u64<E: serde::de::Error>(
                self,
                value: u64,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::from(value), ambiguous: false })
            }

            fn visit_f64<E: serde::de::Error>(
                self,
                value: f64,
            ) -> std::result::Result<Self::Value, E> {
                let number = serde_json::Number::from_f64(value)
                    .ok_or_else(|| E::custom("non-finite JSON number"))?;
                Ok(RawValue { value: Value::Number(number), ambiguous: false })
            }

            fn visit_str<E: serde::de::Error>(
                self,
                value: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::String(value.to_owned()), ambiguous: false })
            }

            fn visit_string<E: serde::de::Error>(
                self,
                value: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::String(value), ambiguous: false })
            }

            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(RawValue { value: Value::Null, ambiguous: false })
            }
        }

        deserializer.deserialize_any(RawValueVisitor {
            depth: self.depth,
            observation: self.observation,
            in_params: self.in_params,
        })
    }
}

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn now_ms() -> Result<i64> {
    workspace_runtime::unix_millis::now().map_err(|_| rejected(AgentToolingRejection::StaleGrant))
}

fn named_bus_tool(name: &str) -> Option<BusMcpTool> {
    BusMcpTool::ALL.into_iter().find(|tool| tool.name() == name)
}

fn bus_schema(tool: BusMcpTool) -> serde_json::Map<String, Value> {
    let mut properties = serde_json::Map::new();
    for field in tool.required_arguments().iter().chain(tool.optional_arguments()) {
        let kind = BusMcpTool::argument_type(field);
        properties.insert((*field).to_owned(), json!({"type":kind}));
    }
    if tool == BusMcpTool::MessageSend {
        properties.insert("parent_message_id".to_owned(), json!({"type":["string","null"]}));
    }
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("required".to_owned(), json!(tool.required_arguments()));
    schema.insert("additionalProperties".to_owned(), json!(false));
    schema
}

fn listed_arguments<'a>(
    schema: &serde_json::Map<String, Value>,
    names: impl Iterator<Item = &'a str>,
) -> String {
    let listed = names
        .map(|name| match schema["properties"][name]["type"].as_str() {
            Some(kind) => format!("{name} ({kind})"),
            None => name.to_owned(),
        })
        .collect::<Vec<_>>();
    if listed.is_empty() { NO_ARGUMENTS.to_owned() } else { listed.join(", ") }
}

fn invalid_arguments(tool: &str, schema: &serde_json::Map<String, Value>) -> String {
    let required = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let optional = schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(serde_json::Map::keys)
        .map(String::as_str)
        .filter(|name| !required.contains(name));
    let optional = listed_arguments(schema, optional);
    let required = listed_arguments(schema, required.iter().copied());
    format!("{INVALID_ARGUMENTS}: {tool} requires {required}, may take {optional}")
}

#[derive(Clone, Copy)]
enum ExtraTool {
    Bus(BusMcpTool),
    CodeNote,
}

fn extra_tool(name: &str) -> Option<ExtraTool> {
    match name {
        CODE_NOTE_TOOL => Some(ExtraTool::CodeNote),
        _ => named_bus_tool(name).map(ExtraTool::Bus),
    }
}

fn note_schema() -> serde_json::Map<String, Value> {
    let mut properties = serde_json::Map::new();
    properties
        .insert("action".to_owned(), json!({"type":"string","enum":["add","change","remove"]}));
    for field in ["path", "text", "id"] {
        properties.insert(field.to_owned(), json!({"type":"string"}));
    }
    for field in ["line", "endLine"] {
        properties.insert(field.to_owned(), json!({"type":"integer"}));
    }
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("required".to_owned(), json!(["action"]));
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    schema
}

fn schema(tool: GitVaneTool) -> serde_json::Map<String, Value> {
    let (required, optional): (&[&str], &[&str]) = match tool {
        GitVaneTool::RepositoryStatus => (&[], &[]),
        GitVaneTool::CommitDiff => (&["path"], &[]),
        GitVaneTool::ReviewSuggestionDraft => (&["path", "expectedBaseOid", "body"], &[]),
        GitVaneTool::CommitProposal => (&["expectedBaseOid", "message"], &[]),
        GitVaneTool::ConflictProposal => (&["path", "expectedBaseOid", "resolution"], &[]),
        GitVaneTool::TeamDocumentEdge => (&["document", "from", "to", "edit"], &[]),
        GitVaneTool::CodeGrep => (&["pattern"], &["path"]),
        GitVaneTool::CodeTree => (&[], &["path"]),
        GitVaneTool::BlobRead => (&["blobOid", "path"], &["lineRange"]),
        GitVaneTool::CodeSearch => (&["query"], &[]),
    };
    let properties = required
        .iter()
        .chain(optional)
        .map(|field| {
            let kind = if *field == "lineRange" { "object" } else { "string" };
            ((*field).to_owned(), json!({"type":kind}))
        })
        .collect::<serde_json::Map<String, Value>>();
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("required".to_owned(), json!(required));
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    schema
}

fn mcp_error(error: Error) -> ErrorData {
    ErrorData::internal_error(error.to_string(), None)
}

pub trait ToolAuthority: Send + Sync {
    fn authorize(
        &self,
        grant: &RunToolGrant,
        fence: RepositoryLeaseFence,
        tool: GitVaneTool,
        now_ms: i64,
    ) -> impl Future<Output = Result<ToolDecision>> + Send;
}

pub struct RunToolAuthorization<S> {
    tooling: Arc<RunTooling<S>>,
    effective: EffectiveConfiguration,
}

impl<S: ToolingSource> RunToolAuthorization<S> {
    pub fn new(tooling: Arc<RunTooling<S>>, effective: EffectiveConfiguration) -> Self {
        Self { tooling, effective }
    }
}

impl<S: ToolingSource> ToolAuthority for RunToolAuthorization<S> {
    async fn authorize(
        &self,
        grant: &RunToolGrant,
        fence: RepositoryLeaseFence,
        tool: GitVaneTool,
        now_ms: i64,
    ) -> Result<ToolDecision> {
        self.tooling.authorize_tool_name(grant, fence, &self.effective, tool, now_ms).await
    }
}

pub trait ToolAudit: Send + Sync {
    fn append(&self, record: &ToolCallRecord) -> impl Future<Output = Result<()>> + Send;

    fn recorded(
        &self,
        run_id: AgentRunId,
    ) -> impl Future<Output = Result<Vec<ToolCallRecord>>> + Send;
}

impl ToolAudit for SqlStore {
    async fn append(&self, record: &ToolCallRecord) -> Result<()> {
        append_tool_call(self, record).await
    }

    async fn recorded(&self, run_id: AgentRunId) -> Result<Vec<ToolCallRecord>> {
        list_tool_calls(self, &run_id).await
    }
}

impl ToolAudit for Arc<SqlStore> {
    async fn append(&self, record: &ToolCallRecord) -> Result<()> {
        append_tool_call(self, record).await
    }

    async fn recorded(&self, run_id: AgentRunId) -> Result<Vec<ToolCallRecord>> {
        list_tool_calls(self, &run_id).await
    }
}

pub trait ToolExecutor: Send + Sync {
    fn execute(
        &self,
        grant: &RunToolGrant,
        input: ToolCallInput,
    ) -> impl Future<Output = Result<ToolCallOutput>> + Send;

    fn execute_once(
        &self,
        grant: &RunToolGrant,
        input: ToolCallInput,
        permit: ToolCallPermit,
    ) -> impl Future<Output = Result<ToolCallOutput>> + Send {
        let _ = (grant, input, permit);
        async { Err(rejected(AgentToolingRejection::Denied)) }
    }

    fn authorize_bus(
        &self,
        grant: &RunToolGrant,
        tool: BusMcpTool,
    ) -> impl Future<Output = Result<bool>> + Send {
        let _ = (grant, tool);
        async { Ok(false) }
    }

    fn authorize_note(&self, grant: &RunToolGrant) -> impl Future<Output = Result<bool>> + Send {
        let _ = grant;
        async { Ok(false) }
    }

    fn execute_note(
        &self,
        grant: &RunToolGrant,
        arguments: Value,
    ) -> impl Future<Output = Result<Value>> + Send {
        let _ = (grant, arguments);
        async { Err(rejected(AgentToolingRejection::Denied)) }
    }

    fn execute_bus(
        &self,
        grant: &RunToolGrant,
        tool: BusMcpTool,
        arguments: Value,
    ) -> impl Future<Output = Result<Value>> + Send {
        let _ = (grant, tool, arguments);
        async { Err(rejected(AgentToolingRejection::Denied)) }
    }

    fn bus_doorbell(
        &self,
        grant: &RunToolGrant,
    ) -> impl Future<Output = Result<Option<BusDoorbell>>> + Send {
        let _ = grant;
        async { Ok(None) }
    }
}

pub struct GitVaneToolServer<A, E, U> {
    authority: Arc<A>,
    executor: Arc<E>,
    audit: Arc<U>,
    waiting: Arc<WaitingToolCalls>,
    authenticator: RelayAuthenticator,
}

#[derive(Default)]
struct AskedCalls {
    used_once: Vec<GitVaneTool>,
    unanswered: Vec<GitVaneTool>,
    denied: Vec<ToolCallInput>,
}

impl AskedCalls {
    fn may_ask_for(&self, grant: &RunToolGrant, tool: GitVaneTool) -> bool {
        !grant.approved_tools().contains(&tool) && grant.may_ask_for(&self.used_once, tool)
    }

    fn refusal(&self, grant: &RunToolGrant, input: &ToolCallInput) -> Option<&'static str> {
        if self.unanswered.contains(&input.tool()) {
            Some(CALL_NOT_ANSWERED)
        } else if self.denied.contains(input) {
            Some(CALL_DENIED_BY_USER)
        } else {
            (!self.may_ask_for(grant, input.tool())).then_some(CALL_DENIED)
        }
    }
}

enum UserDecision {
    Permitted(ToolCallPermit, ToolCallAnswerer),
    Denied(ToolCallAnswerer),
    Unanswered,
    Refused(&'static str),
}

struct AskingCalls(watch::Sender<Option<Vec<Value>>>);

impl AskingCalls {
    fn new() -> Self {
        Self(watch::Sender::new(Some(Vec::new())))
    }

    fn holds(open: Option<&Vec<Value>>, id: &Value) -> bool {
        open.is_some_and(|ids| ids.contains(id))
    }

    fn begin<'a>(&'a self, id: &'a Value) -> AskingCall<'a> {
        self.0.send_modify(|open| {
            if let Some(ids) = open {
                ids.push(id.clone());
            }
        });
        AskingCall { calls: self, id }
    }

    fn contains(&self, id: &Value) -> bool {
        Self::holds(self.0.borrow().as_ref(), id)
    }

    fn give_up(&self, id: &Value) {
        self.0.send_modify(|open| {
            if let Some(ids) = open {
                ids.retain(|held| held != id);
            }
        });
    }

    async fn until(&self, id: &Value, asking: bool) {
        let mut changes = self.0.subscribe();
        let ended =
            changes.wait_for(|open| Self::holds(open.as_ref(), id) == asking).await.is_err();
        if ended {
            std::future::pending::<()>().await;
        }
    }
}

struct AskingCall<'a> {
    calls: &'a AskingCalls,
    id: &'a Value,
}

impl AskingCall<'_> {
    async fn given_up(&self) {
        self.calls.until(self.id, false).await;
    }
}

impl Drop for AskingCall<'_> {
    fn drop(&mut self) {
        self.calls.give_up(self.id);
    }
}

struct OpenConnection<'a>(&'a AskingCalls);

impl Drop for OpenConnection<'_> {
    fn drop(&mut self) {
        self.0.0.send_replace(None);
    }
}

struct RunHandler<A, E, U> {
    authority: Arc<A>,
    executor: Arc<E>,
    audit: Arc<U>,
    waiting: Arc<WaitingToolCalls>,
    asked: Mutex<AskedCalls>,
    asking: AskingCalls,
    clock: Arc<RunClock>,
    grant: RunToolGrant,
    fence: RepositoryLeaseFence,
    sequence: AtomicU64,
}

struct AbortBridge(tokio::task::JoinHandle<Result<()>>);

impl Drop for AbortBridge {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<A: ToolAuthority + 'static, E: ToolExecutor + 'static, U: ToolAudit + 'static>
    GitVaneToolServer<A, E, U>
{
    pub fn new(authority: A, executor: E, audit: U, waiting: Arc<WaitingToolCalls>) -> Self {
        Self {
            authority: Arc::new(authority),
            executor: Arc::new(executor),
            audit: Arc::new(audit),
            waiting,
            authenticator: RelayAuthenticator::new(),
        }
    }

    pub async fn serve(&self, channel: McpHostChannel, grant: RunToolGrant) -> Result<()> {
        self.serve_channel(channel, grant).await
    }

    pub async fn serve_with_relay_exit<C: RelayChannel + 'static>(
        &self,
        channel: C,
        grant: RunToolGrant,
        relay_exited: Arc<RelayExitSignal>,
    ) -> Result<()> {
        self.serve_channel_inner(channel, grant, Some(relay_exited)).await
    }

    pub async fn serve_channel<C: RelayChannel + 'static>(
        &self,
        channel: C,
        grant: RunToolGrant,
    ) -> Result<()> {
        self.serve_channel_inner(channel, grant, None).await
    }

    async fn serve_channel_inner<C: RelayChannel + 'static>(
        &self,
        channel: C,
        grant: RunToolGrant,
        relay_exited: Option<Arc<RelayExitSignal>>,
    ) -> Result<()> {
        let vm_id = channel.peer_session_id().clone();
        let nonce = channel.peer_nonce();
        let clock = Arc::clone(channel.run_clock());
        let reader = RelayReader::new(channel).with_exit_signal(relay_exited);
        let closer = reader.sender();
        let served = match RepositoryLeaseFence::new(grant.fence()) {
            Ok(fence) => self.serve_reader(reader, grant, fence, vm_id, nonce, clock).await,
            Err(_) => Err(rejected(AgentToolingRejection::StaleGrant)),
        };
        served.and(closer.shutdown())
    }

    async fn serve_reader<C: RelayChannel + 'static>(
        &self,
        mut reader: RelayReader<C>,
        grant: RunToolGrant,
        fence: RepositoryLeaseFence,
        vm_id: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        clock: Arc<RunClock>,
    ) -> Result<()> {
        let recorded = self.audit.recorded(grant.run_id()).await?;
        let last_sequence = recorded.iter().map(ToolCallRecord::sequence).fold(0, u64::max);
        let used_once = recorded
            .iter()
            .filter(|record| record.decision().approved_once())
            .filter_map(|record| GitVaneTool::from_wire_name(record.tool()))
            .collect();
        let handler = Arc::new(RunHandler {
            authority: Arc::clone(&self.authority),
            executor: Arc::clone(&self.executor),
            audit: Arc::clone(&self.audit),
            waiting: Arc::clone(&self.waiting),
            asked: Mutex::new(AskedCalls { used_once, ..AskedCalls::default() }),
            asking: AskingCalls::new(),
            clock,
            grant,
            fence,
            sequence: AtomicU64::new(last_sequence),
        });
        if let Err(error) = self
            .authenticator
            .authenticate_relay(&mut reader, handler.grant.run_id(), fence, &vm_id, nonce)
            .await
        {
            if let Some(evidence) = reader.take_rejection_evidence() {
                handler.audit_malformed(Some(HELLO_LINE_REJECTED), &evidence, false).await?;
            }
            return Err(error);
        }
        let doorbell = self.executor.bus_doorbell(&handler.grant).await?;
        let doorbell_sender = reader.sender();
        let doorbells = async move {
            if let Some(mut doorbell) = doorbell {
                loop {
                    if doorbell.changed().await?.is_none() {
                        break;
                    }
                    let message = serde_json::to_vec(&doorbell_message())
                        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
                    doorbell_sender.send(&message).await?;
                }
            }
            std::future::pending::<Result<()>>().await
        };
        let (server_stream, bridge_stream) = tokio::io::duplex(crate::relay::MAX_RELAY_LINE_BYTES);
        let (read, write) = tokio::io::split(server_stream);
        let mut bridge =
            AbortBridge(tokio::spawn(bridge_relay(reader, bridge_stream, Arc::clone(&handler))));
        let server = async {
            let running = rmcp::serve_server(handler, (read, write))
                .await
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            let reason = running
                .waiting()
                .await
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            match reason {
                QuitReason::Closed => Ok(()),
                _ => Err(rejected(AgentToolingRejection::ProtocolRejected)),
            }
        };
        tokio::pin!(server);
        tokio::pin!(doorbells);
        tokio::select! {
            biased;
            doorbell_result = &mut doorbells => {
                doorbell_result?;
                server.await
            }
            bridge_result = &mut bridge.0 => {
                bridge_result.map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))??;
                server.await
            }
            server_result = &mut server => {
                if let Err(error) = server_result {
                    bridge.0.abort();
                    return Err(error);
                }
                (&mut bridge.0).await.map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?
            }
        }
    }
}

async fn bridge_relay<C: RelayChannel, A: ToolAuthority, E: ToolExecutor, U: ToolAudit>(
    mut reader: RelayReader<C>,
    stream: DuplexStream,
    handler: Arc<RunHandler<A, E, U>>,
) -> Result<()> {
    let (from_server, mut to_server) = tokio::io::split(stream);
    let response_sender = reader.sender();
    let request_sender = reader.sender();
    let (response_id_sender, mut response_id_receiver) = mpsc::unbounded_channel();
    let requests = async {
        let connection = OpenConnection(&handler.asking);
        loop {
            let line = match reader.line().await {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(error) => {
                    if let Some(evidence) = reader.take_rejection_evidence() {
                        handler
                            .audit_malformed(Some(INBOUND_LINE_REJECTED), &evidence, false)
                            .await?;
                    }
                    return Err(error);
                }
            };
            if line.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'[') {
                handler.audit_malformed(Some(BATCH_REFUSED), &line, false).await?;
                continue;
            }
            let observation = RefCell::new(RawObservation::default());
            let mut deserializer = serde_json::Deserializer::from_slice(&line);
            let raw = RawMessageSeed { observation: &observation }.deserialize(&mut deserializer);
            let raw = match raw {
                Ok(raw) if deserializer.end().is_ok() => Some(raw),
                _ => None,
            };
            let observed = observation.into_inner();
            let Some(raw) = raw else {
                handler.audit_malformed(None, &line, true).await?;
                continue;
            };
            let tool_call = observed.methods.iter().any(|method| method == TOOL_CALL_METHOD);
            if raw.ambiguous {
                let result = handler.audit_malformed(None, &line, true).await?;
                if tool_call && let Some(id) = raw.id {
                    send_rejection(&request_sender, id, result).await?;
                }
                continue;
            }
            let decoded = serde_json::from_slice::<ClientJsonRpcMessage>(&line);
            let typed_call = matches!(
                &decoded,
                Ok(ClientJsonRpcMessage::Request(message))
                    if matches!(&message.request, ClientRequest::CallToolRequest(_))
            );
            if tool_call && !typed_call {
                if let Some(name) = observed.names.first().filter(|name| valid_tool_name(name)) {
                    handler.audit_attempt(name, &line).await?;
                }
                let result = handler
                    .audit_malformed(observed.names.first().map(String::as_str), &line, false)
                    .await?;
                if let Some(id) = raw.id {
                    send_rejection(&request_sender, id, result).await?;
                }
                continue;
            }
            let expected_id = match decoded {
                Ok(ClientJsonRpcMessage::Request(message)) => Some(
                    serde_json::to_value(&message.id)
                        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?,
                ),
                Ok(ClientJsonRpcMessage::Notification(_)) => {
                    if let Some(id) = cancelled_request(&line)? {
                        handler.asking.give_up(&id);
                    }
                    None
                }
                Ok(ClientJsonRpcMessage::Response(_) | ClientJsonRpcMessage::Error(_)) => None,
                Err(_) => {
                    handler.audit_malformed(None, &line, true).await?;
                    continue;
                }
            };
            if expected_id.as_ref().is_some_and(|id| handler.asking.contains(id)) {
                handler.audit_malformed(None, &line, false).await?;
                continue;
            }
            to_server
                .write_all(&line)
                .await
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            to_server
                .write_all(b"\n")
                .await
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            if let Some(expected_id) = expected_id {
                let answered = async {
                    loop {
                        let reply_id = response_id_receiver
                            .recv()
                            .await
                            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
                        if reply_id == expected_id {
                            return Ok::<(), Error>(());
                        }
                    }
                };
                let limit = Duration::from_millis(MAX_TOOL_CALL_ELAPSED_MS);
                tokio::select! {
                    answered = tokio::time::timeout(limit, answered) => {
                        answered.map_err(|_| rejected(AgentToolingRejection::TimedOut))??;
                    }
                    () = handler.asking.until(&expected_id, true) => {}
                }
            }
        }
        drop(connection);
        to_server.shutdown().await.map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))
    };
    tokio::try_join!(
        requests,
        forward_responses(from_server, response_sender, response_id_sender)
    )?;
    Ok(())
}

fn cancelled_request(line: &[u8]) -> Result<Option<Value>> {
    let message: Value = serde_json::from_slice(line)
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    Ok((message["method"] == CANCELLED_METHOD).then(|| message["params"]["requestId"].clone()))
}

async fn send_rejection<C: RelayChannel>(
    sender: &RelaySender<C>,
    id: Value,
    result: CallToolResult,
) -> Result<()> {
    let response = serde_json::to_vec(
        &json_rpc_success(id, result)
            .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?,
    )
    .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
    sender.send(&response).await
}

async fn forward_responses<C: RelayChannel>(
    mut from_server: ReadHalf<DuplexStream>,
    sender: RelaySender<C>,
    response_ids: mpsc::UnboundedSender<Value>,
) -> Result<()> {
    let mut output = RelayResponseBuffer::new();
    let mut chunk = [0; crate::relay::RELAY_READ_BYTES];
    loop {
        let count = from_server
            .read(&mut chunk)
            .await
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        if count == 0 {
            return if output.is_empty() {
                Ok(())
            } else {
                Err(rejected(AgentToolingRejection::ProtocolRejected))
            };
        }
        for byte in &chunk[..count] {
            if let Some(line) = output.push(*byte)? {
                let response: Value = serde_json::from_slice(&line)
                    .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
                sender.send(&line).await?;
                if (response.get("result").is_some() || response.get("error").is_some())
                    && let Some(id) = response.get("id")
                {
                    response_ids
                        .send(id.clone())
                        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
                }
            }
        }
    }
}

impl<A: ToolAuthority, E: ToolExecutor, U: ToolAudit> RunHandler<A, E, U> {
    fn next_sequence(&self) -> Result<u64> {
        let sequence = self
            .sequence
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| value.checked_add(1))
            .map_err(|_| rejected(AgentToolingRejection::LimitExceeded))?
            + 1;
        if sequence > MAX_TOOL_CALLS_PER_RUN as u64 {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        Ok(sequence)
    }

    async fn audit_attempt(&self, name: &str, raw: &[u8]) -> Result<()> {
        let attempt = ToolCallRecord::new(ToolCallRecordInput {
            run_id: self.grant.run_id(),
            fence: self.fence.get(),
            sequence: self.next_sequence()?,
            server: HOST_TOOL_SERVER.to_owned(),
            tool: name.to_owned(),
            decision: ToolDecision::Attempted,
            argument_sha256: format!("{:x}", Sha256::digest(raw)),
            result_sha256: None,
            elapsed_ms: INITIAL_AUDIT_ELAPSED_MS,
        })?;
        self.audit.append(&attempt).await
    }

    async fn audit_malformed(
        &self,
        name: Option<&str>,
        raw: &[u8],
        ambiguous: bool,
    ) -> Result<CallToolResult> {
        let _activity = self.clock.tool_call();
        let start = Instant::now();
        let sequence = self.next_sequence()?;
        let name = name.filter(|name| !ambiguous && valid_tool_name(name));
        let name = match name {
            Some(name) => name,
            None => UNKNOWN_TOOL,
        };
        let mut refused = INVALID_ARGUMENTS.to_owned();
        let authorized = match GitVaneTool::from_wire_name(name) {
            Some(tool)
                if !ambiguous
                    && raw.len() <= MAX_TOOL_PAYLOAD_BYTES
                    && self.grant.approved_tools().contains(&tool) =>
            {
                self.authority.authorize(&self.grant, self.fence, tool, now_ms()?).await.map(
                    |decision| match decision {
                        ToolDecision::Allowed => {
                            refused = invalid_arguments(name, &schema(tool));
                            ToolDecision::Denied { source: ToolDecisionSource::Validation }
                        }
                        denied => denied,
                    },
                )
            }
            _ if !ambiguous
                && raw.len() <= MAX_TOOL_PAYLOAD_BYTES
                && named_bus_tool(name).is_some() =>
            {
                let bus_tool = named_bus_tool(name)
                    .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
                self.executor.authorize_bus(&self.grant, bus_tool).await.map(|allowed| {
                    let source = if allowed {
                        refused = invalid_arguments(name, &bus_schema(bus_tool));
                        ToolDecisionSource::Validation
                    } else {
                        ToolDecisionSource::Broker
                    };
                    ToolDecision::Denied { source }
                })
            }
            _ => Ok(ToolDecision::Denied { source: ToolDecisionSource::Validation }),
        };
        let decision = match authorized {
            Ok(decision) => decision,
            Err(error) => {
                self.audit_failed_call(
                    sequence,
                    name,
                    &format!("{:x}", Sha256::digest(raw)),
                    start,
                    ToolDecision::AuthorizationFailed,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        let text = if matches!(
            decision,
            ToolDecision::Denied { source: ToolDecisionSource::Validation }
        ) {
            refused
        } else {
            CALL_DENIED.to_owned()
        };
        let result = CallToolResult::error(vec![ContentBlock::text(text)]);
        let result_bytes = serde_json::to_vec(&result)
            .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
        let elapsed_ms = elapsed_milliseconds(start.elapsed().as_millis())?;
        let record = ToolCallRecord::new(ToolCallRecordInput {
            run_id: self.grant.run_id(),
            fence: self.fence.get(),
            sequence,
            server: HOST_TOOL_SERVER.to_owned(),
            tool: name.to_owned(),
            decision,
            argument_sha256: format!("{:x}", Sha256::digest(raw)),
            result_sha256: Some(format!("{:x}", Sha256::digest(&result_bytes))),
            elapsed_ms,
        })?;
        self.audit.append(&record).await?;
        Ok(result)
    }

    async fn audit_failed_call(
        &self,
        sequence: u64,
        name: &str,
        digest: &str,
        start: Instant,
        decision: ToolDecision,
        error: &Error,
    ) -> Result<()> {
        let elapsed_ms =
            elapsed_milliseconds(start.elapsed().as_millis())?.min(MAX_TOOL_CALL_ELAPSED_MS);
        let record = ToolCallRecord::new(ToolCallRecordInput {
            run_id: self.grant.run_id(),
            fence: self.fence.get(),
            sequence,
            server: HOST_TOOL_SERVER.to_owned(),
            tool: name.to_owned(),
            decision,
            argument_sha256: digest.to_owned(),
            result_sha256: Some(format!("{:x}", Sha256::digest(error.to_string().as_bytes()))),
            elapsed_ms,
        })?;
        self.audit.append(&record).await
    }

    async fn decide(&self, tool: GitVaneTool) -> Result<ToolDecision> {
        let decision = self.authority.authorize(&self.grant, self.fence, tool, now_ms()?).await?;
        if decision == ToolDecision::Allowed && !self.grant.approved_tools().contains(&tool) {
            return Ok(ToolDecision::Denied { source: ToolDecisionSource::Validation });
        }
        Ok(decision)
    }

    async fn may_ask_for(&self, tool: GitVaneTool) -> bool {
        self.asked.lock().await.may_ask_for(&self.grant, tool)
    }

    async fn refusal(&self, input: &ToolCallInput) -> Option<&'static str> {
        self.asked.lock().await.refusal(&self.grant, input)
    }

    async fn ask_user(
        &self,
        input: &ToolCallInput,
        sequence: u64,
        request_id: &Value,
        activity: &mut agents::RunCall,
    ) -> Result<UserDecision> {
        let tool = input.tool();
        if let Some(reason) = self.refusal(input).await {
            return Ok(UserDecision::Refused(reason));
        }
        let mut wait = self.waiting.register(&self.grant, sequence, input).await?;
        let _paused = activity.wait_for_user();
        let asking = self.asking.begin(request_id);
        loop {
            let answer = tokio::select! {
                biased;
                () = asking.given_up() => return Ok(UserDecision::Refused(CALL_DENIED)),
                answer = wait.answer_within(WAIT_CHECK_INTERVAL) => answer?,
            };
            match answer {
                CallAnswer::Approved(permit, by) => {
                    let mut asked = self.asked.lock().await;
                    if !asked.may_ask_for(&self.grant, tool) {
                        return Ok(UserDecision::Refused(CALL_DENIED));
                    }
                    asked.used_once.push(tool);
                    return Ok(UserDecision::Permitted(permit, by));
                }
                CallAnswer::Denied(by) => {
                    self.asked.lock().await.denied.push(input.clone());
                    return Ok(UserDecision::Denied(by));
                }
                CallAnswer::Unanswered => {
                    self.asked.lock().await.unanswered.push(tool);
                    return Ok(UserDecision::Unanswered);
                }
                CallAnswer::Unavailable => {
                    return Ok(UserDecision::Refused(CALL_ANSWERER_UNAVAILABLE));
                }
                CallAnswer::Pending => {}
            }
            if self.decide(tool).await? != NEEDS_USER_APPROVAL {
                return Ok(UserDecision::Refused(CALL_DENIED));
            }
            if let Some(reason) = self.refusal(input).await {
                return Ok(UserDecision::Refused(reason));
            }
        }
    }

    async fn call(
        &self,
        request: CallToolRequestParams,
        request_id: &rmcp::model::RequestId,
    ) -> Result<CallToolResult> {
        let mut activity = self.clock.tool_call();
        let start = Instant::now();
        let sequence = self.next_sequence()?;
        let name = request.name.as_ref();
        let raw = serde_json::to_vec(&request)
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        let digest = format!("{:x}", Sha256::digest(&raw));
        let valid_payload = raw.len() <= MAX_TOOL_PAYLOAD_BYTES;
        let audit_name = if valid_tool_name(name) { name } else { UNKNOWN_TOOL };
        let tool = GitVaneTool::from_wire_name(name);
        let extra = extra_tool(name);
        let outcome_sequence = self.next_sequence()?;
        let attempt_elapsed_ms = elapsed_milliseconds(start.elapsed().as_millis())?;
        let attempt = ToolCallRecord::new(ToolCallRecordInput {
            run_id: self.grant.run_id(),
            fence: self.fence.get(),
            sequence,
            server: HOST_TOOL_SERVER.to_owned(),
            tool: audit_name.to_owned(),
            decision: ToolDecision::Attempted,
            argument_sha256: digest.clone(),
            result_sha256: None,
            elapsed_ms: attempt_elapsed_ms,
        })?;
        self.audit.append(&attempt).await?;
        let mut failed_decision = ToolDecision::AuthorizationFailed;
        let outcome: Result<(ToolDecision, CallToolResult)> = async {
            let mut decision = match tool {
                Some(tool) if valid_payload => self.decide(tool).await?,
                None if valid_payload && extra.is_some() => {
                    let permitted = match extra {
                        Some(ExtraTool::Bus(bus_tool)) => {
                            self.executor.authorize_bus(&self.grant, bus_tool).await?
                        }
                        Some(ExtraTool::CodeNote) => {
                            self.executor.authorize_note(&self.grant).await?
                        }
                        None => false,
                    };
                    if permitted {
                        ToolDecision::Allowed
                    } else {
                        ToolDecision::Denied { source: ToolDecisionSource::Broker }
                    }
                }
                _ => ToolDecision::Denied { source: ToolDecisionSource::Validation },
            };
            let input = tool.map(|_| tool_call_input(&request));
            let mut permit = None;
            let mut refusal = CALL_DENIED;
            if decision == NEEDS_USER_APPROVAL
                && let Some(Ok(input)) = &input
            {
                let asking_id = serde_json::to_value(request_id)
                    .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
                match self.ask_user(input, sequence, &asking_id, &mut activity).await? {
                    UserDecision::Permitted(once, by) => {
                        permit = Some(once);
                        decision = ToolDecision::Answered { by, approved: true };
                    }
                    UserDecision::Denied(by) => {
                        refusal = CALL_DENIED_BY_USER;
                        decision = ToolDecision::Answered { by, approved: false };
                    }
                    UserDecision::Unanswered => {
                        refusal = CALL_NOT_ANSWERED;
                        decision = ToolDecision::Denied { source: ToolDecisionSource::Unanswered };
                    }
                    UserDecision::Refused(reason) => refusal = reason,
                }
            }
            failed_decision = decision;
            let result = if decision == ToolDecision::Allowed || decision.approved_once() {
                if let Some(extra) = extra {
                    let arguments = call_arguments(&request);
                    let executed = match extra {
                        ExtraTool::Bus(bus_tool) => {
                            self.executor.execute_bus(&self.grant, bus_tool, arguments).await
                        }
                        ExtraTool::CodeNote => {
                            self.executor.execute_note(&self.grant, arguments).await
                        }
                    };
                    let output = executed.inspect_err(|error| {
                        failed_decision = match error {
                            Error::AgentTooling { reason: AgentToolingRejection::Denied }
                            | Error::AgentBus {
                                reason: shared_errors::AgentBusRejection::GrantDenied,
                            } => ToolDecision::Denied { source: ToolDecisionSource::Broker },
                            Error::AgentBus {
                                reason:
                                    shared_errors::AgentBusRejection::InvalidReference
                                    | shared_errors::AgentBusRejection::InvalidBody
                                    | shared_errors::AgentBusRejection::BodyTooLarge,
                            }
                            | Error::TeamDocument { .. } => {
                                ToolDecision::Denied { source: ToolDecisionSource::Validation }
                            }
                            _ => ToolDecision::AuthorizationFailed,
                        };
                    })?;
                    let encoded = serde_json::to_string(&output)
                        .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
                    let result = CallToolResult::success(vec![ContentBlock::text(encoded)]);
                    if serialized_response_len(&result, request_id)?
                        >= crate::relay::MAX_RELAY_LINE_BYTES - 1
                    {
                        decision = ToolDecision::Denied { source: ToolDecisionSource::Validation };
                        CallToolResult::error(vec![ContentBlock::text(CALL_REJECTED)])
                    } else {
                        result
                    }
                } else {
                    match input {
                        Some(Ok(input)) => {
                            let executed = match permit {
                                Some(permit) => {
                                    self.executor.execute_once(&self.grant, input, permit).await
                                }
                                None => self.executor.execute(&self.grant, input).await,
                            };
                            let output = executed.inspect_err(|error| {
                                if matches!(
                                    error,
                                    Error::AgentTooling { reason: AgentToolingRejection::Denied }
                                ) {
                                    failed_decision =
                                        ToolDecision::Denied { source: ToolDecisionSource::Broker };
                                }
                            })?;
                            let encoded = serde_json::to_string(&output)
                                .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
                            let result = if output.is_error() {
                                CallToolResult::error(vec![ContentBlock::text(encoded)])
                            } else {
                                CallToolResult::success(vec![ContentBlock::text(encoded)])
                            };
                            if serialized_response_len(&result, request_id)?
                                >= crate::relay::MAX_RELAY_LINE_BYTES - 1
                            {
                                decision =
                                    ToolDecision::Denied { source: ToolDecisionSource::Validation };
                                CallToolResult::error(vec![ContentBlock::text(CALL_REJECTED)])
                            } else {
                                result
                            }
                        }
                        Some(Err(_)) | None => {
                            decision =
                                ToolDecision::Denied { source: ToolDecisionSource::Validation };
                            let text = match tool {
                                Some(tool) => invalid_arguments(tool.wire_name(), &schema(tool)),
                                None => INVALID_ARGUMENTS.to_owned(),
                            };
                            CallToolResult::error(vec![ContentBlock::text(text)])
                        }
                    }
                }
            } else {
                CallToolResult::error(vec![ContentBlock::text(refusal)])
            };
            Ok((decision, result))
        }
        .await;
        let (decision, result) = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.audit_failed_call(
                    outcome_sequence,
                    audit_name,
                    &digest,
                    start,
                    failed_decision,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        let completion = (|| -> Result<(String, u64)> {
            let result_bytes = serde_json::to_vec(&result)
                .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
            let elapsed_ms = elapsed_milliseconds(start.elapsed().as_millis())?;
            if elapsed_ms > MAX_TOOL_CALL_ELAPSED_MS {
                return Err(rejected(AgentToolingRejection::LimitExceeded));
            }
            Ok((format!("{:x}", Sha256::digest(&result_bytes)), elapsed_ms))
        })();
        let (result_digest, elapsed_ms) = match completion {
            Ok(completion) => completion,
            Err(error) => {
                self.audit_failed_call(
                    outcome_sequence,
                    audit_name,
                    &digest,
                    start,
                    decision,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        let record = ToolCallRecord::new(ToolCallRecordInput {
            run_id: self.grant.run_id(),
            fence: self.fence.get(),
            sequence: outcome_sequence,
            server: HOST_TOOL_SERVER.to_owned(),
            tool: audit_name.to_owned(),
            decision,
            argument_sha256: digest,
            result_sha256: Some(result_digest),
            elapsed_ms,
        })?;
        self.audit.append(&record).await?;
        Ok(result)
    }
}

fn call_arguments(request: &CallToolRequestParams) -> Value {
    match &request.arguments {
        Some(arguments) => json!(arguments),
        None => json!({}),
    }
}

fn tool_call_input(request: &CallToolRequestParams) -> serde_json::Result<ToolCallInput> {
    serde_json::from_value(json!({"name": request.name, "arguments": call_arguments(request)}))
}

fn valid_tool_name(name: &str) -> bool {
    name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.len() <= MAX_TOOL_IDENTIFIER_BYTES
}

fn serialized_response_len(result: &CallToolResult, id: &rmcp::model::RequestId) -> Result<usize> {
    serde_json::to_vec(
        &json_rpc_success(id, result)
            .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?,
    )
    .map(|bytes| bytes.len())
    .map_err(|_| rejected(AgentToolingRejection::RejectedResult))
}

impl<A: ToolAuthority + 'static, E: ToolExecutor + 'static, U: ToolAudit + 'static> ServerHandler
    for RunHandler<A, E, U>
{
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder().enable_tools().enable_tool_list_changed().build(),
        )
        .with_protocol_version(ProtocolVersion::V_2025_06_18)
        .with_server_info(Implementation::new(MCP_SERVER_NAME, MCP_SERVER_VERSION))
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2025_06_18])
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        let mut tools = Vec::new();
        for tool in GitVaneTool::ALL {
            let description = match self.decide(tool).await.map_err(mcp_error)? {
                ToolDecision::Allowed => TOOL_DESCRIPTION,
                NEEDS_USER_APPROVAL if self.may_ask_for(tool).await => ASKING_TOOL_DESCRIPTION,
                ToolDecision::Denied { source: ToolDecisionSource::RunFence } => break,
                _ => continue,
            };
            tools.push(Tool::new(tool.wire_name(), description, schema(tool)));
        }
        for tool in BusMcpTool::ALL {
            if self.executor.authorize_bus(&self.grant, tool).await.map_err(mcp_error)? {
                tools.push(Tool::new(tool.name(), "GitVane inbox tool", bus_schema(tool)));
            }
        }
        if self.executor.authorize_note(&self.grant).await.map_err(mcp_error)? {
            tools.push(Tool::new(CODE_NOTE_TOOL, CODE_NOTE_DESCRIPTION, note_schema()));
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        self.call(request, &context.id).await.map(Into::into).map_err(mcp_error)
    }
}
