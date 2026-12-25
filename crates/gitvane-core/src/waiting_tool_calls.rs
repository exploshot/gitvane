use crate::run_host::{RunHost, RunOwner};
use futures_util::future::join_all;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_tooling::{ToolCallAnswer, ToolCallAnswerer, WaitingToolCall};
use std::sync::Arc;
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::agent_runs::RunServices;

enum ToolCallHost {
    Here(Arc<RunServices>),
    Elsewhere(Arc<RunHost>),
}

pub struct HostedToolCall {
    pub call: WaitingToolCall,
    host: ToolCallHost,
}

impl HostedToolCall {
    pub(crate) fn elsewhere(call: WaitingToolCall, host: Arc<RunHost>) -> Self {
        Self { call, host: ToolCallHost::Elsewhere(host) }
    }

    pub fn hosted_here(&self) -> bool {
        matches!(self.host, ToolCallHost::Here(_))
    }

    pub async fn answer(self, approve: bool, by: ToolCallAnswerer) -> Result<()> {
        self.send(approve, by, None).await
    }

    pub async fn answer_from_phone(self, approve: bool, device: String) -> Result<()> {
        self.send(approve, ToolCallAnswerer::Phone, Some(device)).await
    }

    async fn send(self, approve: bool, by: ToolCallAnswerer, device: Option<String>) -> Result<()> {
        let WaitingToolCall { call_id, argument_sha256, .. } = self.call;
        let answer = ToolCallAnswer { call_id, argument_sha256, approve, by, device };
        match self.host {
            ToolCallHost::Here(services) => services.waiting_tool_calls().answer(answer).await,
            ToolCallHost::Elsewhere(host) => {
                host.agent_run(AgentRunOperation::AnswerToolCall(answer)).await.map(drop)
            }
        }
    }
}

pub fn calls_waiting_here_for_companion(
    services: &Arc<RunServices>,
) -> Result<Vec<HostedToolCall>> {
    let calls = services.waiting_tool_calls().list_for_companion()?;
    Ok(calls
        .into_iter()
        .map(|call| HostedToolCall { call, host: ToolCallHost::Here(Arc::clone(services)) })
        .collect())
}

pub fn calls_waiting_here(services: &Arc<RunServices>) -> Result<Vec<HostedToolCall>> {
    let calls = services.waiting_tool_calls().list()?;
    Ok(calls
        .into_iter()
        .map(|call| HostedToolCall { call, host: ToolCallHost::Here(Arc::clone(services)) })
        .collect())
}

pub async fn calls_waiting_elsewhere(owners: &[Arc<RunOwner>]) -> Vec<HostedToolCall> {
    read_elsewhere(owners, false).await
}

pub async fn companion_calls_waiting_elsewhere(owners: &[Arc<RunOwner>]) -> Vec<HostedToolCall> {
    read_elsewhere(owners, true).await
}

async fn read_elsewhere(owners: &[Arc<RunOwner>], companion: bool) -> Vec<HostedToolCall> {
    let asked = join_all(owners.iter().map(|owner| async move {
        if companion {
            owner.companion_waiting_tool_calls().await
        } else {
            owner.waiting_tool_calls().await
        }
    }))
    .await;
    let mut waiting = Vec::new();
    for answered in asked {
        match answered {
            Ok(calls) => waiting.extend(calls),
            Err(error) => {
                tracing::warn!(code = error.code(), "waiting tool calls of a run host are unknown");
            }
        }
    }
    waiting
}

pub fn shown_call(
    waiting: Vec<HostedToolCall>,
    call_id: &str,
    argument_sha256: &str,
) -> Result<HostedToolCall> {
    waiting
        .into_iter()
        .find(|held| held.call.call_id == call_id && held.call.argument_sha256 == argument_sha256)
        .ok_or(Error::AgentTooling { reason: AgentToolingRejection::CallNotWaiting })
}
