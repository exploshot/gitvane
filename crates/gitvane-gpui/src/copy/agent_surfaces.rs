pub const AGENT_SURFACE_MAP: &str = "Map";
pub const AGENT_SURFACE_METRICS: &str = "Metrics";
pub const JOB_LOADING_AGENT_MAP: &str = "Loading agent map";
pub const AGENT_MAP_LOAD_FAILED: &str = "Could not load the agent map";
pub const AGENT_MAP_LOAD_GROUP: &str = "agent-map-load";
pub const AGENT_MAP_EMPTY: &str = "No agent runs to map";
pub const AGENT_MAP_EMPTY_DETAIL: &str = "Start a task or a flow and its runs appear here.";
pub const AGENT_MAP_OPEN_FLOWS: &str = "Open flows";
pub const AGENT_MAP_ORCHESTRATOR_KIND: &str = "Orchestrator";
pub const AGENT_MAP_ORCHESTRATOR_LABEL: &str = "Agent orchestrator";
pub const AGENT_MAP_FLOW_KIND: &str = "Flow run";
pub const AGENT_MAP_FLOW_FRAME: &str = "Flow runs";
pub const AGENT_MAP_WORKTREE_KIND: &str = "Worktree";
pub const AGENT_MAP_WORKTREE_FRAME: &str = "Worktrees";
pub const AGENT_MAP_WORKTREE_UNAVAILABLE: &str = "Unavailable";
pub const AGENT_MAP_TARGET_KIND: &str = "Target branch";
pub const AGENT_MAP_TARGET_FRAME: &str = "Target branches";
pub const AGENT_MAP_OPEN_RUN: &str = "Open run";
pub const AGENT_OWNERSHIP_TITLE: &str = "Worktree ownership";
pub const AGENT_OWNERSHIP_EMPTY: &str = "No agent worktrees.";
pub const AGENT_OWNERSHIP_NO_OWNER: &str = "No owning run";
pub const AGENT_METRICS_RUNS: &str = "Runs";
pub const AGENT_METRICS_SUCCESS: &str = "Success";
pub const AGENT_METRICS_TOKENS: &str = "Tokens";
pub const AGENT_METRICS_COST: &str = "Cost";
pub const AGENT_METRICS_KINDS: &str = "By agent kind";
pub const AGENT_METRICS_AGENTS: &str = "By agent and provider";
pub const AGENT_METRICS_THROUGHPUT: &str = "Runs started per day";
pub const AGENT_METRICS_ISOLATION: &str = "Isolation";
pub const AGENT_METRICS_UNAVAILABLE: &str = "Run statistics are unavailable";
pub const AGENT_METRICS_UNAVAILABLE_DETAIL: &str = "The repository could not be reached.";
pub const AGENT_METRICS_NO_RUNS: &str = "No runs started yet";
pub const AGENT_METRICS_NO_KINDS: &str = "No agent runs recorded";
pub const AGENT_METRICS_COLUMN_KIND: &str = "Kind";
pub const AGENT_METRICS_COLUMN_AGENT: &str = "Agent";
pub const AGENT_METRICS_COLUMN_MERGED: &str = "Merged";
pub const AGENT_METRICS_COLUMN_EDITED: &str = "Edited later";
pub const AGENT_METRICS_COLUMN_DURATION: &str = "Avg time";
pub const AGENT_METRICS_DAY_FORMAT: &str = "%b %d";
pub const AGENT_METRICS_OUT_OF_RANGE: &str = "Out of range";
pub const AGENT_METRICS_UNDATED: &str = "Date unknown";
pub const AGENT_METRICS_SELECTED_RUN: &str = "Selected run";
pub const AGENT_METRICS_LIFECYCLE: &str = "Lifecycle";
pub const AGENT_METRICS_STEPS_SUCCEEDED: &str = "Succeeded steps";
pub const AGENT_METRICS_ARTIFACT_BYTES: &str = "Artifact bytes";
pub const AGENT_METRICS_SPAN: &str = "Recorded span";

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

pub fn agent_metrics_agent(agent: &str, provider: &str) -> String {
    format!("{agent}, {provider}")
}

pub fn agent_metrics_part(part: u64, whole: u64) -> String {
    format!("{part} of {whole}")
}

pub fn agent_metrics_window_range(days: usize) -> String {
    format!("Last {days} days")
}

pub fn agent_metrics_throughput_range(days: usize) -> String {
    format!("Last {days} days, loaded runs only")
}

pub fn agent_map_run_count(count: usize) -> String {
    super::plural(count, "run", "runs")
}
