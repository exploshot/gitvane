use shared_types::account_registry::AccountRegistry;
use workspace_runtime::agent_environment::{AgentEnvironmentStatus, AgentHostApprovalStatus};

use crate::copy;
use crate::messages::escape_control;

pub const DETAIL_TAB_ENVIRONMENT: &str = "environment";
pub const DETAIL_TAB_POOL: &str = "pool";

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
enum Load<T> {
    Idle,
    Loading,
    Failed,
    Ready(T),
}

impl<T> Default for Load<T> {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolRow {
    pub label: String,
    pub meta: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentReady {
    pub facts: Vec<(&'static str, String)>,
    pub setup_hosts: Vec<String>,
    pub agent_hosts: Vec<String>,
    pub approved: bool,
    pub approvable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentView {
    NoRepository,
    Pending,
    Unreadable,
    NotConfigured,
    Ready(EnvironmentReady),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolView {
    Pending,
    Unreadable,
    Empty,
    Ready { facts: Vec<(&'static str, String)>, rows: Vec<PoolRow> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub digest: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Default)]
pub struct AgentEnvironmentModel {
    repository_available: bool,
    environment: Load<(AgentEnvironmentStatus, AgentHostApprovalStatus)>,
    pool: Load<(Vec<PoolRow>, usize)>,
    busy: bool,
    approving: bool,
}

fn yes_no(value: bool) -> String {
    (if value { copy::AGENT_ENV_YES } else { copy::AGENT_ENV_NO }).to_owned()
}

fn displayed(hosts: &[String]) -> Vec<String> {
    hosts.iter().map(|host| escape_control(host)).collect()
}

impl AgentEnvironmentModel {
    pub fn reset(&mut self, repository_available: bool) {
        *self = Self { repository_available, ..Self::default() };
    }

    pub fn repository_available(&self) -> bool {
        self.repository_available
    }

    pub fn environment_idle(&self) -> bool {
        self.repository_available && matches!(self.environment, Load::Idle)
    }

    pub fn pool_idle(&self) -> bool {
        matches!(self.pool, Load::Idle | Load::Failed)
    }

    pub fn begin_environment(&mut self) {
        self.environment = Load::Loading;
    }

    pub fn apply_environment(
        &mut self,
        status: AgentEnvironmentStatus,
        approval: AgentHostApprovalStatus,
    ) {
        self.environment = Load::Ready((status, approval));
    }

    pub fn fail_environment(&mut self) {
        self.environment = Load::Failed;
    }

    pub fn begin_pool(&mut self) {
        self.pool = Load::Loading;
    }

    pub fn apply_pool(&mut self, registry: &AccountRegistry) {
        let rows = registry
            .accounts()
            .iter()
            .map(|profile| PoolRow {
                label: escape_control(&profile.label),
                meta: copy::agent_pool_row_meta(
                    copy::tool_name(profile.tool),
                    profile.concurrency_cap,
                ),
                enabled: profile.enabled,
            })
            .collect();
        let concurrency = registry
            .accounts()
            .iter()
            .filter(|profile| profile.enabled)
            .map(|profile| profile.concurrency_cap)
            .sum();
        self.pool = Load::Ready((rows, concurrency));
    }

    pub fn fail_pool(&mut self) {
        self.pool = Load::Failed;
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn configured(&self) -> bool {
        matches!(&self.environment, Load::Ready((status, _)) if status.configured)
    }

    pub fn request_approval(&mut self) {
        self.approving = self.approval_digest().is_some();
    }

    pub fn dismiss_approval(&mut self) {
        self.approving = false;
    }

    pub fn approval_digest(&self) -> Option<String> {
        match &self.environment {
            Load::Ready((_, approval)) if !approval.approved => approval.host_set_digest.clone(),
            _ => None,
        }
    }

    pub fn pending_approval(&self) -> Option<ApprovalRequest> {
        let digest = self.approval_digest().filter(|_| self.approving)?;
        let Load::Ready((_, approval)) = &self.environment else {
            return None;
        };
        let lines = displayed(&approval.setup_hosts)
            .into_iter()
            .chain(displayed(&approval.hosts))
            .collect();
        Some(ApprovalRequest { digest, lines })
    }

    pub fn environment_view(&self) -> EnvironmentView {
        if !self.repository_available {
            return EnvironmentView::NoRepository;
        }
        match &self.environment {
            Load::Idle | Load::Loading => EnvironmentView::Pending,
            Load::Failed => EnvironmentView::Unreadable,
            Load::Ready((status, _)) if !status.configured => EnvironmentView::NotConfigured,
            Load::Ready((status, approval)) => {
                let mut facts = vec![
                    (copy::AGENT_ENV_FACT_CONFIGURED, yes_no(status.configured)),
                    (copy::AGENT_ENV_FACT_CACHED, yes_no(status.cached)),
                    (copy::AGENT_ENV_FACT_ENTRIES, status.cache.entries.to_string()),
                    (copy::AGENT_ENV_FACT_SIZE, copy::consent_bytes(status.cache.bytes)),
                ];
                if let Some(key) = &status.snapshot_key {
                    facts.insert(1, (copy::AGENT_ENV_FACT_SNAPSHOT, escape_control(key)));
                }
                if let Some(digest) = &approval.host_set_digest {
                    facts.push((copy::AGENT_ENV_FACT_DIGEST, escape_control(digest)));
                }
                EnvironmentView::Ready(EnvironmentReady {
                    facts,
                    setup_hosts: displayed(&approval.setup_hosts),
                    agent_hosts: displayed(&approval.hosts),
                    approved: approval.approved,
                    approvable: self.approval_digest().is_some(),
                })
            }
        }
    }

    pub fn pool_view(&self) -> PoolView {
        match &self.pool {
            Load::Idle | Load::Loading => PoolView::Pending,
            Load::Failed => PoolView::Unreadable,
            Load::Ready((rows, _)) if rows.is_empty() => PoolView::Empty,
            Load::Ready((rows, concurrency)) => PoolView::Ready {
                facts: vec![
                    (copy::AGENT_POOL_FACT_ACCOUNTS, rows.len().to_string()),
                    (copy::AGENT_POOL_FACT_CONCURRENCY, concurrency.to_string()),
                ],
                rows: rows.clone(),
            },
        }
    }
}
