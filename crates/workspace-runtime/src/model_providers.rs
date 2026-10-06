use agents::{AccountPool, CoolingUntil, PoolAccountStatus, SystemAccountPoolClock};
use serde::Serialize;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{AccountCredentialReference, AccountToolKind};
use specta::Type;
use std::sync::Arc;
use store::SqlStore;

#[derive(Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderLane {
    Subscription,
    ApiKey,
    Local,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderCooling {
    pub until_ms: i64,
    pub estimated: bool,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderAccount {
    pub id: String,
    pub tool: AccountToolKind,
    pub label: String,
    pub lane: ModelProviderLane,
    pub enabled: bool,
    pub concurrency_cap: usize,
    pub model_families: Vec<String>,
    pub running: usize,
    pub cooling: Option<ModelProviderCooling>,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderSnapshot {
    pub accounts: Vec<ModelProviderAccount>,
    pub available_capacity: usize,
    pub cooling_capacity: usize,
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

pub fn snapshot(store: Arc<SqlStore>) -> Result<ModelProviderSnapshot> {
    let registry = store.load_configured_account_registry()?;
    if registry.accounts().is_empty() {
        return Ok(ModelProviderSnapshot {
            accounts: Vec::new(),
            available_capacity: 0,
            cooling_capacity: 0,
        });
    }
    let pool = AccountPool::load_existing(store, Arc::new(SystemAccountPoolClock))?
        .ok_or_else(unavailable)?;
    let statuses = pool.snapshot()?;
    if statuses.len() != registry.accounts().len() {
        return Err(unavailable());
    }
    let mut available_capacity = 0usize;
    let mut cooling_capacity = 0usize;
    let mut accounts = Vec::with_capacity(statuses.len());
    for profile in registry.accounts() {
        let status =
            statuses.iter().find(|entry| entry.id == profile.id).ok_or_else(unavailable)?;
        let lane = match &profile.credential {
            AccountCredentialReference::SubscriptionProfile => ModelProviderLane::Subscription,
            AccountCredentialReference::ApiKey { .. } => ModelProviderLane::ApiKey,
            AccountCredentialReference::Endpoint { .. } => ModelProviderLane::Local,
        };
        if status.enabled {
            if status.cooling.is_some() {
                cooling_capacity =
                    cooling_capacity.checked_add(status.concurrency_cap).ok_or_else(unavailable)?;
            } else {
                available_capacity = available_capacity
                    .checked_add(status.concurrency_cap - status.running)
                    .ok_or_else(unavailable)?;
            }
        }
        accounts.push(account_view(profile, status, lane));
    }
    Ok(ModelProviderSnapshot { accounts, available_capacity, cooling_capacity })
}

fn account_view(
    profile: &shared_types::account_registry::AccountProfile,
    status: &PoolAccountStatus,
    lane: ModelProviderLane,
) -> ModelProviderAccount {
    let cooling = status.cooling.map(|until| match until {
        CoolingUntil::Stated(at) => ModelProviderCooling { until_ms: at.value(), estimated: false },
        CoolingUntil::Estimated(at) => {
            ModelProviderCooling { until_ms: at.value(), estimated: true }
        }
    });
    ModelProviderAccount {
        id: profile.id.as_str().to_owned(),
        tool: profile.tool,
        label: profile.label.clone(),
        lane,
        enabled: status.enabled,
        concurrency_cap: status.concurrency_cap,
        model_families: status.model_families.clone(),
        running: status.running,
        cooling,
    }
}
