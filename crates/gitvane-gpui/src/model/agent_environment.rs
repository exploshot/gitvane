use shared_types::account_registry::AccountRegistry;
use workspace_runtime::agent_environment::{AgentEnvironmentStatus, AgentHostApprovalStatus};

use super::load_gate::{Begin, PanelGate};
use super::managed::row;
use super::{ConsequenceView, ManagedRow, ManagementConfirmation};
use crate::copy;
use crate::messages::escape_control;

pub const DETAIL_TAB_ENVIRONMENT: &str = "environment";
pub const DETAIL_TAB_POOL: &str = "pool";
const AGENT_POOL_ROW_PREFIX: &str = "agent-pool-row-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentAction {
    Refresh,
    Rebuild,
    Prune,
    RequestApproval,
    ConfirmApproval,
    DismissApproval,
}

type Rows = Vec<(&'static str, String)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentView {
    Waiting,
    NotConfigured,
    Ready { facts: Rows, hosts: Rows, approved: bool },
}

#[derive(Debug, Default)]
pub struct AgentEnvironmentModel {
    environment: PanelGate<(AgentEnvironmentStatus, AgentHostApprovalStatus), ()>,
    pub pool: PanelGate<(usize, Vec<ManagedRow>), ()>,
    busy: bool,
    approving: bool,
}

fn host_rows(approval: &AgentHostApprovalStatus) -> Rows {
    let rows = |label, hosts: &[String]| {
        hosts.iter().map(|host| (label, escape_control(host))).collect::<Vec<_>>()
    };
    let mut all = rows(copy::AGENT_ENV_HOST_SETUP, &approval.setup_hosts);
    all.extend(rows(copy::AGENT_ENV_HOST_AGENT, &approval.hosts));
    all
}

impl AgentEnvironmentModel {
    pub fn environment_idle(&self) -> bool {
        self.environment.ready().is_none() && !self.busy()
    }

    pub fn begin_environment(&mut self) -> bool {
        self.environment.begin(()) != Begin::Deferred
    }

    pub fn apply_environment(
        &mut self,
        status: AgentEnvironmentStatus,
        approval: AgentHostApprovalStatus,
    ) {
        self.environment.apply(Some(()), (), (status, approval));
    }

    pub fn fail_environment(&mut self) {
        self.environment.fail(Some(()));
    }

    pub fn begin_pool(&mut self) -> bool {
        self.pool.begin(()) != Begin::Deferred
    }

    pub fn apply_pool(&mut self, registry: &AccountRegistry, concurrency: usize) {
        let rows = registry
            .accounts()
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                row(
                    format!("{AGENT_POOL_ROW_PREFIX}{index}"),
                    escape_control(&profile.label),
                    copy::agent_pool_row_meta(
                        copy::tool_name(profile.tool),
                        profile.concurrency_cap,
                        profile.enabled,
                    ),
                    Vec::new(),
                )
            })
            .collect();
        self.pool.apply(Some(()), (), (concurrency, rows));
    }

    pub fn fail_pool(&mut self) {
        self.pool.fail(Some(()));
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
            Some((_, approval)) if !approval.approved => approval.host_set_digest.clone(),
            _ => None,
        }
    }

    pub fn pending_approval(&self) -> Option<(ManagementConfirmation, ConsequenceView)> {
        let subject = self.approval_digest().filter(|_| self.approving)?;
        let (_, approval) = self.environment.ready()?;
        let lines = host_rows(approval)
            .iter()
            .map(|(label, host)| copy::agent_env_host_line(label, host).into())
            .collect();
        let text = ManagementConfirmation {
            title: copy::AGENT_ENV_APPROVE_TITLE,
            warning: copy::AGENT_ENV_APPROVE_WARNING,
            confirm: copy::CONSENT_APPROVE,
            subject,
        };
        Some((text, ConsequenceView { lines, ..ConsequenceView::none() }))
    }

    pub fn environment_view(&self) -> EnvironmentView {
        match self.environment.ready() {
            None => EnvironmentView::Waiting,
            Some((status, _)) if !status.configured => EnvironmentView::NotConfigured,
            Some((status, approval)) => {
                let mut facts = vec![
                    (copy::AGENT_ENV_FACT_CACHED, copy::agent_env_yes_no(status.cached).to_owned()),
                    (copy::AGENT_ENV_FACT_ENTRIES, status.cache.entries.to_string()),
                    (copy::AGENT_ENV_FACT_SIZE, copy::consent_bytes(status.cache.bytes)),
                ];
                if let Some(key) = &status.snapshot_key {
                    facts.insert(0, (copy::AGENT_ENV_FACT_SNAPSHOT, escape_control(key)));
                }
                if let Some(digest) = &approval.host_set_digest {
                    facts.push((copy::AGENT_ENV_FACT_DIGEST, escape_control(digest)));
                }
                let (hosts, approved) = (host_rows(approval), approval.approved);
                EnvironmentView::Ready { facts, hosts, approved }
            }
        }
    }
}
