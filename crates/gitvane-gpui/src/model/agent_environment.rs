use shared_types::account_registry::AccountRegistry;
use workspace_runtime::agent_environment::{AgentEnvironmentStatus, AgentHostApprovalStatus};

use super::load_gate::PanelGate;
use super::managed::row;
use super::{ConsequenceView, ManagedRow, ManagementConfirmation};
use crate::copy;
use crate::messages::escape_control;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentAction {
    Refresh,
    Rebuild,
    Prune,
    RequestApproval,
    ConfirmApproval,
    DismissApproval,
}

#[derive(Debug, Default)]
pub struct AgentEnvironmentModel {
    pub environment: PanelGate<(AgentEnvironmentStatus, AgentHostApprovalStatus), ()>,
    pub pool: PanelGate<(usize, Vec<ManagedRow>), ()>,
    busy: bool,
    approving: bool,
}

pub fn approval_rows(approval: &AgentHostApprovalStatus) -> Vec<(&'static str, String)> {
    let rows = |label, values: &[String]| {
        values.iter().map(|value| (label, escape_control(value))).collect::<Vec<_>>()
    };
    let mut all = rows(copy::AGENT_ENV_SETUP_COMMAND, &approval.setup_commands);
    all.extend(rows(copy::AGENT_ENV_HOST_SETUP, &approval.setup_hosts));
    all.extend(rows(copy::AGENT_ENV_HOST_AGENT, &approval.hosts));
    all
}

impl AgentEnvironmentModel {
    pub fn environment_idle(&self) -> bool {
        self.environment.ready().is_none() && !self.busy()
    }

    pub fn apply_pool(&mut self, registry: &AccountRegistry, concurrency: usize) {
        let rows = registry
            .accounts()
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                row(
                    format!("agent-pool-row-{index}"),
                    escape_control(&profile.label),
                    copy::agent_pool_row_meta(
                        copy::tool_name(profile.tool),
                        profile.concurrency_cap,
                        profile.enabled,
                    ),
                    Vec::new(),
                    &copy::ABOUT_ROW_POOL_ACCOUNT,
                )
            })
            .collect();
        self.pool.finish((concurrency, rows));
    }

    pub fn busy(&self) -> bool {
        self.busy || self.environment.loading()
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn enabled(&self, action: EnvironmentAction) -> bool {
        let configured = matches!(self.environment.ready(), Some((status, _)) if status.configured);
        !self.busy() && (action != EnvironmentAction::Rebuild || configured)
    }

    pub fn request_approval(&mut self) {
        self.approving = self.approval_digest().is_some();
    }

    pub fn dismiss_approval(&mut self) {
        self.approving = false;
    }

    pub fn approval_digest(&self) -> Option<String> {
        match self.environment.ready() {
            Some((_, approval)) if !approval.approved => approval.approval_digest.clone(),
            _ => None,
        }
    }

    pub fn pending_approval(&self) -> Option<(ManagementConfirmation, ConsequenceView)> {
        let subject = self.approval_digest().filter(|_| self.approving)?;
        let (_, approval) = self.environment.ready()?;
        let lines = approval_rows(approval)
            .iter()
            .map(|(label, value)| copy::agent_env_approval_line(label, value).into())
            .collect();
        let text = ManagementConfirmation {
            title: copy::AGENT_ENV_APPROVE_TITLE,
            warning: copy::AGENT_ENV_APPROVE_WARNING,
            confirm: copy::CONSENT_APPROVE,
            subject,
        };
        Some((text, ConsequenceView { lines, ..ConsequenceView::none() }))
    }
}
