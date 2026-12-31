use super::{
    AGENT_BUS_FROM_YOU, AGENT_RUN_KIND_AUTHOR, AGENT_RUN_KIND_CONFLICT, AGENT_RUN_KIND_REVIEWER,
};

use super::about::About;
use shared_types::agent_bus::{BusMessageKind, BusPrincipalKind, DeliveryState, MailboxMode};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, ToolApprovalScope, ToolCallAnswerer, ToolDecision, ToolDecisionSource,
};

pub const AGENT_TOOLING_GRANT_ABOUT: About = [
    super::ABOUT_AGENT_TOOLING_GRANT_ABOUT_WHAT,
    super::ABOUT_AGENT_TOOLING_GRANT_ABOUT_CHANGE,
    super::ABOUT_AGENT_TOOLING_GRANT_ABOUT_DEFAULT,
];
pub const AGENT_TOOLING_SAVED_ABOUT: About = [
    super::ABOUT_AGENT_TOOLING_SAVED_ABOUT_WHAT,
    super::ABOUT_AGENT_TOOLING_SAVED_ABOUT_CHANGE,
    super::ABOUT_AGENT_TOOLING_SAVED_ABOUT_DEFAULT,
];

pub const AGENT_TOOLING_MS_UNIT: &str = " ms";

pub fn bus_kind(kind: BusMessageKind) -> &'static str {
    match kind {
        BusMessageKind::Note => super::AGENT_CHANNELS_NOTE.as_str(),
        BusMessageKind::Question => super::AGENT_CHANNELS_QUESTION.as_str(),
        BusMessageKind::Answer => super::AGENT_CHANNELS_ANSWER.as_str(),
        BusMessageKind::Handoff => super::AGENT_CHANNELS_HANDOFF.as_str(),
        BusMessageKind::ReviewRequest => super::AGENT_CHANNELS_REVIEW_REQUEST.as_str(),
        BusMessageKind::ReviewReply => super::AGENT_CHANNELS_REVIEW_REPLY.as_str(),
    }
}

pub fn bus_delivery_state(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Pending => super::AGENT_CHANNELS_PENDING.as_str(),
        DeliveryState::Held => super::AGENT_CHANNELS_HELD.as_str(),
        DeliveryState::Leased => super::AGENT_CHANNELS_LEASED.as_str(),
        DeliveryState::Acked => super::AGENT_CHANNELS_ACKED.as_str(),
        DeliveryState::Dead => super::AGENT_CHANNELS_DEAD.as_str(),
        DeliveryState::Refused => super::AGENT_CHANNELS_REFUSED.as_str(),
    }
}

pub fn bus_mailbox_name(kind: BusPrincipalKind) -> &'static str {
    match kind {
        BusPrincipalKind::AgentRun => super::AGENT_CHANNELS_THIS_RUN.as_str(),
        BusPrincipalKind::AgentSession => super::AGENT_CHANNELS_SESSION.as_str(),
        BusPrincipalKind::Human => AGENT_BUS_FROM_YOU.as_str(),
        BusPrincipalKind::ReviewThread => super::AGENT_CHANNELS_REVIEW_THREAD.as_str(),
    }
}

pub fn bus_mailbox_mode(mode: MailboxMode) -> &'static str {
    match mode {
        MailboxMode::Accept => super::AGENT_CHANNELS_ACCEPT.as_str(),
        MailboxMode::Hold => super::AGENT_CHANNELS_HOLD.as_str(),
        MailboxMode::Refuse => super::AGENT_CHANNELS_REFUSE.as_str(),
    }
}

pub fn tooling_scope(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => super::AGENT_CHANNELS_THIS_RUN.as_str(),
        ToolApprovalScope::PerRepository => super::AGENT_CHANNELS_REPOSITORY.as_str(),
        ToolApprovalScope::Global => super::AGENT_CHANNELS_GLOBAL.as_str(),
    }
}

pub fn tooling_approval_lasts(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => super::AGENT_CHANNELS_ALLOWED_FOR_THIS_RUN_ONLY_TAKE.as_str(),
        ToolApprovalScope::PerRepository => {
            super::AGENT_CHANNELS_ALLOWED_FOR_EVERY_RUN_HERE_UNTIL.as_str()
        }
        ToolApprovalScope::Global => {
            super::AGENT_CHANNELS_ALLOWED_IN_EVERY_REPOSITORY_WITH_THIS.as_str()
        }
    }
}

pub fn tooling_tool(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => super::AGENT_CHANNELS_REPOSITORY_STATUS.as_str(),
        GitVaneTool::CommitDiff => super::AGENT_CHANNELS_COMMIT_DIFF.as_str(),
        GitVaneTool::ReviewSuggestionDraft => {
            super::AGENT_CHANNELS_REVIEW_SUGGESTION_DRAFT.as_str()
        }
        GitVaneTool::CommitProposal => super::AGENT_CHANNELS_COMMIT_PROPOSAL.as_str(),
        GitVaneTool::ConflictProposal => super::AGENT_CHANNELS_CONFLICT_PROPOSAL.as_str(),
        GitVaneTool::TeamDocumentEdge => super::AGENT_CHANNELS_TEAM_DOCUMENT_EDGE.as_str(),
        GitVaneTool::CodeGrep => super::AGENT_CHANNELS_CODE_GREP.as_str(),
        GitVaneTool::CodeTree => super::AGENT_CHANNELS_CODE_TREE.as_str(),
        GitVaneTool::BlobRead => super::AGENT_CHANNELS_BLOB_READ.as_str(),
        GitVaneTool::CodeSearch => super::AGENT_CHANNELS_CODE_SEARCH.as_str(),
    }
}

pub fn tooling_decision(decision: ToolDecision) -> &'static str {
    match decision {
        ToolDecision::Allowed => super::AGENT_CHANNELS_ALLOWED.as_str(),
        ToolDecision::Denied { source: ToolDecisionSource::Unanswered } => {
            super::AGENT_CHANNELS_DENIED_NOT_ANSWERED_IN_TIME.as_str()
        }
        ToolDecision::Denied { .. } => super::AGENT_CHANNELS_DENIED.as_str(),
        ToolDecision::Answered { by: ToolCallAnswerer::App, approved: true } => {
            super::AGENT_CHANNELS_ALLOWED_ONCE_IN_THE_APP.as_str()
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Cli, approved: true } => {
            super::AGENT_CHANNELS_ALLOWED_ONCE_IN_GV.as_str()
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Phone, approved: true } => {
            super::AGENT_CHANNELS_ALLOWED_ONCE_ON_A_COMPANION.as_str()
        }
        ToolDecision::Answered { by: ToolCallAnswerer::App, approved: false } => {
            super::AGENT_CHANNELS_DENIED_IN_THE_APP.as_str()
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Cli, approved: false } => {
            super::AGENT_CHANNELS_DENIED_IN_GV.as_str()
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Phone, approved: false } => {
            super::AGENT_CHANNELS_DENIED_ON_A_COMPANION.as_str()
        }
        ToolDecision::Attempted => super::AGENT_CHANNELS_ATTEMPTED.as_str(),
        ToolDecision::AuthorizationFailed => super::AGENT_CHANNELS_AUTHORIZATION_FAILED.as_str(),
    }
}

pub fn tooling_role(role: AgentRole) -> ::texts::Text {
    match role {
        AgentRole::Author => AGENT_RUN_KIND_AUTHOR,
        AgentRole::Reviewer => AGENT_RUN_KIND_REVIEWER,
        AgentRole::Conflict => AGENT_RUN_KIND_CONFLICT,
    }
}
