use serde::Serialize;
use shared_errors::{Error, FlowRejection, Result};
use shared_types::account_registry::{
    AccountProfile, AccountRegistry, KeyAccountUse, RunSpendingLimit,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::flow::{FlowDefinition, FlowNodeType};
use store::SqlStore;

use crate::agent_run_accounts::{account_usable, tool_for_cli};
use crate::flows::FlowAgent;

const SINGLE_AGENT: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowSpending {
    pub agents: u64,
    pub usd_cents: u64,
    pub tokens: u64,
}

impl std::fmt::Display for FlowSpending {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let limits: Vec<String> =
            [RunSpendingLimit::UsdCents(self.usd_cents), RunSpendingLimit::Tokens(self.tokens)]
                .into_iter()
                .filter(|limit| limit.amount() > 0)
                .map(|limit| limit.to_string())
                .collect();
        write!(formatter, "{} for {} agents paid by key", limits.join(" and "), self.agents)
    }
}

fn may_be_paid_by(agent: &FlowAgent, account: &AccountProfile) -> bool {
    let automatic = account.enabled
        && matches!(account.key_account_use, KeyAccountUse::WhenNeeded | KeyAccountUse::First)
        && account_usable(account);
    account.paid_by_key()
        && match agent {
            FlowAgent::Account(chosen) => chosen == &account.id,
            FlowAgent::Automatic => automatic,
            FlowAgent::Chosen { cli, .. } => automatic && tool_for_cli(*cli) == account.tool,
        }
}

pub fn automatic_may_pay_by_key(registry: &AccountRegistry) -> bool {
    registry.accounts().iter().any(|account| may_be_paid_by(&FlowAgent::Automatic, account))
}

impl FlowSpending {
    pub fn of(definition: &FlowDefinition, registry: &AccountRegistry) -> Result<Self> {
        let mut total = Self::default();
        for node in &definition.nodes {
            let agents = match node.kind {
                FlowNodeType::AgentsRun => node
                    .settings
                    .concurrency
                    .ok_or(Error::Flow { reason: FlowRejection::Settings })?,
                FlowNodeType::AgentsPlan | FlowNodeType::AgentsReview => SINGLE_AGENT,
                FlowNodeType::PackageReceived
                | FlowNodeType::ControlRetry
                | FlowNodeType::ControlAttention
                | FlowNodeType::DeliveryHarvest
                | FlowNodeType::DeliveryIntegrate
                | FlowNodeType::ReleaseFetch
                | FlowNodeType::ReleasePromote
                | FlowNodeType::ReleaseTag
                | FlowNodeType::ReleasePush
                | FlowNodeType::ReleaseCommand
                | FlowNodeType::DeliveryCleanup => continue,
            };
            let agent = match node.settings.provider.as_deref() {
                Some(value) => FlowAgent::parse(value)?,
                None => FlowAgent::Automatic,
            };
            let mut most = Self::default();
            for account in registry.accounts().iter().filter(|key| may_be_paid_by(&agent, key)) {
                let limit = account
                    .run_spending_limit()
                    .map_err(|reason| Error::AccountRegistry { reason })?;
                match limit {
                    Some(RunSpendingLimit::UsdCents(cents)) => {
                        most.usd_cents = most.usd_cents.max(cents);
                    }
                    Some(RunSpendingLimit::Tokens(tokens)) => {
                        most.tokens = most.tokens.max(tokens);
                    }
                    None => {}
                }
            }
            if most != Self::default() {
                let agents = u64::from(agents);
                total.agents = total.agents.saturating_add(agents);
                total.usd_cents =
                    total.usd_cents.saturating_add(most.usd_cents.saturating_mul(agents));
                total.tokens = total.tokens.saturating_add(most.tokens.saturating_mul(agents));
            }
        }
        Ok(total)
    }
}

pub async fn flow_limit_for_run(
    store: &SqlStore,
    run_id: AgentRunId,
    limit: RunSpendingLimit,
) -> Result<Option<RunSpendingLimit>> {
    let Some(execution) = store.get_flow_execution_for_run(run_id.to_hex()).await? else {
        return Ok(None);
    };
    let registry = store.load_configured_account_registry()?;
    let total = FlowSpending::of(&execution.definition, &registry)?;
    Ok(Some(match limit {
        RunSpendingLimit::UsdCents(_) => RunSpendingLimit::UsdCents(total.usd_cents),
        RunSpendingLimit::Tokens(_) => RunSpendingLimit::Tokens(total.tokens),
    }))
}
