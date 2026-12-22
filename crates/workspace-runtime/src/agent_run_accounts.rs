use agents::{
    AccountPool, AccountPreference, ApiKeyLane, LaneDispatcher, ModelAccount, SubscriptionLane,
    SystemAccountPoolClock,
};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::durable::AgentCli;
use std::path::Path;
use std::sync::Arc;
use store::SqlStore;

const ACCOUNT_POOL_INITIALIZATION_ATTEMPTS: usize = 8;
const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";
const OPENAI_KEY_FEATURE: &str = "EXPERIMENTAL_OPENAI_API_KEY_FEATURE";
const FEATURE_ENABLED: &str = "true";

pub fn openai_keys_enabled() -> bool {
    std::env::var_os(OPENAI_KEY_FEATURE).is_some_and(|value| value == FEATURE_ENABLED)
}

pub fn account_usable(profile: &AccountProfile) -> bool {
    !profile.uses_openai_key() || openai_keys_enabled()
}

fn account_preference(profile: &AccountProfile) -> AccountPreference {
    match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => AccountPreference::Included,
        _ if profile.automatic_use && account_usable(profile) => AccountPreference::Metered,
        _ => AccountPreference::PinnedOnly,
    }
}

pub fn tool_for_cli(cli: AgentCli) -> AccountToolKind {
    match cli {
        AgentCli::Codex => AccountToolKind::Codex,
        AgentCli::ClaudeCode => AccountToolKind::ClaudeCode,
    }
}

pub fn cli_for_tool(tool: AccountToolKind) -> AgentCli {
    match tool {
        AccountToolKind::Codex => AgentCli::Codex,
        AccountToolKind::ClaudeCode => AgentCli::ClaudeCode,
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

pub fn configured_pool(
    store: &Arc<SqlStore>,
    mut initialize: impl FnMut(&AccountRegistry, String) -> Result<Option<AccountPool>>,
) -> Result<(AccountRegistry, Option<Arc<AccountPool>>)> {
    for _ in 0..ACCOUNT_POOL_INITIALIZATION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if registry.accounts().is_empty() {
            let (_, current_revision) = store.load_configured_account_registry_revision()?;
            if current_revision == revision {
                return Ok((registry, None));
            }
            continue;
        }
        if let Some(pool) = initialize(&registry, revision)? {
            return Ok((registry, Some(Arc::new(pool))));
        }
    }
    Err(Error::AgentRun { reason: AgentRunError::Persistence })
}

pub type ModelPool = (AccountRegistry, Option<Arc<AccountPool>>, Option<Arc<LaneDispatcher>>);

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

pub fn initialize_model_pool(
    store: &Arc<SqlStore>,
    model_provider_profile_root: &Path,
) -> Result<ModelPool> {
    let (registry, pool) = configured_pool(store, |registry, revision| {
        AccountPool::new_durable_at_revision(
            registry,
            model_accounts(registry),
            Arc::new(SystemAccountPoolClock),
            Arc::clone(store),
            revision,
        )
    })?;
    let dispatcher = match &pool {
        Some(pool) => Some(model_lane_dispatcher(
            Arc::clone(pool),
            registry.clone(),
            model_provider_profile_root,
        )?),
        None => None,
    };
    Ok((registry, pool, dispatcher))
}
