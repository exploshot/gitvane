use std::path::Path;

use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::RepositoryAgentChoice;
use shared_types::agent_tooling::{AgentRole, GitVaneTool, RoleToolTemplate, RunToolGrant};
use shared_types::repository_configuration::{
    ConfigurationRule, EffectiveConfiguration, McpDecision, McpPolicyEntry,
    RepositoryConfiguration, ResolutionContext, resolve_configuration,
};
use store::SqlStore;

use crate::agent_runs::show_repository_choice;
use crate::agent_tooling::HOST_TOOL_SERVER;
use crate::repository_scope::repository_identity_from_directory;

const RULE_PREFIX: &str = "gitvane-tool.";
const RULE_VALUE: &str = "allowed";
const PROVIDER_WEB_RULE_ID: &str = "gitvane-provider-web";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPermission {
    Allowed,
    AskMe,
    NotAllowed,
}

impl ToolPermission {
    pub const ALL: [Self; 3] = [Self::Allowed, Self::AskMe, Self::NotAllowed];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::AskMe => "ask-me",
            Self::NotAllowed => "not-allowed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|permission| permission.key() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroup {
    Read,
    Worktree,
    Reviews,
    Tickets,
    Delivery,
}

impl ToolGroup {
    pub const ALL: [Self; 5] =
        [Self::Read, Self::Worktree, Self::Reviews, Self::Tickets, Self::Delivery];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Worktree => "worktree",
            Self::Reviews => "reviews",
            Self::Tickets => "tickets",
            Self::Delivery => "delivery",
        }
    }

    const fn of(tool: GitVaneTool) -> Self {
        match tool {
            GitVaneTool::RepositoryStatus
            | GitVaneTool::CommitDiff
            | GitVaneTool::CodeGrep
            | GitVaneTool::CodeTree
            | GitVaneTool::BlobRead
            | GitVaneTool::CodeSearch => Self::Read,
            GitVaneTool::ConflictProposal => Self::Worktree,
            GitVaneTool::ReviewSuggestionDraft => Self::Reviews,
            GitVaneTool::TeamDocumentEdge => Self::Tickets,
            GitVaneTool::CommitProposal => Self::Delivery,
        }
    }

    const fn start_value(self) -> ToolPermission {
        match self {
            Self::Read => ToolPermission::Allowed,
            Self::Worktree | Self::Reviews | Self::Tickets | Self::Delivery => {
                ToolPermission::AskMe
            }
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.key() == value)
    }

    fn tools(self) -> impl Iterator<Item = GitVaneTool> {
        GitVaneTool::ALL.into_iter().filter(move |tool| Self::of(*tool) == self)
    }
}

pub type ToolPermissions = Vec<(ToolGroup, Option<ToolPermission>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolSettings {
    pub permissions: ToolPermissions,
    pub notes_allowed: bool,
    pub web_allowed: bool,
}

pub fn switch_allowed(store: &SqlStore, repository_identity: &str, switch: &str) -> Result<bool> {
    Ok(store::repository_configuration(store, repository_identity)?.is_some_and(|held| {
        held.rules()
            .iter()
            .any(|rule| rule.enabled && rule.id == switch && rule.value == RULE_VALUE)
    }))
}

pub fn set_switch(store: &SqlStore, common: &Path, switch: &str, allowed: bool) -> Result<()> {
    let identity = repository_identity_from_directory(common)?;
    store::update_repository_configuration(store, identity.as_str(), |current| {
        let mut rules = current.rules().to_vec();
        rules.retain(|rule| rule.id != switch);
        if allowed {
            rules.push(ConfigurationRule {
                id: switch.to_owned(),
                enabled: true,
                value: RULE_VALUE.to_owned(),
            });
        }
        RepositoryConfiguration::new_with_servers(
            current.scope().clone(),
            rules,
            current.skills().to_vec(),
            current.mcp_policy().clone(),
            current.mcp_servers().to_vec(),
        )
        .map_err(|reason| Error::RepositoryConfiguration { reason })
    })
}

pub fn show_provider_web_allowed(store: &SqlStore, common: &Path) -> Result<bool> {
    let identity = repository_identity_from_directory(common)?;
    switch_allowed(store, identity.as_str(), PROVIDER_WEB_RULE_ID)
}

pub fn set_provider_web_allowed(store: &SqlStore, common: &Path, allowed: bool) -> Result<()> {
    set_switch(store, common, PROVIDER_WEB_RULE_ID, allowed)
}

fn rule_id(tool: GitVaneTool) -> String {
    format!("{RULE_PREFIX}{}", tool.wire_name())
}

fn names(entry: &McpPolicyEntry, tool: GitVaneTool) -> bool {
    entry.server == HOST_TOOL_SERVER && entry.tool == tool.wire_name()
}

fn place(
    rules: &mut Vec<ConfigurationRule>,
    entries: &mut Vec<McpPolicyEntry>,
    tool: GitVaneTool,
    permission: ToolPermission,
) {
    let id = rule_id(tool);
    rules.retain(|rule| rule.id != id);
    entries.retain(|entry| !names(entry, tool));
    entries.push(McpPolicyEntry {
        server: HOST_TOOL_SERVER.to_owned(),
        tool: tool.wire_name().to_owned(),
        decision: match permission {
            ToolPermission::Allowed | ToolPermission::AskMe => McpDecision::Allow,
            ToolPermission::NotAllowed => McpDecision::Deny,
        },
    });
    if permission == ToolPermission::Allowed {
        rules.push(ConfigurationRule { id, enabled: true, value: RULE_VALUE.to_owned() });
    }
}

fn place_all(
    effective: &mut EffectiveConfiguration,
    tools: impl IntoIterator<Item = GitVaneTool>,
    permission: impl Fn(GitVaneTool) -> ToolPermission,
) {
    let entries = &mut effective.mcp_policy.entries;
    for tool in tools {
        place(&mut effective.rules, entries, tool, permission(tool));
    }
    effective.rules.sort_by(|left, right| left.id.cmp(&right.id));
    entries.sort_by(|left, right| (&left.server, &left.tool).cmp(&(&right.server, &right.tool)));
}

fn add_start_values(effective: &mut EffectiveConfiguration) {
    let unset: Vec<_> = GitVaneTool::ALL
        .into_iter()
        .filter(|tool| !effective.mcp_policy.entries.iter().any(|entry| names(entry, *tool)))
        .collect();
    place_all(effective, unset, |tool| ToolGroup::of(tool).start_value());
}

async fn stored_configuration(
    store: &SqlStore,
    common: &Path,
    context: &ResolutionContext,
) -> Result<EffectiveConfiguration> {
    let identity = repository_identity_from_directory(common)?;
    let layers = store.list_repository_configurations(identity.as_str()).await?;
    resolve_configuration(&layers, context).map_err(|_| Error::AgentTooling {
        reason: AgentToolingRejection::ServerActivationRejected,
    })
}

pub async fn effective_configuration(
    store: &SqlStore,
    common: &Path,
    context: &ResolutionContext,
) -> Result<EffectiveConfiguration> {
    let mut effective = stored_configuration(store, common, context).await?;
    match show_repository_choice(store, common)? {
        None => {}
        Some(RepositoryAgentChoice::NotAllowed) => {
            place_all(&mut effective, GitVaneTool::ALL, |_| ToolPermission::NotAllowed);
        }
        Some(RepositoryAgentChoice::OnThisComputer | RepositoryAgentChoice::InMicroVm) => {
            add_start_values(&mut effective);
        }
    }
    Ok(effective)
}

pub fn tool_permission(effective: &EffectiveConfiguration, tool: GitVaneTool) -> ToolPermission {
    if !effective.permits(HOST_TOOL_SERVER, tool.wire_name()) {
        return ToolPermission::NotAllowed;
    }
    let id = rule_id(tool);
    if effective.rules.iter().any(|rule| rule.enabled && rule.id == id && rule.value == RULE_VALUE)
    {
        ToolPermission::Allowed
    } else {
        ToolPermission::AskMe
    }
}

pub fn host_grant(
    approved: &RunToolGrant,
    role: AgentRole,
    effective: &EffectiveConfiguration,
) -> Result<RunToolGrant> {
    let tools = RoleToolTemplate::new(role)
        .tools()
        .iter()
        .copied()
        .filter(|tool| {
            approved.approved_tools().contains(tool)
                || tool_permission(effective, *tool) == ToolPermission::Allowed
        })
        .collect();
    RunToolGrant::new(
        approved.run_id(),
        approved.fence(),
        approved.configuration_digest().to_owned(),
        tools,
        approved.expires_at_ms(),
    )
}

pub async fn show_tool_permissions(store: &SqlStore, common: &Path) -> Result<ToolPermissions> {
    let mut effective = stored_configuration(store, common, &ResolutionContext::default()).await?;
    add_start_values(&mut effective);
    Ok(ToolGroup::ALL
        .into_iter()
        .map(|group| {
            let shared = ToolPermission::ALL.into_iter().find(|permission| {
                group.tools().all(|tool| tool_permission(&effective, tool) == *permission)
            });
            (group, shared)
        })
        .collect())
}

pub fn set_tool_permission(
    store: &SqlStore,
    common: &Path,
    group: ToolGroup,
    permission: ToolPermission,
) -> Result<()> {
    let identity = repository_identity_from_directory(common)?;
    store::update_repository_configuration(store, identity.as_str(), |current| {
        let mut rules = current.rules().to_vec();
        let mut policy = current.mcp_policy().clone();
        for tool in group.tools() {
            place(&mut rules, &mut policy.entries, tool, permission);
        }
        RepositoryConfiguration::new_with_servers(
            current.scope().clone(),
            rules,
            current.skills().to_vec(),
            policy,
            current.mcp_servers().to_vec(),
        )
        .map_err(|reason| Error::RepositoryConfiguration { reason })
    })
}
