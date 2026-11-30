pub const AGENT_SURFACE_MAP: &str = "Map";
pub const AGENT_SURFACE_METRICS: &str = "Metrics";
pub const JOB_LOADING_AGENT_MAP: &str = "Loading agent map";
pub const AGENT_MAP_LOAD_FAILED: &str = "Could not load the agent map";
pub const AGENT_MAP_LOAD_GROUP: &str = "agent-map-load";
pub const AGENT_MAP_EMPTY: &str = "No agent runs to map";
pub const AGENT_MAP_EMPTY_DETAIL: &str = "Start a task or a flow and its runs appear here.";
pub const AGENT_MAP_GROUP_RUNNING: &str = "Running";
pub const AGENT_MAP_GROUP_REVIEW: &str = "Awaiting review";
pub const AGENT_MAP_GROUP_QUEUED: &str = "Queued";
pub const AGENT_MAP_ORCHESTRATOR_KIND: &str = "Orchestrator";
pub const AGENT_MAP_ORCHESTRATOR_LABEL: &str = "Agent orchestrator";
pub const AGENT_MAP_ORCHESTRATOR_FRAME: &str = "Orchestrator";
pub const AGENT_MAP_FLOW_KIND: &str = "Flow run";
pub const AGENT_MAP_FLOW_FRAME: &str = "Flow runs";
pub const AGENT_MAP_WORKTREE_KIND: &str = "Worktree";
pub const AGENT_MAP_WORKTREE_FRAME: &str = "Worktrees";
pub const AGENT_METRICS_RANGE: &str = "This repository";
pub const AGENT_METRICS_RUNS: &str = "Runs";
pub const AGENT_METRICS_SUCCESS: &str = "Success";
pub const AGENT_METRICS_TOKENS: &str = "Tokens";
pub const AGENT_METRICS_COST: &str = "Cost";
pub const AGENT_METRICS_KINDS: &str = "By agent kind";
pub const AGENT_METRICS_THROUGHPUT: &str = "Runs started per day";
pub const AGENT_METRICS_UNAVAILABLE: &str = "Run statistics are unavailable";
pub const AGENT_METRICS_UNAVAILABLE_DETAIL: &str = "The repository could not be reached.";
pub const AGENT_METRICS_NO_RUNS: &str = "No runs started yet";
pub const AGENT_METRICS_NO_KINDS: &str = "No agent runs recorded";
pub const AGENT_METRICS_COLUMN_KIND: &str = "Kind";
pub const AGENT_METRICS_COLUMN_RUNS: &str = "Runs";
pub const AGENT_METRICS_COLUMN_SUCCESS: &str = "Success";
pub const AGENT_METRICS_COLUMN_DURATION: &str = "Avg time";
pub const AGENT_METRICS_COLUMN_TOKENS: &str = "Tokens";
pub const AGENT_METRICS_COLUMN_COST: &str = "Cost";
pub const AGENT_METRICS_DAY_FORMAT: &str = "%b %d";

pub fn agent_map_run_count(count: usize) -> String {
    format!("{count} runs")
}

pub fn agent_metrics_percent(percent: u64) -> String {
    format!("{percent}%")
}

pub fn agent_metrics_seconds(seconds: u64) -> String {
    format!("{seconds}s")
}
