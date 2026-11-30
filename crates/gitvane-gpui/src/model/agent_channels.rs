use gpui::SharedString;
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusConversationEntry, BusDeliveryId, BusDeliverySummary, BusMailbox, BusMessageKind,
    BusPrincipalId, BusPrincipalKind, BusProvenance, MailboxMode,
};
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrantPreview, ToolApprovalScope, ToolCallRecord, ToolDecision,
    ToolingConfigurationStatus,
};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;

use super::{ConsequenceView, Inspection, ManagementConfirmation, RunFact};

pub const DETAIL_TAB_BUS: &str = "bus";
pub const DETAIL_TAB_TOOLING: &str = "tooling";

pub struct RunBusSnapshot {
    pub mailboxes: Vec<BusMailbox>,
    pub conversation: Vec<BusConversationEntry>,
    pub held: Vec<(BusPrincipalId, Vec<BusDeliverySummary>)>,
}

pub struct RunToolingSnapshot {
    pub status: ToolingConfigurationStatus,
    pub calls: Vec<ToolCallRecord>,
}

#[derive(Debug, Clone)]
pub enum ChannelAction {
    SendSteer,
    SetMode(BusPrincipalId, MailboxMode),
    Release(BusPrincipalId, BusDeliveryId),
    PreviewGrant,
    ToggleTool(GitVaneTool),
    ApproveGrant,
    SetScope(ToolApprovalScope),
    SetActivation { server_id: String, digest: String, active: bool },
    ConfirmPending,
    DismissPending,
}

pub struct BusRow {
    pub sender: String,
    pub kind: &'static str,
    pub body: String,
    pub state: Option<&'static str>,
    pub from_you: bool,
}

pub struct MailboxRow {
    pub principal: BusPrincipalId,
    pub label: String,
    pub mode: MailboxMode,
}

pub struct HeldRow {
    pub principal: BusPrincipalId,
    pub delivery: BusDeliveryId,
    pub label: String,
}

pub struct ToolChoice {
    pub tool: GitVaneTool,
    pub label: &'static str,
    pub decision: &'static str,
    pub allowed: bool,
    pub selected: bool,
}

pub struct ServerRow {
    pub server_id: String,
    pub label: String,
    pub digest: String,
    pub state: &'static str,
    pub tone: BadgeTone,
    pub active: bool,
    pub toggleable: bool,
}

pub struct CallRow {
    pub headline: String,
    pub detail: String,
}

pub struct Channel<T> {
    state: Option<Inspection<T>>,
    loading: Option<AgentRunId>,
}

impl<T> Default for Channel<T> {
    fn default() -> Self {
        Self { state: None, loading: None }
    }
}

impl<T> Channel<T> {
    pub fn begin(&mut self, run: AgentRunId) -> Option<bool> {
        if self.loading.is_some() {
            return None;
        }
        self.loading = Some(run);
        Some(self.state.is_none())
    }

    fn fail(&mut self, current: Option<AgentRunId>) {
        if self.loading.take() == current && !matches!(self.state, Some(Inspection::Ready(_))) {
            self.state = Some(Inspection::Failed);
        }
    }

    fn ready(&self) -> Option<&T> {
        match &self.state {
            Some(Inspection::Ready(value)) => Some(value),
            Some(Inspection::Inspecting | Inspection::Failed) | None => None,
        }
    }
}

#[derive(Default)]
pub struct AgentChannelsModel {
    run: Option<AgentRunId>,
    pub bus: Channel<Option<RunBusSnapshot>>,
    pub tooling: Channel<RunToolingSnapshot>,
    live: bool,
    pending: Option<ChannelAction>,
    preview: Option<RunToolGrantPreview>,
    selected_tools: Vec<GitVaneTool>,
    draft: String,
    draft_key: String,
    sending: Option<AgentRunId>,
}

pub const MAILBOX_MODES: [MailboxMode; 3] =
    [MailboxMode::Accept, MailboxMode::Hold, MailboxMode::Refuse];

pub const APPROVAL_SCOPES: [ToolApprovalScope; 3] =
    [ToolApprovalScope::PerRun, ToolApprovalScope::PerRepository, ToolApprovalScope::Global];

const STEER_KEY_PREFIX: &str = "gui-steer";

fn labelled(label: &str, value: &str) -> SharedString {
    format!("{label}{}{value}", copy::AGENT_CHANNELS_LABEL_SEPARATOR).into()
}

impl AgentChannelsModel {
    pub fn open(&mut self, run: AgentRunId) {
        let previous = self.run.replace(run);
        if previous == Some(run) {
            return;
        }
        self.bus.state = None;
        self.tooling.state = None;
        self.live = false;
        self.pending = None;
        self.preview = None;
        self.selected_tools.clear();
        self.sending = None;
        if previous.is_some() {
            self.draft.clear();
        }
    }

    pub fn fail_bus(&mut self) {
        self.bus.fail(self.run);
    }

    pub fn fail_tooling(&mut self) {
        self.tooling.fail(self.run);
    }

    pub fn apply_bus(&mut self, run: AgentRunId, snapshot: Option<RunBusSnapshot>) {
        self.bus.loading = None;
        if self.run == Some(run) {
            self.bus.state = Some(Inspection::Ready(snapshot));
        }
    }

    pub fn apply_tooling(&mut self, run: AgentRunId, live: bool, snapshot: RunToolingSnapshot) {
        self.tooling.loading = None;
        if self.run == Some(run) {
            self.live = live;
            self.tooling.state = Some(Inspection::Ready(snapshot));
        }
    }

    pub fn tooling_loaded(&self) -> bool {
        self.tooling.ready().is_some()
    }

    pub fn tooling_failed(&self) -> bool {
        matches!(self.tooling.state, Some(Inspection::Failed))
    }

    pub fn live(&self) -> bool {
        self.live
    }

    pub fn apply_preview(&mut self, run: AgentRunId, preview: RunToolGrantPreview) {
        if self.run == Some(run) {
            self.selected_tools.clear();
            self.preview = Some(preview);
        }
    }

    pub fn bus_unavailable(&self) -> bool {
        self.bus.ready().is_some_and(Option::is_none)
    }

    pub fn set_draft(&mut self, draft: String) {
        if draft != self.draft {
            self.draft_key =
                format!("{STEER_KEY_PREFIX}-{}", chrono::Utc::now().timestamp_micros());
            self.draft = draft;
        }
    }

    pub fn draft(&self) -> &str {
        &self.draft
    }

    pub fn draft_ready(&self) -> bool {
        self.sending.is_none()
            && !self.draft.trim().is_empty()
            && !self.agent_principals().is_empty()
    }

    fn snapshot(&self) -> Option<&RunBusSnapshot> {
        self.bus.ready().and_then(Option::as_ref)
    }

    fn agent_principals(&self) -> Vec<BusPrincipalId> {
        self.snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.mailboxes)
            .filter(|mailbox| mailbox.kind != BusPrincipalKind::Human)
            .map(|mailbox| mailbox.principal_id.clone())
            .collect()
    }

    pub fn begin_steer(&mut self) -> Option<(Vec<BusPrincipalId>, String, String)> {
        let recipients = self.agent_principals();
        let body = self.draft.trim().to_owned();
        if self.sending.is_some() || recipients.is_empty() || body.is_empty() {
            return None;
        }
        self.sending = self.run;
        Some((recipients, body, self.draft_key.clone()))
    }

    pub fn steer_sent(&mut self, run: AgentRunId) {
        if self.sending.take() == Some(run) {
            self.draft.clear();
        }
    }

    pub fn steer_failed(&mut self) {
        self.sending = None;
    }

    pub fn request(&mut self, action: ChannelAction) -> Option<ChannelAction> {
        let persistent = match &action {
            ChannelAction::ApproveGrant => self.scope() != Some(ToolApprovalScope::PerRun),
            ChannelAction::SetScope(scope) => *scope != ToolApprovalScope::PerRun,
            ChannelAction::SetActivation { active, .. } => *active,
            _ => false,
        };
        if persistent {
            self.pending = Some(action);
            None
        } else {
            Some(action)
        }
    }

    pub fn confirm(&mut self) -> Option<ChannelAction> {
        self.pending.take()
    }

    pub fn dismiss(&mut self) {
        self.pending = None;
    }

    pub fn confirmation(&self) -> Option<(ManagementConfirmation, ConsequenceView)> {
        let (warning, confirm, subject, lines): (_, _, String, Vec<SharedString>) = match self
            .pending
            .as_ref()?
        {
            ChannelAction::ApproveGrant => (
                copy::AGENT_TOOLING_CONFIRM_APPROVE_WARNING,
                copy::AGENT_TOOLING_APPROVE_CONFIRM,
                self.selected_tools
                    .iter()
                    .map(|tool| copy::tooling_tool(*tool))
                    .collect::<Vec<_>>()
                    .join(copy::AGENT_CHANNELS_LIST_SEPARATOR),
                self.scope()
                    .map(|scope| labelled(copy::AGENT_TOOLING_SCOPE, copy::tooling_scope(scope)))
                    .into_iter()
                    .collect(),
            ),
            ChannelAction::SetScope(scope) => (
                copy::AGENT_TOOLING_CONFIRM_SCOPE_WARNING,
                copy::AGENT_TOOLING_SCOPE_CONFIRM,
                copy::tooling_scope(*scope).to_owned(),
                Vec::new(),
            ),
            ChannelAction::SetActivation { server_id, .. } => {
                let server = self
                    .tooling
                    .ready()
                    .into_iter()
                    .flat_map(|snapshot| &snapshot.status.servers)
                    .find(|server| &server.server_id == server_id)?;
                let definition = server.definition.as_ref()?;
                let lines = [
                    Some(labelled(
                        copy::AGENT_TOOLING_EXECUTABLE,
                        &escape_control(&definition.executable),
                    )),
                    definition.workdir.as_ref().map(|workdir| {
                        labelled(copy::AGENT_TOOLING_WORKDIR, &escape_control(workdir))
                    }),
                    Some(labelled(
                        copy::AGENT_TOOLING_DIGEST,
                        &escape_control(&server.effective_digest),
                    )),
                ];
                (
                    copy::AGENT_TOOLING_CONFIRM_ACTIVATE_WARNING,
                    copy::AGENT_TOOLING_ACTIVATE_CONFIRM,
                    escape_control(server_id),
                    lines.into_iter().flatten().collect(),
                )
            }
            _ => return None,
        };
        let text = ManagementConfirmation {
            title: copy::AGENT_TOOLING_CONFIRM_TITLE,
            warning,
            confirm,
            subject,
        };
        Some((text, ConsequenceView { lines, ..ConsequenceView::none() }))
    }

    fn row_of(entry: &BusConversationEntry) -> BusRow {
        BusRow {
            sender: escape_control(&entry.message.sender.0),
            kind: copy::bus_kind(entry.message.kind),
            body: escape_control(&entry.message.body),
            state: entry.delivery.as_ref().map(|receipt| copy::bus_delivery_state(receipt.state)),
            from_you: entry.message.provenance == BusProvenance::Human,
        }
    }

    pub fn bus_rows(&self) -> Vec<BusRow> {
        self.snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.conversation)
            .map(Self::row_of)
            .collect()
    }

    pub fn question_row(&self) -> Option<BusRow> {
        self.snapshot()?
            .conversation
            .iter()
            .rev()
            .find(|entry| {
                entry.message.kind == BusMessageKind::Question
                    && entry.message.provenance != BusProvenance::Human
            })
            .map(Self::row_of)
    }

    pub fn mailbox_rows(&self) -> Vec<MailboxRow> {
        self.snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.mailboxes)
            .map(|mailbox| MailboxRow {
                principal: mailbox.principal_id.clone(),
                label: escape_control(&mailbox.principal_id.0),
                mode: mailbox.mode,
            })
            .collect()
    }

    pub fn held_rows(&self) -> Vec<HeldRow> {
        self.snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.held)
            .flat_map(|(principal, rows)| {
                rows.iter().map(|row| HeldRow {
                    principal: principal.clone(),
                    delivery: row.id.clone(),
                    label: format!(
                        "{}{}{}",
                        copy::bus_kind(row.kind),
                        copy::AGENT_CHANNELS_SEPARATOR,
                        escape_control(&row.sender.0)
                    ),
                })
            })
            .collect()
    }

    pub fn scope(&self) -> Option<ToolApprovalScope> {
        self.tooling.ready().map(|snapshot| snapshot.status.approval_scope)
    }

    pub fn grant_facts(&self) -> Vec<RunFact> {
        self.preview
            .iter()
            .flat_map(|preview| {
                [
                    (
                        copy::AGENT_TOOLING_ROLE,
                        copy::tooling_role(preview.role_template().role()).to_owned(),
                    ),
                    (copy::AGENT_TOOLING_SERVER, escape_control(preview.server())),
                    (copy::AGENT_TOOLING_FENCE, preview.fence().to_string()),
                    (copy::AGENT_TOOLING_DIGEST, escape_control(preview.configuration_digest())),
                ]
            })
            .map(|(label, value)| RunFact { label, value })
            .collect()
    }

    pub fn tool_choices(&self) -> Vec<ToolChoice> {
        self.preview
            .iter()
            .flat_map(|preview| preview.policy_decisions())
            .map(|row| ToolChoice {
                tool: row.tool,
                label: copy::tooling_tool(row.tool),
                decision: copy::tooling_decision(row.decision),
                allowed: row.decision == ToolDecision::Allowed,
                selected: self.selected_tools.contains(&row.tool),
            })
            .collect()
    }

    pub fn toggle_tool(&mut self, tool: GitVaneTool) {
        let allowed = self
            .preview
            .iter()
            .flat_map(|preview| preview.policy_decisions())
            .any(|row| row.tool == tool && row.decision == ToolDecision::Allowed);
        if !allowed {
            return;
        }
        if let Some(index) = self.selected_tools.iter().position(|chosen| *chosen == tool) {
            self.selected_tools.remove(index);
        } else {
            self.selected_tools.push(tool);
        }
    }

    pub fn selected_tools(&self) -> &[GitVaneTool] {
        &self.selected_tools
    }

    pub fn server_rows(&self) -> Vec<ServerRow> {
        self.tooling
            .ready()
            .into_iter()
            .flat_map(|snapshot| &snapshot.status.servers)
            .map(|server| {
                let activation = server.activation.as_ref();
                let active = activation.is_some_and(|activation| activation.active());
                let (state, tone) = match (&server.definition, activation) {
                    (_, None) => (copy::AGENT_TOOLING_UNKNOWN, BadgeTone::Neutral),
                    (None, Some(_)) => (copy::AGENT_TOOLING_ORPHANED, BadgeTone::Warning),
                    (Some(_), Some(activation))
                        if activation.definition_digest() != server.effective_digest =>
                    {
                        (copy::AGENT_TOOLING_STALE, BadgeTone::Warning)
                    }
                    (Some(_), Some(_)) if active => {
                        (copy::AGENT_TOOLING_ACTIVE, BadgeTone::Success)
                    }
                    (Some(_), Some(_)) => (copy::AGENT_TOOLING_INACTIVE, BadgeTone::Neutral),
                };
                let digest = activation.filter(|_| active).map_or_else(
                    || server.effective_digest.clone(),
                    |activation| activation.definition_digest().to_owned(),
                );
                ServerRow {
                    server_id: server.server_id.clone(),
                    label: escape_control(&server.server_id),
                    digest,
                    state,
                    tone,
                    active,
                    toggleable: server.definition.is_some() || active,
                }
            })
            .collect()
    }

    pub fn call_rows(&self) -> Vec<CallRow> {
        self.tooling
            .ready()
            .into_iter()
            .flat_map(|snapshot| &snapshot.calls)
            .map(|call| CallRow {
                headline: format!(
                    "{}{sep}{}{sep}{}{sep}{}",
                    call.sequence(),
                    escape_control(call.server()),
                    escape_control(call.tool()),
                    copy::tooling_decision(call.decision()),
                    sep = copy::AGENT_CHANNELS_SEPARATOR
                ),
                detail: format!(
                    "{}{}{}{}",
                    call.result_sha256().map_or(copy::AGENT_TOOLING_NO_RESULT, |_| {
                        copy::AGENT_TOOLING_RESULT_RECORDED
                    }),
                    copy::AGENT_CHANNELS_DETAIL_SEPARATOR,
                    call.elapsed_ms(),
                    copy::AGENT_TOOLING_MS_UNIT
                ),
            })
            .collect()
    }
}
