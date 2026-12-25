use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, TOOL_CALL_WAIT, ToolCallAnswer, ToolCallAnswerer, ToolCallInput,
    WaitingToolCall, redact_tool_text_credentials, tool_text_credential_cut,
};
use shared_types::text_safety::sanitize;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

pub const MAX_SHOWN_ARGUMENT_CHARACTERS: usize = 2000;
const MAX_WAITING_CALLS_PER_RUN: usize = 8;
const CALL_ID_BYTES: usize = 16;
const ARGUMENTS_FIELD: &str = "arguments";
const LINE_BREAK: &str = "\n";
const ANSWERER_CHECK_INTERVAL: Duration = Duration::from_secs(1);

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

fn shown_arguments(input: &ToolCallInput) -> Result<(String, usize)> {
    let written = serde_json::to_value(input)
        .and_then(|call: Value| serde_json::to_string_pretty(&call[ARGUMENTS_FIELD]))
        .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
    let mut hidden = 0;
    let mut lines = Vec::new();
    for line in written.lines() {
        if let Some(cut) = tool_text_credential_cut(line) {
            hidden += line[cut..].chars().count();
        }
        lines.push(sanitize(&redact_tool_text_credentials(line)));
    }
    let safe = lines.join(LINE_BREAK);
    let shown = safe.chars().take(MAX_SHOWN_ARGUMENT_CHARACTERS).collect::<String>();
    hidden += safe.chars().count() - shown.chars().count();
    Ok((shown, hidden))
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
    Approved(ToolCallPermit, ToolCallAnswerer),
    Denied(ToolCallAnswerer),
    Unanswered,
    Unavailable,
    Pending,
}

struct HeldCall {
    call: WaitingToolCall,
    reply: oneshot::Sender<CallAnswer>,
    phone_dependent: bool,
    desktop: bool,
}

#[derive(Default)]
struct Calls {
    waiting: BTreeMap<String, HeldCall>,
    phone_available: bool,
}

#[derive(Default)]
pub struct WaitingToolCalls(watch::Sender<Calls>, Option<Weak<store::SqlStore>>);

impl WaitingToolCalls {
    pub fn observing(store: &Arc<store::SqlStore>) -> Result<Arc<Self>> {
        let calls = Arc::new(Self(watch::Sender::default(), Some(Arc::downgrade(store))));
        let weak_calls = Arc::downgrade(&calls);
        let weak_store = Arc::downgrade(store);
        store.observe_companion_rights(move || {
            if let (Some(calls), Some(store)) = (weak_calls.upgrade(), weak_store.upgrade()) {
                calls.refresh_phones(&store)?;
            }
            Ok(())
        })?;
        calls.refresh_phones(store)?;
        Ok(calls)
    }

    fn refresh_phones(&self, store: &store::SqlStore) -> Result<()> {
        let mut outcome = Ok(());
        self.0.send_modify(|calls| {
            let phones = store::list_companion_devices(store);
            let phones = match phones {
                Ok(phones) => phones,
                Err(error) => {
                    outcome = Err(error);
                    return;
                }
            };
            let available = phones.into_iter().any(|phone| {
                phone
                    .capabilities
                    .contains(&shared_types::companion::CompanionCapability::DecideToolCalls)
            });
            calls.phone_available = available;
            let mut retained = BTreeMap::new();
            for (id, mut held) in std::mem::take(&mut calls.waiting) {
                if available {
                    held.phone_dependent = true;
                }
                if held.phone_dependent && !held.desktop && !available {
                    let _ = held.reply.send(CallAnswer::Unavailable);
                } else {
                    retained.insert(id, held);
                }
            }
            calls.waiting = retained;
        });
        outcome
    }

    pub fn list(&self) -> Result<Vec<WaitingToolCall>> {
        let calls = self.list_for_companion()?;
        self.shown_on_desktop(&calls);
        Ok(calls)
    }

    pub fn shown_on_desktop(&self, shown: &[WaitingToolCall]) {
        self.0.send_modify(|calls| {
            for held in calls.waiting.values_mut() {
                if shown.iter().any(|call| call.call_id == held.call.call_id) {
                    held.desktop = true;
                }
            }
        });
    }

    pub fn list_for_companion(&self) -> Result<Vec<WaitingToolCall>> {
        let now = now_ms()?;
        let mut calls = self
            .0
            .borrow()
            .waiting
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
        let rights = match &self.1 {
            Some(store) => {
                let store =
                    store.upgrade().ok_or_else(|| rejected(AgentToolingRejection::StaleGrant))?;
                let changes = store.profile_change_feed();
                Some(PhoneRights { store, changes })
            }
            None => None,
        };
        if let Some(rights) = &rights {
            self.refresh_phones(&rights.store)?;
        }
        let asked_at_ms = now_ms()?;
        let wait_ms = i64::try_from(TOOL_CALL_WAIT.as_millis())
            .map_err(|_| rejected(AgentToolingRejection::LimitExceeded))?;
        let deadline_ms = grant.expires_at_ms().min(asked_at_ms.saturating_add(wait_ms));
        let call_id = crate::random_hex::random_hex::<CALL_ID_BYTES>()
            .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))?;
        let (arguments, hidden_characters) = shown_arguments(input)?;
        let call = WaitingToolCall {
            call_id: call_id.clone(),
            run_id: grant.run_id(),
            fence: grant.fence(),
            sequence,
            tool: input.tool(),
            argument_sha256: argument_digest(input)?,
            arguments,
            hidden_characters,
            asked_at_ms,
            deadline_ms,
        };
        let (reply, answer) = oneshot::channel();
        let held = self.0.send_if_modified(|calls| {
            let of_run =
                calls.waiting.values().filter(|held| held.call.run_id == call.run_id).count();
            let free = of_run < MAX_WAITING_CALLS_PER_RUN;
            if free {
                let phone_dependent = calls.phone_available;
                calls.waiting.insert(
                    call_id.clone(),
                    HeldCall { call, reply, phone_dependent, desktop: false },
                );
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
            rights,
        })
    }

    pub fn answer(&self, answer: &ToolCallAnswer) -> Result<()> {
        let now = now_ms()?;
        let mut taken = None;
        self.0.send_if_modified(|calls| {
            let waits = calls.waiting.get(&answer.call_id).is_some_and(|held| {
                held.call.argument_sha256 == answer.argument_sha256 && now < held.call.deadline_ms
            });
            if waits {
                taken = calls.waiting.remove(&answer.call_id);
            }
            waits
        });
        let HeldCall { call, reply, .. } = taken.ok_or_else(not_waiting)?;
        let permit = answer.approve.then_some(ToolCallPermit {
            run_id: call.run_id,
            fence: call.fence,
            tool: call.tool,
            argument_sha256: call.argument_sha256,
        });
        let decision = match permit {
            Some(permit) => CallAnswer::Approved(permit, answer.by),
            None => CallAnswer::Denied(answer.by),
        };
        reply.send(decision).map_err(|_| not_waiting())
    }
}

struct PhoneRights {
    store: Arc<store::SqlStore>,
    changes: store::ProfileChangeFeed,
}

pub struct CallWait {
    calls: Arc<WaitingToolCalls>,
    call_id: String,
    answer: oneshot::Receiver<CallAnswer>,
    ends: Instant,
    deadline_ms: i64,
    rights: Option<PhoneRights>,
}

impl CallWait {
    async fn receive(&mut self) -> Result<Option<CallAnswer>> {
        loop {
            tokio::select! {
                answered = &mut self.answer => return Ok(answered.ok()),
                changed = async {
                    match &mut self.rights {
                        Some(rights) => {
                            rights.changes.changed_within(ANSWERER_CHECK_INTERVAL).await?;
                            self.calls.refresh_phones(&rights.store)?;
                            Ok(())
                        }
                        None => std::future::pending::<Result<()>>().await,
                    }
                } => changed?,
            }
        }
    }

    pub async fn answer_within(&mut self, limit: Duration) -> Result<CallAnswer> {
        if let Some(rights) = &self.rights {
            self.calls.refresh_phones(&rights.store)?;
        }
        let limit = limit.min(self.ends.saturating_duration_since(Instant::now()));
        let answered = match tokio::time::timeout(limit, self.receive()).await {
            Ok(answered) => answered?,
            Err(_) if Instant::now() < self.ends && now_ms()? < self.deadline_ms => {
                return Ok(CallAnswer::Pending);
            }
            Err(_) => {
                self.answer.close();
                self.answer.try_recv().ok()
            }
        };
        Ok(match answered {
            Some(answer) => answer,
            None => CallAnswer::Unanswered,
        })
    }
}

impl Drop for CallWait {
    fn drop(&mut self) {
        self.calls.0.send_if_modified(|calls| calls.waiting.remove(&self.call_id).is_some());
    }
}
