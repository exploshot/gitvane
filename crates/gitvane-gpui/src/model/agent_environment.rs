use shared_types::account_registry::AccountRegistry;
use workspace_runtime::agent_environment::{AgentEnvironmentStatus, AgentHostApprovalStatus};

use super::ManagedRow;
use super::managed::row;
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

type HostRows = Vec<(&'static str, String)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentReady {
    pub facts: Vec<(&'static str, String)>,
    pub hosts: HostRows,
    pub approved: bool,
    pub approvable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentView {
    Waiting,
    NotConfigured,
    Ready(EnvironmentReady),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolView {
    Waiting,
    Empty,
    Ready { concurrency: String, rows: Vec<ManagedRow> },
}

#[derive(Debug, Default)]
pub struct AgentEnvironmentModel {
    environment: Option<(AgentEnvironmentStatus, AgentHostApprovalStatus)>,
    pool: Option<(Vec<ManagedRow>, usize)>,
    environment_loading: bool,
    pool_loading: bool,
    busy: bool,
    approving: bool,
}

fn yes_no(value: bool) -> String {
    (if value { copy::AGENT_ENV_YES } else { copy::AGENT_ENV_NO }).to_owned()
}

fn host_rows(approval: &AgentHostApprovalStatus) -> HostRows {
    let rows = |label, hosts: &[String]| {
        hosts.iter().map(|host| (label, escape_control(host))).collect::<Vec<_>>()
    };
    let mut all = rows(copy::AGENT_ENV_HOST_SETUP, &approval.setup_hosts);
    all.extend(rows(copy::AGENT_ENV_HOST_AGENT, &approval.hosts));
    all
}

impl AgentEnvironmentModel {
    pub fn environment_idle(&self) -> bool {
        self.environment.is_none() && !self.environment_loading
    }

    pub fn pool_idle(&self) -> bool {
        !self.pool_loading
    }

    pub fn begin_environment(&mut self) -> bool {
        !std::mem::replace(&mut self.environment_loading, true)
    }

    pub fn apply_environment(
        &mut self,
        status: AgentEnvironmentStatus,
        approval: AgentHostApprovalStatus,
    ) {
        self.environment_loading = false;
        self.environment = Some((status, approval));
    }

    pub fn fail_environment(&mut self) {
        self.environment_loading = false;
    }

    pub fn begin_pool(&mut self) {
        self.pool_loading = true;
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
        self.pool_loading = false;
        self.pool = Some((rows, concurrency));
    }

    pub fn fail_pool(&mut self) {
        self.pool_loading = false;
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn configured(&self) -> bool {
        matches!(&self.environment, Some((status, _)) if status.configured)
    }

    pub fn request_approval(&mut self) {
        self.approving = self.approval_digest().is_some();
    }

    pub fn dismiss_approval(&mut self) {
        self.approving = false;
    }

    pub fn approval_digest(&self) -> Option<String> {
        match &self.environment {
            Some((_, approval)) if !approval.approved => approval.host_set_digest.clone(),
            _ => None,
        }
    }

    pub fn pending_approval(&self) -> Option<(String, Vec<String>)> {
        let digest = self.approval_digest().filter(|_| self.approving)?;
        let (_, approval) = self.environment.as_ref()?;
        let lines = host_rows(approval)
            .iter()
            .map(|(label, host)| copy::agent_env_host_line(label, host))
            .collect();
        Some((digest, lines))
    }

    pub fn environment_view(&self) -> EnvironmentView {
        match &self.environment {
            None => EnvironmentView::Waiting,
            Some((status, _)) if !status.configured => EnvironmentView::NotConfigured,
            Some((status, approval)) => {
                let mut facts = vec![
                    (copy::AGENT_ENV_FACT_CACHED, yes_no(status.cached)),
                    (copy::AGENT_ENV_FACT_ENTRIES, status.cache.entries.to_string()),
                    (copy::AGENT_ENV_FACT_SIZE, copy::consent_bytes(status.cache.bytes)),
                ];
                if let Some(key) = &status.snapshot_key {
                    facts.insert(0, (copy::AGENT_ENV_FACT_SNAPSHOT, escape_control(key)));
                }
                if let Some(digest) = &approval.host_set_digest {
                    facts.push((copy::AGENT_ENV_FACT_DIGEST, escape_control(digest)));
                }
                EnvironmentView::Ready(EnvironmentReady {
                    facts,
                    hosts: host_rows(approval),
                    approved: approval.approved,
                    approvable: self.approval_digest().is_some(),
                })
            }
        }
    }

    pub fn pool_view(&self) -> PoolView {
        match &self.pool {
            None => PoolView::Waiting,
            Some((rows, _)) if rows.is_empty() => PoolView::Empty,
            Some((rows, concurrency)) => {
                PoolView::Ready { concurrency: concurrency.to_string(), rows: rows.clone() }
            }
        }
    }
}
