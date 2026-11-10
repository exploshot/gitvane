use crate::dependency_insights::{
    MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS, MIN_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_SYNC_CADENCE_HOURS,
};
use crate::durable::*;
use SettingCategory::*;
use SettingKind::{Map, Text, Toggle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingScope {
    Global,
    Repository,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingCategory {
    General,
    Appearance,
    Git,
    PullRequests,
    Review,
    Dependencies,
    Performance,
    Keyboard,
    Agents,
    Sandboxing,
    Worktrees,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Toggle,
    RepositoryToggle { default: bool },
    Choice { options: &'static [&'static str] },
    Number { min: u64, max: u64, step: u64, unit: &'static str },
    Text,
    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingDescriptor {
    pub key: &'static str,
    pub category: SettingCategory,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: SettingKind,
    pub scope: SettingScope,
}

impl SettingDescriptor {
    const fn global(
        key: &'static str,
        category: SettingCategory,
        label: &'static str,
        description: &'static str,
        kind: SettingKind,
    ) -> Self {
        Self { key, category, label, description, kind, scope: SettingScope::Global }
    }

    const fn repository_toggle(self, default: bool) -> Self {
        Self {
            scope: SettingScope::Repository,
            kind: SettingKind::RepositoryToggle { default },
            ..self
        }
    }

    pub fn repository_toggle_default(key: &str) -> Option<bool> {
        SETTING_DESCRIPTORS.iter().find_map(|descriptor| match descriptor.kind {
            SettingKind::RepositoryToggle { default } if descriptor.key == key => Some(default),
            _ => None,
        })
    }
}

const fn choice(options: &'static [&'static str]) -> SettingKind {
    SettingKind::Choice { options }
}

const fn number(min: u64, max: u64, step: u64, unit: &'static str) -> SettingKind {
    SettingKind::Number { min, max, step, unit }
}

pub const STRUCTURAL_MERGE_DEFAULT: bool = true;
pub const OS_SANDBOX_AGENTS_DEFAULT: bool = false;
pub const PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT: bool = true;
pub const FETCH_PRUNE_DEFAULT: bool = false;
pub const FETCH_TAGS_DEFAULT: bool = true;
pub const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
pub const OS_SANDBOX_AGENTS_KEY: &str = "osSandboxAgentsEnabled";
pub const PULL_REQUESTS_AUTOMATIC_SYNC_KEY: &str = "pullRequests.automaticSync";
pub const FETCH_PRUNE_KEY: &str = "git.fetch.prune";
pub const FETCH_TAGS_KEY: &str = "git.fetch.tags";
const CLI_OPTIONS: &[&str] = &["codex", "claudeCode"];

#[rustfmt::skip]
pub const SETTING_DESCRIPTORS: &[SettingDescriptor] = &[
    SettingDescriptor::global("general.restoreSessionOnLaunch", General, "Restore session", "Reopen the previous tabs on launch.", Toggle),
    SettingDescriptor::global("appearance.density", Appearance, "Density", "Spacing of list rows and panels.", choice(&["comfortable", "compact", "spacious"])),
    SettingDescriptor::global("appearance.theme", Appearance, "Theme", "Light, dark or follow the system.", choice(&["system", "light", "dark"])),
    SettingDescriptor::global("appearance.accent", Appearance, "Accent", "Accent colour of the interface.", choice(&["violet", "blue", "teal", "rose", "amber"])),
    SettingDescriptor::global("appearance.fontSizePx", Appearance, "Font size", "Base interface font size.", number(MIN_UI_FONT_SIZE_PX as u64, MAX_UI_FONT_SIZE_PX as u64, 1, "px")),
    SettingDescriptor::global("appearance.scalePercent", Appearance, "Interface scale", "Zoom of the whole interface.", number(MIN_INTERFACE_SCALE_PERCENT as u64, MAX_INTERFACE_SCALE_PERCENT as u64, INTERFACE_SCALE_STEP_PERCENT as u64, "%")),
    SettingDescriptor::global("appearance.contentWidth", Appearance, "Content width", "Fluid or readable page width.", choice(&["fluid", "readable"])),
    SettingDescriptor::global("diffLayout", Review, "Diff layout", "Unified or split diff.", choice(&["unified", "split"])),
    SettingDescriptor::global("reviewOrder", Review, "Review order", "Rules that order files in a review.", Map),
    SettingDescriptor::global("dependencyInsights.offlineOnly", Dependencies, "Offline only", "Never contact advisory sources.", Toggle),
    SettingDescriptor::global("dependencyInsights.enabledEcosystems", Dependencies, "Ecosystems", "Package ecosystems to scan.", Map),
    SettingDescriptor::global("dependencyInsights.onlineScanEnabled", Dependencies, "Online scan", "Query advisory sources online.", Toggle),
    SettingDescriptor::global("dependencyInsights.syncCadenceHours", Dependencies, "Sync cadence", "Hours between advisory syncs.", number(MIN_ADVISORY_SYNC_CADENCE_HOURS as u64, MAX_ADVISORY_SYNC_CADENCE_HOURS as u64, 1, "hours")),
    SettingDescriptor::global("dependencyInsights.corpusBudgetBytes", Dependencies, "Corpus budget", "Disk budget of the advisory corpus.", number(MIN_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_CORPUS_BYTES, 1, "bytes")),
    SettingDescriptor::global("branchIntegration.defaultOperation", Git, "Default integration", "Operation used to integrate a branch.", choice(&["fastForwardOrMerge", "merge", "rebase"])),
    SettingDescriptor::global("branchIntegration.showChoiceMenu", Git, "Show choice menu", "Offer the other integration operations.", Toggle),
    SettingDescriptor::global("performance.graphPageSize", Performance, "Graph page size", "Commits loaded per graph page.", number(MIN_GRAPH_PAGE_SIZE as u64, MAX_GRAPH_PAGE_SIZE as u64, 1, "commits")),
    SettingDescriptor::global("performance.graphNodeLimit", Performance, "Graph node limit", "Commits kept in a graph snapshot.", number(MIN_GRAPH_NODE_LIMIT as u64, MAX_GRAPH_NODE_LIMIT as u64, 1, "commits")),
    SettingDescriptor::global("performance.refreshIntervalMs", Performance, "Refresh interval", "Delay between status refreshes.", number(MIN_REFRESH_INTERVAL_MS as u64, MAX_REFRESH_INTERVAL_MS as u64, 1, "ms")),
    SettingDescriptor::global("performance.reconciliationIntervalMs", Performance, "Reconciliation interval", "Delay between full reconciliations.", number(MIN_RECONCILIATION_INTERVAL_MS as u64, MAX_RECONCILIATION_INTERVAL_MS as u64, 1, "ms")),
    SettingDescriptor::global("keyboard.bindings", Keyboard, "Shortcuts", "Chord bound to each shortcut id.", Map),
    SettingDescriptor::global("agents.reviewerCli", Agents, "Reviewer CLI", "Agent CLI for review runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global("agents.featureCli", Agents, "Feature CLI", "Agent CLI for feature runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global("agents.conflictCli", Agents, "Conflict CLI", "Agent CLI for conflict runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global("agents.codexModel", Agents, "Codex model", "Model used by the Codex CLI.", Text),
    SettingDescriptor::global("agents.claudeCodeModel", Agents, "Claude Code model", "Model used by the Claude Code CLI.", Text),
    SettingDescriptor::global("agents.maxConcurrentAgents", Agents, "Concurrent agents", "Agent runs executing at once.", number(MIN_CONCURRENT_AGENTS as u64, MAX_CONCURRENT_AGENTS as u64, 1, "agents")),
    SettingDescriptor::global("sandboxing.isolationBackend", Sandboxing, "Isolation backend", "Sandbox that isolates agent runs.", choice(&["microVm"])),
    SettingDescriptor::global("sandboxing.networkPolicy", Sandboxing, "Network policy", "Network access of agent runs.", choice(&["off", "allowlist"])),
    SettingDescriptor::global("sandboxing.cpuCount", Sandboxing, "vCPUs", "Virtual CPUs per agent run.", number(MIN_AGENT_VCPUS as u64, MAX_AGENT_VCPUS as u64, 1, "vCPUs")),
    SettingDescriptor::global("sandboxing.memoryBytes", Sandboxing, "Memory", "Memory per agent run.", number(MIN_AGENT_MEMORY_BYTES, MAX_AGENT_MEMORY_BYTES, 1, "bytes")),
    SettingDescriptor::global("sandboxing.runtimeSeconds", Sandboxing, "Runtime limit", "Wall-clock limit per agent run.", number(MIN_AGENT_RUNTIME_SECONDS, MAX_AGENT_RUNTIME_SECONDS, 1, "seconds")),
    SettingDescriptor::global("sandboxing.outputBytes", Sandboxing, "Output limit", "Output kept per agent run.", number(MIN_AGENT_OUTPUT_BYTES, MAX_AGENT_OUTPUT_BYTES, 1, "bytes")),
    SettingDescriptor::global("worktrees.defaultParentTemplate", Worktrees, "Parent directory", "Where new worktrees are created.", Text),
    SettingDescriptor::global("worktrees.branchPrefix", Worktrees, "Branch prefix", "Prefix of new worktree branches.", Text),
    SettingDescriptor::global("worktrees.pruneStaleOnOpen", Worktrees, "Prune on open", "Prune stale worktrees on open.", Toggle),
    SettingDescriptor::global(STRUCTURAL_MERGE_KEY, Git, "Structural merge", "Resolve merges structurally.", Toggle).repository_toggle(STRUCTURAL_MERGE_DEFAULT),
    SettingDescriptor::global(OS_SANDBOX_AGENTS_KEY, Sandboxing, "OS sandbox", "Run agents in an OS sandbox.", Toggle).repository_toggle(OS_SANDBOX_AGENTS_DEFAULT),
    SettingDescriptor::global(PULL_REQUESTS_AUTOMATIC_SYNC_KEY, PullRequests, "Automatic sync", "Sync pull requests in the background.", Toggle).repository_toggle(PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT),
    SettingDescriptor::global(FETCH_PRUNE_KEY, Git, "Prune on fetch", "Prune deleted remote branches.", Toggle).repository_toggle(FETCH_PRUNE_DEFAULT),
    SettingDescriptor::global(FETCH_TAGS_KEY, Git, "Fetch tags", "Fetch tags with every fetch.", Toggle).repository_toggle(FETCH_TAGS_DEFAULT),
];
