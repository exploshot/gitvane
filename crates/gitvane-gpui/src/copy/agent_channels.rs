use super::{AGENT_RUN_KIND_AUTHOR, AGENT_RUN_KIND_CONFLICT, AGENT_RUN_KIND_REVIEWER};
use shared_types::agent_bus::{BusMessageKind, DeliveryState, MailboxMode};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, ToolApprovalScope, ToolCallAnswerer, ToolDecision, ToolDecisionSource,
};

pub const AGENT_CHANNEL_TAB_BUS: &str = "Bus";
pub const AGENT_CHANNEL_TAB_TOOLING: &str = "Tooling";

pub const AGENT_BUS_UNAVAILABLE_TITLE: &str = "Message bus not running";
pub const AGENT_BUS_UNAVAILABLE: &str =
    "The message bus is not started in this session, so run messages cannot be shown or sent.";
pub const AGENT_BUS_EMPTY: &str = "No messages involve this run yet.";
pub const AGENT_BUS_ALL_THREADS: &str = "All threads";
pub const AGENT_BUS_CONVERSATION: &str = "Conversation";
pub const AGENT_BUS_MAILBOXES: &str = "Mailboxes";
pub const AGENT_BUS_HELD: &str = "Held deliveries";
pub const AGENT_BUS_HELD_EMPTY: &str = "No deliveries are held.";
pub const AGENT_BUS_STEER_PLACEHOLDER: &str = "Steer this run";
pub const AGENT_BUS_STEER_SEND: &str = "Send";
pub const AGENT_BUS_RELEASE: &str = "Release";
pub const AGENT_BUS_FROM_YOU: &str = "You";
pub const AGENT_BUS_THREAD: &str = "Thread";
pub const AGENT_BUS_THREAD_REVIEW: &str = "Review thread";
pub const AGENT_BUS_THREAD_STEERING: &str = "Your messages to this run";
pub const AGENT_BUS_LOAD_OLDER: &str = "Load older messages";

pub fn agent_bus_from_phone(fingerprint: &str) -> String {
    format!("Phone {fingerprint}")
}

pub const AGENT_TOOLING_SCOPE: &str = "Approval scope";
pub const AGENT_TOOLING_GRANT: &str = "Tool grant";
pub const AGENT_TOOLING_PREVIEW: &str = "Preview grant";
pub const AGENT_TOOLING_APPROVE: &str = "Approve selected";
pub const AGENT_TOOLING_NO_PREVIEW: &str = "Preview the grant to choose which tools to approve.";
pub const AGENT_TOOLING_ROLE: &str = "Role";
pub const AGENT_TOOLING_SERVER: &str = "Server";
pub const AGENT_TOOLING_FENCE: &str = "Fence";
pub const AGENT_TOOLING_DIGEST: &str = "Configuration digest";
pub const AGENT_TOOLING_SERVERS: &str = "MCP servers";
pub const AGENT_TOOLING_SERVERS_EMPTY: &str = "No MCP servers are configured.";
pub const AGENT_TOOLING_ACTIVE: &str = "Active";
pub const AGENT_TOOLING_INACTIVE: &str = "Inactive";
pub const AGENT_TOOLING_STALE: &str = "Definition changed";
pub const AGENT_TOOLING_UNKNOWN: &str = "Not activated";
pub const AGENT_TOOLING_ORPHANED: &str = "Orphaned";
pub const AGENT_TOOLING_CALLS: &str = "Tool calls";
pub const AGENT_TOOLING_CALLS_EMPTY: &str = "This run has made no tool calls.";
pub const AGENT_TOOLING_NO_RESULT: &str = "No result";
pub const AGENT_TOOLING_GRANT_CURRENT: &str = "Grant issued in this session.";
pub const AGENT_TOOLING_GRANT_STALE: &str = "Grant is stale; refresh and approve again.";
pub const AGENT_TOOLING_GRANT_EXPIRED: &str = "Grant expired; approve again.";
pub const AGENT_TOOLING_GRANT_NONE: &str = "No current grant is known in this session.";
pub const AGENT_TOOLING_DEFINITION_DIGEST: &str = "Definition SHA-256";
pub const AGENT_TOOLING_RECORDED_DIGEST: &str = "Last accepted definition SHA-256";
pub const AGENT_TOOLING_ARGUMENT_DIGEST: &str = "Argument SHA-256";
pub const AGENT_TOOLING_RESULT_DIGEST: &str = "Result SHA-256";
pub const AGENT_TOOLING_PROPOSALS: &str = "Proposal previews";
pub const AGENT_TOOLING_PROPOSALS_DETAIL: &str = "Review a proposal draft in its dedicated \
     preview before applying it. Tool approval only grants access to draft creation.";

pub const AGENT_CHANNELS_LOAD_GROUP: &str = "agent-channels-load";
pub const AGENT_CHANNELS_ACT_GROUP: &str = "agent-channels-act";
pub const AGENT_CHANNELS_LOAD_FAILED: &str = "Run channel could not be loaded";
pub const AGENT_CHANNELS_ACT_FAILED: &str = "Run channel change failed";
pub const JOB_LOADING_AGENT_BUS: &str = "Loading run messages";
pub const JOB_LOADING_AGENT_TOOLING: &str = "Loading run tooling";
pub const JOB_SENDING_AGENT_STEER: &str = "Sending steer message";
pub const JOB_SETTING_AGENT_MAILBOX: &str = "Setting mailbox mode";
pub const JOB_RELEASING_AGENT_DELIVERY: &str = "Releasing delivery";
pub const JOB_PREVIEWING_AGENT_GRANT: &str = "Previewing tool grant";
pub const JOB_APPROVING_AGENT_GRANT: &str = "Approving tool grant";
pub const JOB_SETTING_AGENT_SCOPE: &str = "Changing approval scope";
pub const JOB_SETTING_AGENT_ACTIVATION: &str = "Changing MCP activation";
pub const AGENT_TOOLING_RESULT_RECORDED: &str = "Result recorded";
pub const AGENT_BUS_QUESTION_HEADING: &str = "Needs your answer";
pub const AGENT_TOOLING_NOT_LIVE: &str = "Grants can be previewed only while the run is running.";
pub const AGENT_TOOLING_NEXT_LAUNCH: &str = "An approval applies from the next launch of an agent.";
pub const AGENT_TOOLING_EXECUTABLE: &str = "Executable";
pub const AGENT_TOOLING_WORKDIR: &str = "Working directory";
pub const AGENT_TOOLING_CONFIRM_TITLE: &str = "Confirm tool change";
pub const AGENT_TOOLING_CONFIRM_SCOPE_WARNING: &str = "Changing this deletes every saved \
     permission of every repository. Agents that run now lose those tools at once.";
pub const AGENT_TOOLING_SAVED: &str = "Saved permissions";
pub const AGENT_TOOLING_SAVED_EMPTY: &str = "No tool permission is saved.";
pub const AGENT_TOOLING_SAVED_SHARED: &str =
    "Holds in every repository. Take back ends it everywhere.";
pub const AGENT_TOOLING_SAVED_GROUP: &str = "agent-tooling-saved";
pub const AGENT_TOOLING_SAVED_FAILED: &str = "Saved permissions could not be read";
pub const AGENT_TOOLING_SAVED_FAILED_DETAIL: &str =
    "The saved permissions could not be read. You can still take back all of them.";
pub const AGENT_TOOLING_TAKE_BACK: &str = "Take back";
pub const AGENT_TOOLING_TAKE_BACK_REPOSITORY: &str = "Take back this repository";
pub const AGENT_TOOLING_TAKE_BACK_ALL: &str = "Take back all";
pub const AGENT_TOOLING_TAKE_BACK_REPOSITORY_SUBJECT: &str =
    "All permissions saved from this repository";
pub const AGENT_TOOLING_TAKE_BACK_ALL_SUBJECT: &str = "All saved permissions of all repositories";
pub const AGENT_TOOLING_TAKE_BACK_WARNING: &str =
    "Agents that run now lose these tools at once. Their next call is refused.";
pub const AGENT_TOOLING_TAKE_BACK_REPOSITORY_WARNING: &str = "Agents that run now lose these tools \
     at once. A permission for all repositories ends in all of them.";
pub const JOB_TAKING_BACK_AGENT_TOOLS: &str = "Taking back tool permissions";
pub const AGENT_TOOLING_CONFIRM_ACTIVATE_WARNING: &str =
    "This server will run the executable below on your machine for agents.";
pub const AGENT_TOOLING_APPROVE_CONFIRM: &str = "Approve tools";
pub const AGENT_TOOLING_SCOPE_CONFIRM: &str = "Change scope";
pub const AGENT_TOOLING_ACTIVATE_CONFIRM: &str = "Activate server";
pub const AGENT_CHANNELS_SEPARATOR: &str = " - ";
pub const AGENT_CHANNELS_DETAIL_SEPARATOR: &str = " / ";
pub const AGENT_CHANNELS_LABEL_SEPARATOR: &str = ": ";
pub const AGENT_TOOLING_MS_UNIT: &str = " ms";

pub fn bus_kind(kind: BusMessageKind) -> &'static str {
    match kind {
        BusMessageKind::Note => "Note",
        BusMessageKind::Question => "Question",
        BusMessageKind::Answer => "Answer",
        BusMessageKind::Handoff => "Handoff",
        BusMessageKind::ReviewRequest => "Review request",
        BusMessageKind::ReviewReply => "Review reply",
    }
}

pub fn bus_delivery_state(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Pending => "Pending",
        DeliveryState::Held => "Held",
        DeliveryState::Leased => "Leased",
        DeliveryState::Acked => "Acked",
        DeliveryState::Dead => "Dead",
        DeliveryState::Refused => "Refused",
    }
}

pub fn bus_mailbox_mode(mode: MailboxMode) -> &'static str {
    match mode {
        MailboxMode::Accept => "Accept",
        MailboxMode::Hold => "Hold",
        MailboxMode::Refuse => "Refuse",
    }
}

pub fn tooling_scope(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => "This run",
        ToolApprovalScope::PerRepository => "Repository",
        ToolApprovalScope::Global => "Global",
    }
}

pub fn tooling_approval_lasts(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => {
            "These tools are allowed for this run only. You can take them back at any time in \
             the Tooling tab under Saved permissions, or with gv agent tool approvals."
        }
        ToolApprovalScope::PerRepository => {
            "These tools are allowed for every run in this repository, until you take them back \
             or the agent configuration changes. Take them back in the Tooling tab under Saved \
             permissions, or with gv agent tool approvals."
        }
        ToolApprovalScope::Global => {
            "These tools are allowed for every run in every repository with the same agent \
             configuration, until you take them back or that configuration changes. Take them \
             back in the Tooling tab under Saved permissions, or with gv agent tool approvals."
        }
    }
}

pub fn tooling_tool(tool: GitVaneTool) -> &'static str {
    match tool {
        GitVaneTool::RepositoryStatus => "Repository status",
        GitVaneTool::CommitDiff => "Commit diff",
        GitVaneTool::ReviewSuggestionDraft => "Review suggestion draft",
        GitVaneTool::CommitProposal => "Commit proposal",
        GitVaneTool::ConflictProposal => "Conflict proposal",
        GitVaneTool::TeamDocumentEdge => "Team document edge",
        GitVaneTool::CodeGrep => "Code grep",
        GitVaneTool::CodeTree => "Code tree",
        GitVaneTool::BlobRead => "Blob read",
        GitVaneTool::CodeSearch => "Code search",
    }
}

pub const AGENT_TOOLING_UNANSWERED_NEXT: &str = "Start the run again to be asked again.";

pub fn tooling_decision(decision: ToolDecision) -> &'static str {
    match decision {
        ToolDecision::Allowed => "Allowed",
        ToolDecision::Denied { source: ToolDecisionSource::Unanswered } => {
            "Denied: no answer in 30 minutes"
        }
        ToolDecision::Denied { .. } => "Denied",
        ToolDecision::Answered { by: ToolCallAnswerer::App, approved: true } => {
            "Allowed once in the app"
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Cli, approved: true } => {
            "Allowed once in gv"
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Phone, approved: true } => {
            "Allowed once on a phone"
        }
        ToolDecision::Answered { by: ToolCallAnswerer::App, approved: false } => {
            "Denied in the app"
        }
        ToolDecision::Answered { by: ToolCallAnswerer::Cli, approved: false } => "Denied in gv",
        ToolDecision::Answered { by: ToolCallAnswerer::Phone, approved: false } => {
            "Denied on a phone"
        }
        ToolDecision::Attempted => "Attempted",
        ToolDecision::AuthorizationFailed => "Authorization failed",
    }
}

pub fn tooling_role(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Author => AGENT_RUN_KIND_AUTHOR,
        AgentRole::Reviewer => AGENT_RUN_KIND_REVIEWER,
        AgentRole::Conflict => AGENT_RUN_KIND_CONFLICT,
    }
}
