use crate::guest_layers::ANTIGRAVITY_LAYER_NAME;
use agents::{
    AccountPool, AccountPreference, ApiKeyLane, LaneDispatcher, ModelAccount, SubscriptionLane,
    SystemAccountPoolClock,
};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::AgentRunInput;
use shared_types::durable::AgentCli;
use std::path::Path;
use std::sync::Arc;
use store::{AgentRunRecord, SqlStore};

const ACCOUNT_POOL_INITIALIZATION_ATTEMPTS: usize = 8;
const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";
const ANTIGRAVITY_MODEL_FAMILY: &str = "antigravity";
const OPENAI_KEY_FEATURE: &str = "EXPERIMENTAL_OPENAI_API_KEY_FEATURE";
const ANTIGRAVITY_FEATURE: &str = "EXPERIMENTAL_ANTIGRAVITY_FEATURE";
const FEATURE_ENABLED: &str = "true";

fn feature_enabled(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| value == FEATURE_ENABLED)
}

pub fn openai_keys_enabled() -> bool {
    feature_enabled(OPENAI_KEY_FEATURE)
}

pub fn antigravity_enabled() -> bool {
    feature_enabled(ANTIGRAVITY_FEATURE)
}

pub fn require_antigravity() -> Result<()> {
    if antigravity_enabled() { Ok(()) } else { Err(Error::AntigravityDisabled) }
}

pub fn tool_offered(tool: AccountToolKind) -> bool {
    tool != AccountToolKind::Antigravity || antigravity_enabled()
}

pub fn require_cli(cli: AgentCli) -> Result<()> {
    if cli == AgentCli::Antigravity { require_antigravity() } else { Ok(()) }
}

pub fn layer_offered(name: &str) -> bool {
    name != ANTIGRAVITY_LAYER_NAME || antigravity_enabled()
}

pub fn require_usable(profile: &AccountProfile) -> Result<()> {
    if !tool_offered(profile.tool) {
        return Err(Error::AntigravityDisabled);
    }
    if profile.uses_openai_key() && !openai_keys_enabled() {
        return Err(Error::OpenAiKeysDisabled);
    }
    Ok(())
}

pub fn account_usable(profile: &AccountProfile) -> bool {
    require_usable(profile).is_ok()
}

fn account_preference(profile: &AccountProfile) -> AccountPreference {
    match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => AccountPreference::Included,
        _ if profile.key_account_use == KeyAccountUse::First && account_usable(profile) => {
            AccountPreference::KeyFirst
        }
        _ if profile.key_account_use == KeyAccountUse::WhenNeeded && account_usable(profile) => {
            AccountPreference::Metered
        }
        _ => AccountPreference::PinnedOnly,
    }
}

pub fn tool_for_cli(cli: AgentCli) -> AccountToolKind {
    match cli {
        AgentCli::Codex => AccountToolKind::Codex,
        AgentCli::ClaudeCode => AccountToolKind::ClaudeCode,
        AgentCli::Antigravity => AccountToolKind::Antigravity,
    }
}

pub fn cli_for_tool(tool: AccountToolKind) -> AgentCli {
    match tool {
        AccountToolKind::Codex => AgentCli::Codex,
        AccountToolKind::ClaudeCode => AgentCli::ClaudeCode,
        AccountToolKind::Antigravity => AgentCli::Antigravity,
    }
}

pub fn tool_for_cli_id(id: &str) -> Option<AccountToolKind> {
    [AccountToolKind::Codex, AccountToolKind::ClaudeCode]
        .into_iter()
        .find(|tool| model_family(*tool) == id)
}

pub fn model_family(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => CLAUDE_MODEL_FAMILY,
        AccountToolKind::Codex => CODEX_MODEL_FAMILY,
        AccountToolKind::Antigravity => ANTIGRAVITY_MODEL_FAMILY,
    }
}

pub fn model_accounts_for_tool(tool: AccountToolKind) -> Vec<String> {
    vec![model_family(tool).to_owned()]
}

pub fn model_accounts(registry: &AccountRegistry) -> Vec<ModelAccount> {
    registry
        .accounts()
        .iter()
        .map(|profile| ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: profile.enabled,
            concurrency_cap: profile.concurrency_cap,
            model_families: model_accounts_for_tool(profile.tool),
            preference: account_preference(profile),
        })
        .collect()
}

pub async fn run_paid_by_key(store: &SqlStore, record: &AgentRunRecord) -> Result<bool> {
    if store.any_run_spending(vec![record.run.run_id.to_hex()]).await? {
        return Ok(true);
    }
    let Some(pin) = record.input.as_ref().and_then(AgentRunInput::account_pin) else {
        return Ok(false);
    };
    let registry = store.load_configured_account_registry()?;
    Ok(registry.accounts().iter().any(|account| &account.id == pin && account.paid_by_key()))
}

pub fn model_lane_dispatcher(
    pool: Arc<AccountPool>,
    registry: AccountRegistry,
    model_provider_profile_root: &Path,
) -> Result<Arc<LaneDispatcher>> {
    Ok(Arc::new(LaneDispatcher::new(
        pool,
        registry,
        vec![Box::new(SubscriptionLane), Box::new(ApiKeyLane::new(openai_keys_enabled()))],
        model_provider_profile_root.to_path_buf(),
    )?))
}

pub fn initialize_model_pool(store: &Arc<SqlStore>) -> Result<()> {
    for _ in 0..ACCOUNT_POOL_INITIALIZATION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if registry.accounts().is_empty() {
            let (_, current_revision) = store.load_configured_account_registry_revision()?;
            if current_revision == revision {
                return Ok(());
            }
            continue;
        }
        let pool = AccountPool::new_durable_at_revision(
            &registry,
            model_accounts(&registry),
            Arc::new(SystemAccountPoolClock),
            Arc::clone(store),
            revision,
        )?;
        if pool.is_some() {
            return Ok(());
        }
    }
    Err(Error::AgentRun { reason: AgentRunError::Persistence })
}
