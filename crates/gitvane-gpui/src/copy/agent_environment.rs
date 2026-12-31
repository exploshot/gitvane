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
pub const AGENT_ENV_APPROVE_TITLE: &str = "Approve environment file";
pub const AGENT_ENV_APPROVE_WARNING: &str = "These commands run in the agent machine and these hosts become reachable. The repository asks for both.";

pub const AGENT_ENV_ALREADY_APPROVED: &str =
    "This environment file is already approved. Start the run again.";

pub const AGENT_ENV_HOSTS_TITLE: &str = "Setup and addresses";
pub const AGENT_ENV_FACT_SNAPSHOT: &str = "Snapshot";
pub const AGENT_ENV_CACHED: &str = "Cached";
pub const AGENT_ENV_NOT_CACHED: &str = "Not cached";
pub const AGENT_ENV_CACHE: &str = "Snapshot cache";
pub const AGENT_ENV_FACT_KEY: &str = "Snapshot key";
pub const AGENT_ENV_FACT_ENTRIES: &str = "Cache entries";
pub const AGENT_ENV_FACT_BUDGET: &str = "Cache budget";
pub const AGENT_ENV_FACT_DIGEST: &str = "Approval digest";
pub const AGENT_ENV_SETUP_COMMAND: &str = "Command";
pub const AGENT_ENV_HOST_SETUP: &str = "Setup";
pub const AGENT_ENV_HOST_AGENT: &str = "Agent";
pub const AGENT_ENV_NO_HOSTS: &str = "None requested";

pub const AGENT_ENV_NOT_CONFIGURED_TITLE: &str = "No environment file";

pub const AGENT_POOL_ACCOUNTS_TITLE: &str = "Accounts";
pub const AGENT_POOL_FACT_CONCURRENCY: &str = "Concurrency";
pub const AGENT_POOL_EMPTY_TITLE: &str = "No accounts";
pub const AGENT_POOL_EMPTY: &str = "No model accounts are configured.";

pub fn agent_pool_row_meta(tool: &str, cap: usize, enabled: bool) -> String {
    let state = if enabled { "enabled" } else { "disabled" };
    format!("{tool} - up to {cap} concurrent - {state}")
}

pub fn agent_env_approval_line(label: &str, value: &str) -> String {
    format!("{label}: {value}")
}

pub fn agent_env_approval(approved: bool) -> &'static str {
    if approved { "Approved" } else { "Not approved" }
}
