use std::path::PathBuf;

use shared_errors::environment_approval_commit;
use shared_types::AgentRun;
use shared_types::account_registry::AccountRegistry;
use shared_types::agent_runtime::RunFailure;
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

#[derive(Debug)]
pub struct RunEnvironment {
    pub path: PathBuf,
    pub commit: String,
    pub approval: AgentHostApprovalStatus,
}

pub fn refused_commit(run: &AgentRun) -> Option<&str> {
    match run.failure.as_ref()? {
        RunFailure::Validation { reason } => environment_approval_commit(reason),
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct AgentEnvironmentModel {
    run: Option<RunEnvironment>,
    pub environment: PanelGate<(AgentEnvironmentStatus, AgentHostApprovalStatus), ()>,
    pub pool: PanelGate<(usize, Vec<ManagedRow>), ()>,
    busy: bool,
    approving: bool,
}

pub fn approval_rows(approval: &AgentHostApprovalStatus) -> Vec<(&'static str, String)> {
    let rows = |label, values: &[String]| {
        values.iter().map(|value| (label, escape_control(value))).collect::<Vec<_>>()
    };
    let mut all = rows(copy::AGENT_ENV_SETUP_COMMAND.as_str(), &approval.setup_commands);
    all.extend(rows(copy::AGENT_ENV_HOST_SETUP.as_str(), &approval.setup_hosts));
    all.extend(rows(copy::AGENT_ENV_HOST_AGENT.as_str(), &approval.hosts));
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
                        copy::tool_name(profile.tool).as_str(),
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

    pub fn ask_for_run(&mut self, run: RunEnvironment) -> bool {
        let open = !run.approval.approved;
        if open {
            self.run = Some(run);
            self.approving = true;
        }
        open
    }

    pub fn take_run(&mut self) -> Option<RunEnvironment> {
        self.run.take()
    }

    pub fn dismiss_approval(&mut self) {
        self.approving = false;
        self.run = None;
    }

    pub fn approval_digest(&self) -> Option<String> {
        match self.environment.ready() {
            Some((_, approval)) if !approval.approved => approval.approval_digest.clone(),
            _ => None,
        }
    }

    pub fn pending_approval(&self) -> Option<(ManagementConfirmation, ConsequenceView)> {
        let approval = match &self.run {
            Some(run) => &run.approval,
            None => &self.environment.ready()?.1,
        };
        let subject = approval.approval_digest.clone().filter(|_| self.approving)?;
        let lines = approval_rows(approval)
            .iter()
            .map(|(label, value)| copy::agent_env_approval_line(label, value).into())
            .collect();
        let text = ManagementConfirmation {
            title: copy::AGENT_ENV_APPROVE_TITLE.as_str(),
            warning: copy::AGENT_ENV_APPROVE_WARNING.as_str(),
            confirm: copy::CONSENT_APPROVE.as_str(),
            subject,
        };
        Some((text, ConsequenceView { lines, ..ConsequenceView::none() }))
    }
}
