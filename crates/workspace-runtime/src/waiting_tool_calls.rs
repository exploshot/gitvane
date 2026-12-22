use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, TOOL_CALL_WAIT, ToolCallAnswer, ToolCallInput, WaitingToolCall,
    redact_tool_text_credentials,
};
use shared_types::text_safety::sanitize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

pub const MAX_SHOWN_ARGUMENT_CHARACTERS: usize = 2000;
const MAX_WAITING_CALLS_PER_RUN: usize = 8;
const CALL_ID_BYTES: usize = 16;
const ARGUMENTS_FIELD: &str = "arguments";
const LINE_BREAK: &str = "\n";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn not_waiting() -> Error {
    rejected(AgentToolingRejection::CallNotWaiting)
}

fn now_ms() -> Result<i64> {
    crate::unix_millis::now().map_err(|_| rejected(AgentToolingRejection::StaleGrant))
}

fn argument_digest(input: &ToolCallInput) -> Result<String> {
    let bytes =
        serde_json::to_vec(input).map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn shown_arguments(input: &ToolCallInput) -> Result<(String, bool)> {
    let written = serde_json::to_value(input)
        .and_then(|call: Value| serde_json::to_string_pretty(&call[ARGUMENTS_FIELD]))
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    let safe = written
        .lines()
        .map(|line| sanitize(&redact_tool_text_credentials(line)))
        .collect::<Vec<_>>()
        .join(LINE_BREAK);
    let shown = safe.chars().take(MAX_SHOWN_ARGUMENT_CHARACTERS).collect::<String>();
    let shortened = shown.len() < safe.len();
    Ok((shown, shortened))
}

pub struct ToolCallPermit {
    run_id: AgentRunId,
    fence: u64,
    tool: GitVaneTool,
    argument_sha256: String,
}

impl ToolCallPermit {
    pub fn covers(&self, grant: &RunToolGrant, input: &ToolCallInput) -> Result<bool> {
        Ok(self.run_id == grant.run_id()
            && self.fence == grant.fence()
            && self.tool == input.tool()
            && self.argument_sha256 == argument_digest(input)?)
    }
}

pub enum CallAnswer {
    Approved(ToolCallPermit),
    Denied,
    Unanswered,
    Pending,
}

struct HeldCall {
    call: WaitingToolCall,
    reply: oneshot::Sender<Option<ToolCallPermit>>,
}

#[derive(Default)]
pub struct WaitingToolCalls(watch::Sender<BTreeMap<String, HeldCall>>);

impl WaitingToolCalls {
    pub fn list(&self) -> Result<Vec<WaitingToolCall>> {
        let now = now_ms()?;
        let mut calls = self
            .0
            .borrow()
            .values()
            .filter(|held| now < held.call.deadline_ms)
            .map(|held| held.call.clone())
            .collect::<Vec<_>>();
        calls.sort_by_key(|call| call.asked_at_ms);
        Ok(calls)
    }

    pub fn register(
        self: &Arc<Self>,
        grant: &RunToolGrant,
        sequence: u64,
        input: &ToolCallInput,
    ) -> Result<CallWait> {
        let asked_at_ms = now_ms()?;
        let wait_ms = i64::try_from(TOOL_CALL_WAIT.as_millis())
            .map_err(|_| rejected(AgentToolingRejection::LimitExceeded))?;
        let deadline_ms = grant.expires_at_ms().min(asked_at_ms.saturating_add(wait_ms));
        let call_id = crate::random_hex::random_hex::<CALL_ID_BYTES>()
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        let (arguments, arguments_shortened) = shown_arguments(input)?;
        let call = WaitingToolCall {
            call_id: call_id.clone(),
            run_id: grant.run_id(),
            fence: grant.fence(),
            sequence,
            tool: input.tool(),
            argument_sha256: argument_digest(input)?,
            arguments,
            arguments_shortened,
            asked_at_ms,
            deadline_ms,
        };
        let (reply, answer) = oneshot::channel();
        let held = self.0.send_if_modified(|calls| {
            let of_run = calls.values().filter(|held| held.call.run_id == call.run_id).count();
            let free = of_run < MAX_WAITING_CALLS_PER_RUN;
            if free {
                calls.insert(call_id.clone(), HeldCall { call, reply });
            }
            free
        });
        if !held {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        Ok(CallWait {
            calls: Arc::clone(self),
            call_id,
            answer,
            ends: Instant::now() + TOOL_CALL_WAIT,
            deadline_ms,
        })
    }

    pub fn answer(&self, answer: &ToolCallAnswer) -> Result<()> {
        let now = now_ms()?;
        let mut taken = None;
        self.0.send_if_modified(|calls| {
            let waits = calls.get(&answer.call_id).is_some_and(|held| {
                held.call.argument_sha256 == answer.argument_sha256 && now < held.call.deadline_ms
            });
            if waits {
                taken = calls.remove(&answer.call_id);
            }
            waits
        });
        let HeldCall { call, reply } = taken.ok_or_else(not_waiting)?;
        let permit = answer.approve.then_some(ToolCallPermit {
            run_id: call.run_id,
            fence: call.fence,
            tool: call.tool,
            argument_sha256: call.argument_sha256,
        });
        reply.send(permit).map_err(|_| not_waiting())
    }
}

pub struct CallWait {
    calls: Arc<WaitingToolCalls>,
    call_id: String,
    answer: oneshot::Receiver<Option<ToolCallPermit>>,
    ends: Instant,
    deadline_ms: i64,
}

impl CallWait {
    pub async fn answer_within(&mut self, limit: Duration) -> Result<CallAnswer> {
        let limit = limit.min(self.ends.saturating_duration_since(Instant::now()));
        let answered = match tokio::time::timeout(limit, &mut self.answer).await {
            Ok(answered) => answered.ok(),
            Err(_) if Instant::now() < self.ends && now_ms()? < self.deadline_ms => {
                return Ok(CallAnswer::Pending);
            }
            Err(_) => {
                self.answer.close();
                self.answer.try_recv().ok()
            }
        };
        Ok(match answered {
            Some(Some(permit)) => CallAnswer::Approved(permit),
            Some(None) => CallAnswer::Denied,
            None => CallAnswer::Unanswered,
        })
    }
}

impl Drop for CallWait {
    fn drop(&mut self) {
        self.calls.0.send_if_modified(|calls| calls.remove(&self.call_id).is_some());
    }
}
