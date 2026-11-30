pub const AGENT_DETAIL_ENVIRONMENT: &str = "Environment";
pub const AGENT_DETAIL_POOL: &str = "Pool";

pub const AGENT_ENV_LOAD_GROUP: &str = "agent-environment-load";
pub const AGENT_ENV_ACTION_GROUP: &str = "agent-environment-action";
pub const AGENT_POOL_LOAD_GROUP: &str = "agent-pool-load";
pub const JOB_LOADING_AGENT_ENV: &str = "Loading agent environment";
pub const JOB_REBUILDING_AGENT_ENV: &str = "Rebuilding agent environment";
pub const JOB_PRUNING_AGENT_ENV: &str = "Pruning agent environment cache";
pub const JOB_APPROVING_AGENT_HOSTS: &str = "Approving egress hosts";
pub const JOB_LOADING_AGENT_POOL: &str = "Loading model pool";
pub const AGENT_ENV_LOAD_FAILED: &str = "The agent environment could not be read";
pub const AGENT_ENV_ACTION_FAILED: &str = "The agent environment action failed";
pub const AGENT_POOL_LOAD_FAILED: &str = "The model pool could not be read";

pub const AGENT_ENV_REBUILD: &str = "Rebuild";
pub const AGENT_ENV_PRUNE: &str = "Prune";
pub const AGENT_ENV_APPROVE_TITLE: &str = "Approve egress hosts";
pub const AGENT_ENV_APPROVE_WARNING: &str =
    "Agents in this repository may reach these hosts. The list comes from the repository.";

pub const AGENT_ENV_HOSTS_TITLE: &str = "Egress hosts";
pub const AGENT_ENV_FACT_SNAPSHOT: &str = "Snapshot";
pub const AGENT_ENV_FACT_CACHED: &str = "Cached";
pub const AGENT_ENV_FACT_ENTRIES: &str = "Cache entries";
pub const AGENT_ENV_FACT_SIZE: &str = "Cache size";
pub const AGENT_ENV_FACT_DIGEST: &str = "Host digest";
pub const AGENT_ENV_HOST_SETUP: &str = "Setup";
pub const AGENT_ENV_HOST_AGENT: &str = "Agent";
pub const AGENT_ENV_NO_HOSTS: &str = "No egress hosts are requested.";

pub const AGENT_ENV_NOT_CONFIGURED_TITLE: &str = "No environment file";
pub const AGENT_ENV_NOT_CONFIGURED: &str =
    "This repository does not define an agent environment at HEAD.";

pub const AGENT_POOL_ACCOUNTS_TITLE: &str = "Accounts";
pub const AGENT_POOL_FACT_CONCURRENCY: &str = "Concurrency";
pub const AGENT_POOL_ENABLED_STATE: &str = "enabled";
pub const AGENT_POOL_DISABLED_STATE: &str = "disabled";
pub const AGENT_POOL_READ_ONLY: &str = "Read-only here. Accounts are edited in Settings.";
pub const AGENT_POOL_EMPTY_TITLE: &str = "No accounts";
pub const AGENT_POOL_EMPTY: &str = "No model accounts are configured.";

pub fn agent_pool_row_meta(tool: &str, cap: usize, enabled: bool) -> String {
    let state = if enabled { AGENT_POOL_ENABLED_STATE } else { AGENT_POOL_DISABLED_STATE };
    format!("{tool} - up to {cap} concurrent - {state}")
}

pub fn agent_env_host_line(label: &str, host: &str) -> String {
    format!("{label}: {host}")
}

pub fn agent_env_yes_no(value: bool) -> &'static str {
    if value { "Yes" } else { "No" }
}

pub fn agent_env_approval(approved: bool) -> &'static str {
    if approved { "Approved" } else { "Not approved" }
}
