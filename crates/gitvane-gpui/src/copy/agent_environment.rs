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

pub const AGENT_ENV_REFRESH: &str = "Refresh";
pub const AGENT_ENV_REBUILD: &str = "Rebuild";
pub const AGENT_ENV_PRUNE: &str = "Prune";
pub const AGENT_ENV_APPROVE: &str = "Approve";
pub const AGENT_ENV_APPROVE_TITLE: &str = "Approve egress hosts";
pub const AGENT_ENV_APPROVE_WARNING: &str =
    "Agents in this repository may reach these hosts. The list comes from the repository.";

pub const AGENT_ENV_FACTS_TITLE: &str = "Environment";
pub const AGENT_ENV_HOSTS_TITLE: &str = "Egress hosts";
pub const AGENT_ENV_FACT_CONFIGURED: &str = "Configured";
pub const AGENT_ENV_FACT_SNAPSHOT: &str = "Snapshot";
pub const AGENT_ENV_FACT_CACHED: &str = "Cached";
pub const AGENT_ENV_FACT_ENTRIES: &str = "Cache entries";
pub const AGENT_ENV_FACT_SIZE: &str = "Cache size";
pub const AGENT_ENV_FACT_DIGEST: &str = "Host digest";
pub const AGENT_ENV_HOST_SETUP: &str = "Setup";
pub const AGENT_ENV_HOST_AGENT: &str = "Agent";
pub const AGENT_ENV_YES: &str = "Yes";
pub const AGENT_ENV_NO: &str = "No";
pub const AGENT_ENV_APPROVED: &str = "Approved";
pub const AGENT_ENV_NOT_APPROVED: &str = "Not approved";
pub const AGENT_ENV_NO_HOSTS: &str = "No egress hosts are requested.";

pub const AGENT_ENV_NO_REPOSITORY_TITLE: &str = "No repository";
pub const AGENT_ENV_NO_REPOSITORY: &str = "Open a repository to see its agent environment.";
pub const AGENT_ENV_PENDING_TITLE: &str = "Loading";
pub const AGENT_ENV_PENDING: &str = "The environment is being read.";
pub const AGENT_ENV_UNREADABLE_TITLE: &str = "Environment unavailable";
pub const AGENT_ENV_UNREADABLE: &str =
    "The repository has no readable HEAD or its environment file is invalid. Refresh to retry.";
pub const AGENT_ENV_NOT_CONFIGURED_TITLE: &str = "No environment file";
pub const AGENT_ENV_NOT_CONFIGURED: &str =
    "This repository does not define an agent environment at HEAD.";

pub const AGENT_POOL_ACCOUNTS_TITLE: &str = "Accounts";
pub const AGENT_POOL_FACTS_TITLE: &str = "Pool";
pub const AGENT_POOL_FACT_ACCOUNTS: &str = "Accounts";
pub const AGENT_POOL_FACT_CONCURRENCY: &str = "Concurrency";
pub const AGENT_POOL_ENABLED: &str = "Enabled";
pub const AGENT_POOL_DISABLED: &str = "Disabled";
pub const AGENT_POOL_READ_ONLY: &str = "Read-only here. Accounts are edited in Settings.";
pub const AGENT_POOL_EMPTY_TITLE: &str = "No accounts";
pub const AGENT_POOL_EMPTY: &str = "No model accounts are configured.";
pub const AGENT_POOL_PENDING: &str = "The pool is being read.";
pub const AGENT_POOL_UNREADABLE_TITLE: &str = "Pool unavailable";
pub const AGENT_POOL_UNREADABLE: &str = "The model pool could not be read. Open the tab again.";

pub fn agent_pool_row_meta(tool: &str, cap: usize) -> String {
    format!("{tool} - up to {cap} concurrent")
}
