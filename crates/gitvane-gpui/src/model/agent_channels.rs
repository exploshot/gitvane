use crate::symbols;
use std::collections::HashMap;

use gpui::SharedString;
use shared_types::agent_bus::{
    BusConversationEntry, BusDeliveryId, BusDeliverySummary, BusMailbox, BusPrincipalId,
    BusPrincipalKind, BusThreadId, DeliveryState, MailboxMode,
};
use shared_types::agent_runtime::AgentRunReplay;
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, RunToolGrantPreview, SavedToolApproval, ToolApprovalScope,
    ToolCallRecord, ToolDecision, ToolingConfigurationStatus,
};
use shared_types::{AgentRunId, RunState};
use workspace_runtime::agent_bus::steer_thread;

use crate::copy;
use crate::messages::escape_control;

use super::load_gate::PanelGate;
use super::{ConsequenceView, ManagementConfirmation};

pub struct RunBusSnapshot {
    pub mailboxes: Vec<BusMailbox>,
    pub conversation: Vec<BusConversationEntry>,
    pub more_conversation: bool,
    pub held: Vec<(BusPrincipalId, Vec<BusDeliverySummary>)>,
    pub more_held: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum BusList {
    Conversation,
    Held,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ExtraBusPages {
    pub conversation: usize,
    pub held: usize,
}

pub struct ConversationThread<'a> {
    id: &'a BusThreadId,
    pub title: String,
    pub entries: Vec<&'a BusConversationEntry>,
}

pub struct RunToolingSnapshot {
    pub live: bool,
    pub status: ToolingConfigurationStatus,
    pub calls: Vec<ToolCallRecord>,
}

#[derive(Debug, Clone)]
pub enum ChannelAction {
    SendSteer,
    SetMode(BusPrincipalId, MailboxMode),
    Release(BusPrincipalId, BusDeliveryId),
    LoadMore(BusList),
    PreviewGrant,
    ToggleTool(GitVaneTool),
    ApproveGrant,
    SetScope(ToolApprovalScope),
    SetActivation { server_id: String, digest: String, active: bool },
    TakeBackOne(String),
    TakeBackRepository,
    TakeBackAll,
    ConfirmPending,
    DismissPending,
    Refresh,
    AllThreads,
}

#[derive(Default)]
pub struct AgentChannelsModel {
    pub run: Option<AgentRunId>,
    selected_thread: Option<BusThreadId>,
    pub bus: PanelGate<Option<RunBusSnapshot>>,
    pub tooling: PanelGate<RunToolingSnapshot>,
    pub saved: PanelGate<Vec<SavedToolApproval>, ()>,
    pending: Option<ChannelAction>,
    preview: Option<RunToolGrantPreview>,
    grants: HashMap<AgentRunId, RunToolGrant>,
    selected_tools: Vec<GitVaneTool>,
    draft: String,
    draft_key: String,
    sending: Option<AgentRunId>,
    extra_pages: ExtraBusPages,
}

pub const MAILBOX_MODES: [MailboxMode; 3] =
    [MailboxMode::Accept, MailboxMode::Hold, MailboxMode::Refuse];

pub const APPROVAL_SCOPES: [ToolApprovalScope; 3] =
    [ToolApprovalScope::PerRun, ToolApprovalScope::PerRepository, ToolApprovalScope::Global];

fn labelled(label: &str, value: &str) -> SharedString {
    format!("{label}{}{value}", symbols::AGENT_CHANNELS_LABEL_SEPARATOR).into()
}

impl AgentChannelsModel {
    pub fn open(&mut self, run: AgentRunId) {
        self.ensure_run(run);
        self.select_thread(None);
    }

    pub fn ensure_run(&mut self, run: AgentRunId) {
        let previous = self.run.replace(run);
        if previous == Some(run) {
            return;
        }
        self.selected_thread = None;
        self.bus.reset();
        self.tooling.reset();
        self.saved.reset();
        self.pending = None;
        self.preview = None;
        self.selected_tools.clear();
        self.sending = None;
        self.extra_pages = ExtraBusPages::default();
        if previous.is_some() {
            self.draft.clear();
        }
    }

    pub fn show_thread(&mut self, run: AgentRunId, thread: BusThreadId) {
        self.ensure_run(run);
        self.select_thread(Some(thread));
    }

    pub fn select_thread(&mut self, thread: Option<BusThreadId>) {
        self.selected_thread = thread;
    }

    pub fn thread_selected(&self) -> bool {
        self.selected_thread.is_some()
    }

    pub fn seek_thread(&mut self) -> bool {
        let missing = self.selected_thread.as_ref().is_some_and(|thread| {
            self.bus_snapshot().is_some_and(|snapshot| {
                snapshot.more_conversation
                    && !snapshot.conversation.iter().any(|entry| &entry.message.thread_id == thread)
            })
        });
        if missing {
            self.load_more(BusList::Conversation);
        }
        missing
    }

    pub fn extra_pages(&self) -> ExtraBusPages {
        self.extra_pages
    }

    pub fn load_more(&mut self, list: BusList) {
        match list {
            BusList::Conversation => self.extra_pages.conversation += 1,
            BusList::Held => self.extra_pages.held += 1,
        }
    }

    pub fn live(&self) -> bool {
        self.tooling.ready().is_some_and(|snapshot| snapshot.live)
    }

    pub fn apply_preview(&mut self, run: AgentRunId, preview: RunToolGrantPreview) {
        if self.run == Some(run) {
            self.selected_tools.clear();
            self.preview = Some(preview);
        }
    }

    pub fn apply_grant(&mut self, grant: RunToolGrant) {
        self.grants.insert(grant.run_id(), grant);
    }

    pub fn drop_grant(&mut self, run: AgentRunId) {
        self.grants.remove(&run);
    }

    pub fn drop_grants(&mut self) {
        self.grants.clear();
    }

    pub fn retire_grants(&mut self, replay: &AgentRunReplay) {
        if replay.gap_after_sequence.is_some() {
            self.drop_grants();
        }
        for event in replay.events.iter().filter(|event| event.state != RunState::Running) {
            self.drop_grant(event.run_id);
        }
    }

    pub fn grant_state(&self) -> &'static str {
        let Some(grant) = self.run.and_then(|run| self.grants.get(&run)) else {
            return copy::AGENT_TOOLING_GRANT_NONE.as_str();
        };
        if chrono::Utc::now().timestamp_millis() >= grant.expires_at_ms() {
            return copy::AGENT_TOOLING_GRANT_EXPIRED.as_str();
        }
        let superseded = self.preview.as_ref().is_some_and(|preview| {
            preview.fence() != grant.fence()
                || preview.configuration_digest() != grant.configuration_digest()
        });
        if superseded {
            copy::AGENT_TOOLING_GRANT_STALE.as_str()
        } else {
            copy::AGENT_TOOLING_GRANT_CURRENT.as_str()
        }
    }

    pub fn set_draft(&mut self, draft: String) {
        if draft != self.draft {
            self.draft_key = format!("gui-steer-{}", chrono::Utc::now().timestamp_micros());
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

    pub fn bus_snapshot(&self) -> Option<&RunBusSnapshot> {
        self.bus.ready().and_then(Option::as_ref)
    }

    pub fn threads(&self) -> Vec<ConversationThread<'_>> {
        let steering = self.run.map(steer_thread);
        let mut threads: Vec<ConversationThread<'_>> = Vec::new();
        for entry in self.bus_snapshot().into_iter().flat_map(|snapshot| &snapshot.conversation) {
            let id = &entry.message.thread_id;
            if self.selected_thread.as_ref().is_some_and(|selected| selected != id) {
                continue;
            }
            if let Some(thread) = threads.iter_mut().find(|thread| thread.id == id) {
                thread.entries.push(entry);
                continue;
            }
            let title = if let Some(review) = &entry.review_ref {
                format!("{} {}", copy::AGENT_BUS_THREAD_REVIEW, escape_control(review))
            } else if steering.as_ref() == Some(id) {
                copy::AGENT_BUS_THREAD_STEERING.to_owned()
            } else {
                format!("{} {}", copy::AGENT_BUS_THREAD, escape_control(&id.0))
            };
            threads.push(ConversationThread { id, title, entries: vec![entry] });
        }
        threads
    }

    pub fn unread_inbox(&self) -> bool {
        let agents = self.agent_principals();
        self.bus_snapshot()
            .into_iter()
            .flat_map(|snapshot| &snapshot.conversation)
            .flat_map(|entry| entry.delivery.iter().chain(&entry.receipts))
            .any(|receipt| {
                receipt.state == DeliveryState::Pending && agents.contains(&receipt.recipient)
            })
    }

    fn agent_principals(&self) -> Vec<BusPrincipalId> {
        self.bus_snapshot()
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
        let asks_first = match &action {
            ChannelAction::ApproveGrant
            | ChannelAction::TakeBackRepository
            | ChannelAction::TakeBackAll => true,
            ChannelAction::SetScope(scope) => self.scope() != Some(*scope),
            ChannelAction::SetActivation { active, .. } => *active,
            _ => false,
        };
        if asks_first {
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
                    copy::tooling_approval_lasts(self.scope()?),
                    copy::AGENT_TOOLING_APPROVE_CONFIRM,
                    self.selected_tools
                        .iter()
                        .map(|tool| copy::tooling_tool(*tool))
                        .collect::<Vec<_>>()
                        .join(symbols::LIST_SEPARATOR),
                    self.scope()
                        .map(|scope| {
                            labelled(copy::AGENT_TOOLING_SCOPE.as_str(), copy::tooling_scope(scope))
                        })
                        .into_iter()
                        .collect(),
                ),
                ChannelAction::SetScope(scope) => (
                    copy::AGENT_TOOLING_CONFIRM_SCOPE_WARNING.as_str(),
                    copy::AGENT_TOOLING_SCOPE_CONFIRM,
                    copy::tooling_scope(*scope).to_owned(),
                    Vec::new(),
                ),
                ChannelAction::TakeBackRepository => (
                    copy::AGENT_TOOLING_TAKE_BACK_REPOSITORY_WARNING.as_str(),
                    copy::AGENT_TOOLING_TAKE_BACK,
                    copy::AGENT_TOOLING_TAKE_BACK_REPOSITORY_SUBJECT.to_owned(),
                    Vec::new(),
                ),
                ChannelAction::TakeBackAll => (
                    copy::AGENT_TOOLING_TAKE_BACK_WARNING.as_str(),
                    copy::AGENT_TOOLING_TAKE_BACK,
                    copy::AGENT_TOOLING_TAKE_BACK_ALL_SUBJECT.to_owned(),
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
                            copy::AGENT_TOOLING_EXECUTABLE.as_str(),
                            &escape_control(&definition.executable),
                        )),
                        definition.workdir.as_ref().map(|workdir| {
                            labelled(copy::AGENT_TOOLING_WORKDIR.as_str(), &escape_control(workdir))
                        }),
                        Some(labelled(
                            copy::AGENT_TOOLING_DIGEST.as_str(),
                            &escape_control(&server.effective_digest),
                        )),
                    ];
                    (
                        copy::AGENT_TOOLING_CONFIRM_ACTIVATE_WARNING.as_str(),
                        copy::AGENT_TOOLING_ACTIVATE_CONFIRM,
                        escape_control(server_id),
                        lines.into_iter().flatten().collect(),
                    )
                }
                _ => return None,
            };
        let text = ManagementConfirmation {
            title: copy::AGENT_TOOLING_CONFIRM_TITLE.as_str(),
            warning,
            confirm: confirm.as_str(),
            subject,
        };
        Some((text, ConsequenceView { lines, ..ConsequenceView::none() }))
    }

    pub fn scope(&self) -> Option<ToolApprovalScope> {
        self.tooling.ready().map(|snapshot| snapshot.status.approval_scope)
    }

    pub fn preview(&self) -> Option<&RunToolGrantPreview> {
        self.preview.as_ref()
    }

    pub fn toggle_tool(&mut self, tool: GitVaneTool) {
        let allowed = self
            .preview()
            .into_iter()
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
}
