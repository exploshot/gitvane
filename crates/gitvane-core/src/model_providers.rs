use agents::{AccountPool, CoolingUntil, PoolAccountStatus, SystemAccountPoolClock};
use serde::Serialize;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{AccountCredentialReference, AccountProfile, AccountToolKind};
use specta::Type;
use std::path::Path;
use std::sync::Arc;
use store::{AccountRegistryMutation, SqlStore};

const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";

#[derive(Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderAvailability {
    Ready,
    SignedIn,
    SignedOut,
    Unreachable,
    Unavailable,
}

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
    pub availability: ModelProviderAvailability,
    pub login_command: Option<String>,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderSnapshot {
    pub revision: String,
    pub accounts: Vec<ModelProviderAccount>,
    pub available_capacity: usize,
    pub cooling_capacity: usize,
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

pub fn snapshot(store: Arc<SqlStore>, profile_root: &Path) -> Result<ModelProviderSnapshot> {
    let (registry, revision) = store.load_configured_account_registry_revision()?;
    if registry.accounts().is_empty() {
        return Ok(ModelProviderSnapshot {
            revision,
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
        let account = account_view(profile, status, lane, profile_root)?;
        if status.enabled
            && matches!(
                account.availability,
                ModelProviderAvailability::Ready | ModelProviderAvailability::SignedIn
            )
        {
            if status.cooling.is_some() {
                cooling_capacity =
                    cooling_capacity.checked_add(status.concurrency_cap).ok_or_else(unavailable)?;
            } else {
                available_capacity = available_capacity
                    .checked_add(status.concurrency_cap.saturating_sub(status.running))
                    .ok_or_else(unavailable)?;
            }
        }
        accounts.push(account);
    }
    Ok(ModelProviderSnapshot { revision, accounts, available_capacity, cooling_capacity })
}

pub fn mutate(
    store: Arc<SqlStore>,
    profile_root: &Path,
    expected_revision: String,
    mutation: AccountRegistryMutation,
) -> Result<ModelProviderSnapshot> {
    store.mutate_configured_account_registry(expected_revision, mutation)?;
    reconcile_pool(Arc::clone(&store))?;
    snapshot(store, profile_root)
}

fn reconcile_pool(store: Arc<SqlStore>) -> Result<()> {
    let registry = store.load_configured_account_registry()?;
    if registry.accounts().is_empty() {
        return Ok(());
    }
    let accounts = registry
        .accounts()
        .iter()
        .map(|profile| agents::ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: profile.enabled,
            concurrency_cap: profile.concurrency_cap,
            model_families: vec![
                match profile.tool {
                    AccountToolKind::ClaudeCode => CLAUDE_MODEL_FAMILY,
                    AccountToolKind::Codex => CODEX_MODEL_FAMILY,
                }
                .to_owned(),
            ],
        })
        .collect();
    AccountPool::new_durable(&registry, accounts, Arc::new(SystemAccountPoolClock), store)?;
    Ok(())
}

fn account_view(
    profile: &AccountProfile,
    status: &PoolAccountStatus,
    lane: ModelProviderLane,
    profile_root: &Path,
) -> Result<ModelProviderAccount> {
    let cooling = status.cooling.map(|until| match until {
        CoolingUntil::Stated(at) => ModelProviderCooling { until_ms: at.value(), estimated: false },
        CoolingUntil::Estimated(at) => {
            ModelProviderCooling { until_ms: at.value(), estimated: true }
        }
    });
    let mut availability = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
            match agents::vendor_auth_probe(
                profile.tool,
                profile_root,
                &profile_root.join(profile.directory_name()),
            ) {
                Ok(true) => ModelProviderAvailability::SignedIn,
                Ok(false) => ModelProviderAvailability::SignedOut,
                Err(_) => ModelProviderAvailability::Unavailable,
            }
        }
        AccountCredentialReference::ApiKey { handle } => {
            match providers::model_provider_status::api_key_available(handle) {
                Ok(true) => ModelProviderAvailability::Ready,
                Ok(false) => ModelProviderAvailability::SignedOut,
                Err(_) => ModelProviderAvailability::Unavailable,
            }
        }
        AccountCredentialReference::Endpoint { .. } => ModelProviderAvailability::SignedOut,
    };
    let login_command = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
            match providers::model_provider_status::terminal_login_command(
                profile.tool,
                &profile_root.join(profile.directory_name()),
            ) {
                Ok(command) => Some(command),
                Err(_) => {
                    availability = ModelProviderAvailability::Unavailable;
                    None
                }
            }
        }
        _ => None,
    };
    Ok(ModelProviderAccount {
        id: profile.id.as_str().to_owned(),
        tool: profile.tool,
        label: profile.label.clone(),
        lane,
        enabled: status.enabled,
        concurrency_cap: status.concurrency_cap,
        model_families: status.model_families.clone(),
        running: status.running,
        cooling,
        availability,
        login_command,
    })
}
