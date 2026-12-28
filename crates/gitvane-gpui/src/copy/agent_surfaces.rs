use shared_types::agent_runtime::IsolationClass;

use super::DOT_SEPARATOR;

pub const JOB_LOADING_AGENT_WORKTREES: &str = "Loading agent worktrees";
pub const AGENT_WORKTREES_LOAD_FAILED: &str = "Could not load the agent worktrees";
pub const AGENT_WORKTREES_LOAD_GROUP: &str = "agent-worktrees-load";
pub const AGENT_WORKTREES_TITLE: &str = "Worktrees";
pub const AGENT_WORKTREES_EMPTY: &str = "No agent worktrees.";
pub const AGENT_WORKTREE_UNAVAILABLE: &str = "Unavailable";

pub const AGENT_PAGE_REPOSITORY_SETUP: &str = "Repository setup";
pub const AGENT_PAGE_BACK_TO_RUNS: &str = "Runs";
pub const AGENT_PAGE_DETAILS: &str = "Details";
pub const AGENT_PAGE_MESSAGES: &str = "Messages";
pub const AGENT_PAGE_FULL_LOG: &str = "Full log";
pub const AGENT_PAGE_SHOW_LIST: &str = "Show list";
pub const AGENT_PAGE_MORE: &str = "More";
pub const AGENT_PAGE_CLOSE: &str = "Close";
pub const AGENT_PAGE_HAPPENED: &str = "What happened";
pub const AGENT_PAGE_RESULT: &str = "Result";
pub const AGENT_PAGE_FILES: &str = "Files the run produced";
pub const AGENT_PAGE_LOG_WINDOW: &str = "Log";
pub const AGENT_PAGE_REFUSED_WINDOW: &str = "Blocked addresses";
pub const AGENT_PAGE_USAGE_WINDOW: &str = "Usage, last 14 days";
pub const AGENT_PAGE_USAGE: &str = "Usage";
pub const AGENT_PAGE_USAGE_ABOUT: &[&str] = &[
    "Counts the runs of this repository over the last 14 days.",
    "Tokens and cost appear only when the agent reports them.",
];
pub const AGENT_PAGE_COLUMN_HOST: &str = "Host";
pub const AGENT_PAGE_COLUMN_REASON: &str = "Reason";
pub const AGENT_PAGE_COLUMN_COUNT: &str = "Count";
pub const AGENT_PAGE_COLUMN_FAILED: &str = "Failed";

pub const AGENT_USAGE_RUNS: &str = "Runs";
pub const AGENT_USAGE_SUCCESS: &str = "Success";
pub const AGENT_USAGE_TOKENS: &str = "Tokens";
pub const AGENT_USAGE_COST: &str = "Cost";
pub const AGENT_USAGE_COLUMN_KIND: &str = "Kind";
pub const AGENT_USAGE_COLUMN_AGENT: &str = "Agent";
pub const AGENT_USAGE_COLUMN_MERGED: &str = "Merged";
pub const AGENT_USAGE_COLUMN_EDITED: &str = "Edited later";
pub const AGENT_USAGE_COLUMN_DURATION: &str = "Avg time";
pub const AGENT_USAGE_DAY_FORMAT: &str = "%b %d";
pub const AGENT_USAGE_UNKNOWN: &str = "\u{2014}";

pub const AGENT_MODEL_POOL_FAILED: &str = "Model accounts of the run could not be loaded";
pub const AGENT_MODEL_POOL_GROUP: &str = "Agent model accounts";
pub const AGENT_MODEL_POOL_USED: &str = "Model account";
pub const AGENT_MODEL_POOL_LIMITED: &str = "stopped by a limit";
pub const AGENT_MODEL_POOL_WINDOW: &str = "Account, last hour";
pub const AGENT_MODEL_POOL_CAPACITY: &str = "Model slots";

pub fn agent_model_pool_window(account: &str, runs: u32, limits: u32) -> String {
    format!(
        "{account}, {}, {}",
        super::plural(runs, "run", "runs"),
        super::plural(limits, "limit hit", "limits hit")
    )
}

pub fn agent_model_pool_capacity(free: u32, cooling: u32) -> String {
    format!("{free} free, {cooling} cooling down")
}

pub fn agent_usage_agent(agent: &str, provider: &str) -> String {
    format!("{agent}, {provider}")
}

pub fn agent_usage_part(part: u64, whole: u64) -> String {
    format!("{part} of {whole}")
}

pub fn agent_usage_summary(
    runs: u64,
    tokens: Option<u64>,
    cost: Option<String>,
    failed: u64,
) -> String {
    let runs = Some(super::plural(runs, "run", "runs"));
    let failed = (failed > 0).then(|| format!("{failed} failed"));
    [runs, tokens.map(super::agent_runs_tokens), cost, failed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(DOT_SEPARATOR)
}

pub fn agent_run_waits_for(tool: &str) -> String {
    format!("Waits for your answer to use {tool}")
}

pub fn agent_run_address(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

pub const fn agent_run_runs_in(isolation: IsolationClass) -> &'static str {
    match isolation {
        IsolationClass::MicroVm => "Virtual machine",
        IsolationClass::Host => "This computer",
    }
}

pub fn agent_run_queued_line(kind: &str) -> String {
    format!("{kind}{DOT_SEPARATOR}queued")
}

pub fn agent_usage_day_column(listed: usize) -> String {
    format!("Day ({} listed)", super::plural(listed as u64, "run", "runs"))
}
