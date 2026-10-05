use crate::relay::{RelayAuthenticator, RelayChannel, RelayReader};
use agents::RepositoryLeaseFence;
use agents::microvm::session::McpHostChannel;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_tooling::{
    GitVaneTool, MAX_TOOL_IDENTIFIER_BYTES, MAX_TOOL_PAYLOAD_BYTES, RunToolGrant, ToolCallInput,
    ToolCallOutput, ToolCallRecord, ToolDecision, ToolDecisionSource,
};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use store::{MAX_TOOL_CALLS_PER_RUN, SqlStore, append_tool_call};
use workspace_runtime::agent_tooling::{HOST_TOOL_SERVER, RunTooling, ToolingSource};

pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
pub const MCP_SERVER_NAME: &str = "gitvane";
pub const MCP_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const UNKNOWN_TOOL: &str = "unknown_tool";
const JSON_RPC_VERSION: &str = "2.0";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| rejected(AgentToolingRejection::StaleGrant))
}

fn tool_name(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => "repository_status",
        GitVaneTool::CommitDiff => "commit_diff",
        GitVaneTool::ReviewSuggestionDraft => "review_suggestion_draft",
        GitVaneTool::CommitProposal => "commit_proposal",
        GitVaneTool::ConflictProposal => "conflict_proposal",
    }
}

fn named_tool(name: &str) -> Option<GitVaneTool> {
    match name {
        "repository_status" => Some(GitVaneTool::RepositoryStatus),
        "commit_diff" => Some(GitVaneTool::CommitDiff),
        "review_suggestion_draft" => Some(GitVaneTool::ReviewSuggestionDraft),
        "commit_proposal" => Some(GitVaneTool::CommitProposal),
        "conflict_proposal" => Some(GitVaneTool::ConflictProposal),
        _ => None,
    }
}

fn schema(tool: GitVaneTool) -> Value {
    let fields: &[&str] = match tool {
        GitVaneTool::RepositoryStatus => &[],
        GitVaneTool::CommitDiff => &["path"],
        GitVaneTool::ReviewSuggestionDraft => &["path", "expectedBaseOid", "body"],
        GitVaneTool::CommitProposal => &["expectedBaseOid", "message"],
        GitVaneTool::ConflictProposal => &["path", "expectedBaseOid", "resolution"],
    };
    let properties = fields
        .iter()
        .map(|field| ((*field).to_owned(), json!({"type":"string"})))
        .collect::<serde_json::Map<String, Value>>();
    json!({"type":"object","properties":properties,"required":fields,"additionalProperties":false})
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()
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
}

impl ToolAudit for SqlStore {
    async fn append(&self, record: &ToolCallRecord) -> Result<()> {
        append_tool_call(self, record).await
    }
}

pub trait ToolExecutor: Send + Sync {
    fn execute(&self, input: ToolCallInput) -> impl Future<Output = Result<ToolCallOutput>> + Send;
}

pub struct GitVaneToolServer<A, E, U> {
    authority: A,
    executor: E,
    audit: U,
    authenticator: RelayAuthenticator,
}

impl<A: ToolAuthority, E: ToolExecutor, U: ToolAudit> GitVaneToolServer<A, E, U> {
    pub fn new(authority: A, executor: E, audit: U) -> Self {
        Self { authority, executor, audit, authenticator: RelayAuthenticator::new() }
    }

    pub async fn serve(&self, channel: McpHostChannel, grant: RunToolGrant) -> Result<()> {
        self.serve_channel(channel, grant).await
    }

    pub async fn serve_channel<C: RelayChannel>(
        &self,
        channel: C,
        grant: RunToolGrant,
    ) -> Result<()> {
        let fence = RepositoryLeaseFence::new(grant.fence())
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        let vm_id = channel.peer_session_id().clone();
        let nonce = channel.peer_nonce();
        let mut reader = RelayReader::new(channel);
        let context = self
            .authenticator
            .authenticate_relay(&mut reader, grant.run_id(), fence, &vm_id, nonce)
            .await?;
        let initialize = reader
            .line()
            .await?
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        let request: Value = serde_json::from_slice(&initialize)
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        if request.get("jsonrpc").and_then(Value::as_str) != Some(JSON_RPC_VERSION)
            || request.get("method").and_then(Value::as_str) != Some("initialize")
            || request.pointer("/params/protocolVersion").and_then(Value::as_str)
                != Some(MCP_PROTOCOL_VERSION)
            || !request.get("id").is_some_and(valid_id)
        {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        reader
            .send(
                &serde_json::to_vec(&json!({
                    "jsonrpc": JSON_RPC_VERSION,
                    "id": request["id"],
                    "result": {
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": MCP_SERVER_NAME, "version": MCP_SERVER_VERSION}
                    }
                }))
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?,
            )
            .await?;
        let mut sequence = 0_u64;
        while let Some(line) = reader.line().await? {
            let request: Value = serde_json::from_slice(&line)
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
            if request.get("jsonrpc").and_then(Value::as_str) != Some(JSON_RPC_VERSION) {
                return Err(rejected(AgentToolingRejection::ProtocolRejected));
            }
            if request.get("method").and_then(Value::as_str) == Some("notifications/initialized")
                && request.get("id").is_none()
            {
                continue;
            }
            let id = request
                .get("id")
                .filter(|id| valid_id(id))
                .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
            let result = match request.get("method").and_then(Value::as_str) {
                Some("tools/list") => {
                    let mut tools = Vec::new();
                    for tool in grant.approved_tools().iter().copied() {
                        if self.authority.authorize(&grant, context.fence, tool, now_ms()?).await?
                            == ToolDecision::Allowed
                        {
                            tools.push(json!({
                                "name": tool_name(tool), "inputSchema": schema(tool)
                            }));
                        }
                    }
                    json!({"tools":tools})
                }
                Some("tools/call") => {
                    sequence = sequence
                        .checked_add(1)
                        .ok_or_else(|| rejected(AgentToolingRejection::LimitExceeded))?;
                    if sequence > MAX_TOOL_CALLS_PER_RUN as u64 {
                        return Err(rejected(AgentToolingRejection::LimitExceeded));
                    }
                    self.call(&grant, context.fence, sequence, request.get("params")).await?
                }
                _ => return Err(rejected(AgentToolingRejection::ProtocolRejected)),
            };
            reader
                .send(
                    &serde_json::to_vec(
                        &json!({"jsonrpc":JSON_RPC_VERSION,"id":id,"result":result}),
                    )
                    .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?,
                )
                .await?;
        }
        Ok(())
    }

    async fn call(
        &self,
        grant: &RunToolGrant,
        fence: RepositoryLeaseFence,
        sequence: u64,
        params: Option<&Value>,
    ) -> Result<Value> {
        let params = params.ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| rejected(AgentToolingRejection::ProtocolRejected))?;
        let raw = serde_json::to_vec(params)
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        if raw.len() > MAX_TOOL_PAYLOAD_BYTES {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        let argument_digest = format!("{:x}", Sha256::digest(&raw));
        let tool = named_tool(name);
        let mut decision = match tool {
            Some(tool) => self.authority.authorize(grant, fence, tool, now_ms()?).await?,
            None => ToolDecision::Denied { source: ToolDecisionSource::Validation },
        };
        let result = if decision == ToolDecision::Allowed {
            let input: std::result::Result<ToolCallInput, _> = serde_json::from_value(json!({
                "name": name, "arguments": params.get("arguments")
            }));
            match input {
                Ok(input) => {
                    let output = self.executor.execute(input).await?;
                    let encoded = serde_json::to_string(&output)
                        .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
                    json!({"content":[{"type":"text","text":encoded}],"isError":output.is_error()})
                }
                Err(_) => {
                    decision = ToolDecision::Denied { source: ToolDecisionSource::Validation };
                    json!({"content":[{"type":"text","text":"invalid arguments"}],"isError":true})
                }
            }
        } else {
            json!({"content":[{"type":"text","text":"tool call denied"}],"isError":true})
        };
        let result_bytes = serde_json::to_vec(&result)
            .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
        let record = ToolCallRecord::new(
            grant.run_id(),
            fence.get(),
            sequence,
            HOST_TOOL_SERVER.to_owned(),
            if name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && name.len() <= MAX_TOOL_IDENTIFIER_BYTES
            {
                name.to_owned()
            } else {
                UNKNOWN_TOOL.to_owned()
            },
            decision,
            argument_digest,
            Some(format!("{:x}", Sha256::digest(&result_bytes))),
            0,
        )?;
        self.audit.append(&record).await?;
        Ok(result)
    }
}
