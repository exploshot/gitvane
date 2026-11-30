use gpui::SharedString;
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusConversationEntry, BusDeliveryId, BusDeliverySummary, BusMailbox, BusMessageKind,
    BusPrincipalId, BusPrincipalKind, BusProvenance, DeliveryState, MailboxMode,
};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, RunToolGrantPreview, ToolApprovalScope, ToolCallRecord, ToolDecision,
    ToolingConfigurationStatus,
};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;

use super::{ConsequenceView, ManagementConfirmation, RunFact};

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

#[derive(Default)]
enum BusState {
    #[default]
    Unloaded,
    Unavailable,
    Loaded(RunBusSnapshot),
}

#[derive(Default)]
pub struct AgentChannelsModel {
    run: Option<AgentRunId>,
    bus: BusState,
    tooling: Option<RunToolingSnapshot>,
    live: bool,
    pending: Option<ChannelAction>,
    preview: Option<RunToolGrantPreview>,
    selected_tools: Vec<GitVaneTool>,
    draft: String,
}

fn kind_label(kind: BusMessageKind) -> &'static str {
    match kind {
        BusMessageKind::Note => copy::AGENT_BUS_KIND_NOTE,
        BusMessageKind::Question => copy::AGENT_BUS_KIND_QUESTION,
        BusMessageKind::Answer => copy::AGENT_BUS_KIND_ANSWER,
        BusMessageKind::Handoff => copy::AGENT_BUS_KIND_HANDOFF,
        BusMessageKind::ReviewRequest => copy::AGENT_BUS_KIND_REVIEW_REQUEST,
        BusMessageKind::ReviewReply => copy::AGENT_BUS_KIND_REVIEW_REPLY,
    }
}

fn delivery_label(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Pending => copy::AGENT_BUS_STATE_PENDING,
        DeliveryState::Held => copy::AGENT_BUS_STATE_HELD,
        DeliveryState::Leased => copy::AGENT_BUS_STATE_LEASED,
        DeliveryState::Acked => copy::AGENT_BUS_STATE_ACKED,
        DeliveryState::Dead => copy::AGENT_BUS_STATE_DEAD,
        DeliveryState::Refused => copy::AGENT_BUS_STATE_REFUSED,
    }
}

pub const MAILBOX_MODES: [(MailboxMode, &str); 3] = [
    (MailboxMode::Accept, copy::AGENT_BUS_MODE_ACCEPT),
    (MailboxMode::Hold, copy::AGENT_BUS_MODE_HOLD),
    (MailboxMode::Refuse, copy::AGENT_BUS_MODE_REFUSE),
];

pub const APPROVAL_SCOPES: [ToolApprovalScope; 3] =
    [ToolApprovalScope::PerRun, ToolApprovalScope::PerRepository, ToolApprovalScope::Global];

pub fn scope_label(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => copy::AGENT_TOOLING_SCOPE_RUN,
        ToolApprovalScope::PerRepository => copy::AGENT_TOOLING_SCOPE_REPOSITORY,
        ToolApprovalScope::Global => copy::AGENT_TOOLING_SCOPE_GLOBAL,
    }
}

fn tool_label(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => copy::AGENT_TOOLING_TOOL_STATUS,
        GitVaneTool::CommitDiff => copy::AGENT_TOOLING_TOOL_DIFF,
        GitVaneTool::ReviewSuggestionDraft => copy::AGENT_TOOLING_TOOL_SUGGESTION,
        GitVaneTool::CommitProposal => copy::AGENT_TOOLING_TOOL_COMMIT,
        GitVaneTool::ConflictProposal => copy::AGENT_TOOLING_TOOL_CONFLICT,
    }
}

fn role_label(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Author => copy::AGENT_RUN_KIND_AUTHOR,
        AgentRole::Reviewer => copy::AGENT_RUN_KIND_REVIEWER,
        AgentRole::Conflict => copy::AGENT_RUN_KIND_CONFLICT,
    }
}

fn decision_label(decision: ToolDecision) -> &'static str {
    match decision {
        ToolDecision::Allowed => copy::AGENT_TOOLING_ALLOWED,
        ToolDecision::Denied { .. } => copy::AGENT_TOOLING_DENIED,
        ToolDecision::Attempted => copy::AGENT_TOOLING_ATTEMPTED,
        ToolDecision::AuthorizationFailed => copy::AGENT_TOOLING_AUTH_FAILED,
    }
}

fn labelled(label: &str, value: &str) -> SharedString {
    format!("{label}{}{value}", copy::AGENT_CHANNELS_LABEL_SEPARATOR).into()
}

impl AgentChannelsModel {
    pub fn open(&mut self, run: AgentRunId) {
        if self.run != Some(run) {
            *self = Self { run: Some(run), ..Self::default() };
        }
    }

    pub fn apply_bus(&mut self, run: AgentRunId, snapshot: Option<RunBusSnapshot>) {
        if self.run == Some(run) {
            self.bus = snapshot.map_or(BusState::Unavailable, BusState::Loaded);
        }
    }

    pub fn apply_tooling(&mut self, run: AgentRunId, live: bool, snapshot: RunToolingSnapshot) {
        if self.run == Some(run) {
            self.live = live;
            self.tooling = Some(snapshot);
        }
    }

    pub fn tooling_loaded(&self) -> bool {
        self.tooling.is_some()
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
        matches!(self.bus, BusState::Unavailable)
    }

    pub fn set_draft(&mut self, draft: String) {
        self.draft = draft;
    }

    pub fn draft(&self) -> &str {
        &self.draft
    }

    pub fn draft_ready(&self) -> bool {
        !self.draft.trim().is_empty() && !self.agent_principals().is_empty()
    }

    fn snapshot(&self) -> Option<&RunBusSnapshot> {
        match &self.bus {
            BusState::Loaded(snapshot) => Some(snapshot),
            BusState::Unloaded | BusState::Unavailable => None,
        }
    }

    fn agent_principals(&self) -> Vec<BusPrincipalId> {
        self.snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.mailboxes)
            .filter(|mailbox| mailbox.kind != BusPrincipalKind::Human)
            .map(|mailbox| mailbox.principal_id.clone())
            .collect()
    }

    pub fn steer_request(&self) -> Option<(Vec<BusPrincipalId>, String)> {
        let recipients = self.agent_principals();
        let body = self.draft.trim().to_owned();
        (!recipients.is_empty() && !body.is_empty()).then_some((recipients, body))
    }

    pub fn clear_draft(&mut self) {
        self.draft.clear();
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
        let (warning, confirm, subject, lines): (_, _, String, Vec<SharedString>) =
            match self.pending.as_ref()? {
                ChannelAction::ApproveGrant => (
                    copy::AGENT_TOOLING_CONFIRM_APPROVE_WARNING,
                    copy::AGENT_TOOLING_APPROVE_CONFIRM,
                    self.selected_tools
                        .iter()
                        .map(|tool| tool_label(*tool))
                        .collect::<Vec<_>>()
                        .join(copy::AGENT_CHANNELS_LIST_SEPARATOR),
                    self.scope()
                        .map(|scope| labelled(copy::AGENT_TOOLING_SCOPE, scope_label(scope)))
                        .into_iter()
                        .collect(),
                ),
                ChannelAction::SetScope(scope) => (
                    copy::AGENT_TOOLING_CONFIRM_SCOPE_WARNING,
                    copy::AGENT_TOOLING_SCOPE_CONFIRM,
                    scope_label(*scope).to_owned(),
                    Vec::new(),
                ),
                ChannelAction::SetActivation { server_id, .. } => {
                    let server = self
                        .tooling
                        .iter()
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
            kind: kind_label(entry.message.kind),
            body: escape_control(&entry.message.body),
            state: entry.delivery.as_ref().map(|receipt| delivery_label(receipt.state)),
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
                        kind_label(row.kind),
                        copy::AGENT_CHANNELS_SEPARATOR,
                        escape_control(&row.sender.0)
                    ),
                })
            })
            .collect()
    }

    pub fn scope(&self) -> Option<ToolApprovalScope> {
        self.tooling.as_ref().map(|snapshot| snapshot.status.approval_scope)
    }

    pub fn grant_facts(&self) -> Vec<RunFact> {
        self.preview
            .iter()
            .flat_map(|preview| {
                [
                    (
                        copy::AGENT_TOOLING_ROLE,
                        role_label(preview.role_template().role()).to_owned(),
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
                label: tool_label(row.tool),
                decision: decision_label(row.decision),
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
            .iter()
            .flat_map(|snapshot| &snapshot.status.servers)
            .map(|server| {
                let (state, tone, active) = match (&server.definition, &server.activation) {
                    (_, None) => (copy::AGENT_TOOLING_UNKNOWN, BadgeTone::Neutral, false),
                    (None, Some(activation)) => {
                        (copy::AGENT_TOOLING_ORPHANED, BadgeTone::Warning, activation.active())
                    }
                    (Some(_), Some(activation))
                        if activation.definition_digest() != server.effective_digest =>
                    {
                        (copy::AGENT_TOOLING_STALE, BadgeTone::Warning, activation.active())
                    }
                    (Some(_), Some(activation)) if activation.active() => {
                        (copy::AGENT_TOOLING_ACTIVE, BadgeTone::Success, true)
                    }
                    (Some(_), Some(_)) => (copy::AGENT_TOOLING_INACTIVE, BadgeTone::Neutral, false),
                };
                let digest = server.activation.as_ref().filter(|_| active).map_or_else(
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
            .iter()
            .flat_map(|snapshot| &snapshot.calls)
            .map(|call| CallRow {
                headline: format!(
                    "{}{sep}{}{sep}{}{sep}{}",
                    call.sequence(),
                    escape_control(call.server()),
                    escape_control(call.tool()),
                    decision_label(call.decision()),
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
