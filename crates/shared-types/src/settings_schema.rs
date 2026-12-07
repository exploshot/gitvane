use crate::dependency_insights::{
    MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS, MIN_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_SYNC_CADENCE_HOURS,
};
use crate::durable::*;
use SettingCategory::*;
use SettingKind::{Bindings, Ecosystems, ReviewOrder, Text, Toggle};
use shared_errors::SettingsEditRejection;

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
pub enum SettingGroup {
    Application,
    Git,
    Connections,
    Orchestration,
    System,
}

impl SettingGroup {
    pub const ALL: [Self; 5] =
        [Self::Application, Self::Git, Self::Connections, Self::Orchestration, Self::System];
}

impl SettingCategory {
    pub const fn group(self) -> SettingGroup {
        match self {
            Self::General | Self::Appearance | Self::Keyboard => SettingGroup::Application,
            Self::Git
            | Self::PullRequests
            | Self::Review
            | Self::Dependencies
            | Self::Worktrees => SettingGroup::Git,
            Self::Agents | Self::Sandboxing => SettingGroup::Orchestration,
            Self::Performance => SettingGroup::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingOption {
    pub value: &'static str,
    pub label: &'static str,
}

pub fn option_label(options: &[SettingOption], value: &str) -> Option<&'static str> {
    options.iter().find(|option| option.value == value).map(|option| option.label)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Toggle,
    RepositoryToggle { default: bool },
    Choice { options: &'static [SettingOption] },
    Number { min: u64, max: u64, step: u64, unit: NumberUnit },
    Text,
    Bindings,
    Ecosystems,
    ReviewOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationUnit {
    Milliseconds,
    Seconds,
    Hours,
}

impl DurationUnit {
    const fn millis(self) -> u64 {
        match self {
            Self::Milliseconds => 1,
            Self::Seconds => 1_000,
            Self::Hours => 3_600_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberUnit {
    Count(&'static str),
    Duration(DurationUnit),
    Bytes,
}

const GROUP_SIZE: usize = 3;
const GROUP_SEPARATOR: char = ',';
const MILLISECOND_SUFFIX: (&str, u64) = ("ms", 1);
const BYTE_SUFFIXES: [(&str, u64); 3] = [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)];
const BYTE_SUFFIX: (&str, u64) = ("B", 1);
const DURATION_SUFFIXES: [(&str, u64); 3] = [("h", 3_600_000), ("min", 60_000), ("s", 1_000)];

fn is_number_character(character: char) -> bool {
    character.is_ascii_digit() || character == GROUP_SEPARATOR
}

pub fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / GROUP_SIZE);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(GROUP_SIZE) {
            grouped.push(GROUP_SEPARATOR);
        }
        grouped.push(digit);
    }
    grouped
}

impl NumberUnit {
    pub fn format(self, value: u64) -> String {
        match self {
            Self::Count(label) => format!("{} {label}", group_digits(value)).trim_end().to_owned(),
            Self::Bytes => {
                match BYTE_SUFFIXES
                    .iter()
                    .find(|(_, size)| value >= *size && value.is_multiple_of(*size))
                {
                    Some((label, size)) => format!("{} {label}", group_digits(value / size)),
                    None => format!("{} {}", group_digits(value), BYTE_SUFFIX.0),
                }
            }
            Self::Duration(unit) => {
                let millis = value.saturating_mul(unit.millis());
                match DURATION_SUFFIXES.iter().find(|(_, size)| millis % size == 0) {
                    Some((label, size)) => format!("{} {label}", millis / size),
                    None => format!("{millis} {}", MILLISECOND_SUFFIX.0),
                }
            }
        }
    }

    pub fn parse(self, text: &str) -> Result<u64, SettingsEditRejection> {
        let text = text.trim();
        let suffix = text.trim_start_matches(is_number_character);
        let number = canonical_number(&text[..text.len() - suffix.len()])?;
        let suffix = suffix.trim();
        match self {
            Self::Count(label) => {
                if suffix.is_empty() || suffix.eq_ignore_ascii_case(label) {
                    Ok(number)
                } else {
                    Err(SettingsEditRejection::NumberUnitMismatch)
                }
            }
            Self::Bytes => {
                let size = if suffix.is_empty() {
                    BYTE_SUFFIX.1
                } else {
                    BYTE_SUFFIXES
                        .iter()
                        .chain([&BYTE_SUFFIX])
                        .find(|(label, _)| label.eq_ignore_ascii_case(suffix))
                        .ok_or(SettingsEditRejection::NumberUnitMismatch)?
                        .1
                };
                number.checked_mul(size).ok_or(SettingsEditRejection::NumberOutOfRange)
            }
            Self::Duration(unit) => {
                let size = if suffix.is_empty() {
                    unit.millis()
                } else {
                    DURATION_SUFFIXES
                        .iter()
                        .chain([&MILLISECOND_SUFFIX])
                        .find(|(label, _)| label.eq_ignore_ascii_case(suffix))
                        .ok_or(SettingsEditRejection::NumberUnitMismatch)?
                        .1
                };
                let millis =
                    number.checked_mul(size).ok_or(SettingsEditRejection::NumberOutOfRange)?;
                if millis.is_multiple_of(unit.millis()) {
                    Ok(millis / unit.millis())
                } else {
                    Err(SettingsEditRejection::NumberNotWhole)
                }
            }
        }
    }
}

fn canonical_number(text: &str) -> Result<u64, SettingsEditRejection> {
    let (first, rest) = match text.split_once(GROUP_SEPARATOR) {
        Some((first, rest)) => (first, Some(rest)),
        None => (text, None),
    };
    let digits = |group: &str| !group.is_empty() && group.bytes().all(|byte| byte.is_ascii_digit());
    let canonical = digits(first)
        && rest.is_none_or(|rest| {
            first.len() <= GROUP_SIZE
                && rest
                    .split(GROUP_SEPARATOR)
                    .all(|group| group.len() == GROUP_SIZE && digits(group))
        });
    if !canonical {
        return Err(SettingsEditRejection::NumberNotParsable);
    }
    text.replace(GROUP_SEPARATOR, "")
        .parse::<u64>()
        .map_err(|_| SettingsEditRejection::NumberOutOfRange)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingDescriptor {
    pub key: &'static str,
    pub category: SettingCategory,
    pub section: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub keywords: &'static str,
    pub kind: SettingKind,
    pub scope: SettingScope,
}

impl SettingDescriptor {
    const fn global(
        key: &'static str,
        category: SettingCategory,
        section: &'static str,
        label: &'static str,
        description: &'static str,
        kind: SettingKind,
    ) -> Self {
        Self {
            key,
            category,
            section,
            label,
            description,
            keywords: "",
            kind,
            scope: SettingScope::Global,
        }
    }

    const fn keywords(self, keywords: &'static str) -> Self {
        Self { keywords, ..self }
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

const fn choice(options: &'static [SettingOption]) -> SettingKind {
    SettingKind::Choice { options }
}

const fn number(min: u64, max: u64, step: u64, unit: NumberUnit) -> SettingKind {
    SettingKind::Number { min, max, step, unit }
}

const GRAPH_PAGE_SIZE_STEP: u64 = 100;
const GRAPH_NODE_LIMIT_STEP: u64 = 1_000;
const REFRESH_INTERVAL_STEP_MS: u64 = 1_000;
const RECONCILIATION_INTERVAL_STEP_MS: u64 = 5_000;
const CORPUS_BUDGET_STEP_BYTES: u64 = 64 * 1024 * 1024;
const AGENT_MEMORY_STEP_BYTES: u64 = 256 * 1024 * 1024;
const AGENT_RUNTIME_STEP_SECONDS: u64 = 60;
const AGENT_OUTPUT_STEP_BYTES: u64 = 1024 * 1024;
const MILLISECONDS: NumberUnit = NumberUnit::Duration(DurationUnit::Milliseconds);
const SECONDS: NumberUnit = NumberUnit::Duration(DurationUnit::Seconds);
const HOURS: NumberUnit = NumberUnit::Duration(DurationUnit::Hours);

const fn count(label: &'static str) -> NumberUnit {
    NumberUnit::Count(label)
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
pub const CODEX_CLI_OPTION: &str = "codex";
pub const CLAUDE_CODE_CLI_OPTION: &str = "claudeCode";
pub const REVIEWER_CLI_KEY: &str = "agents.reviewerCli";
pub const FEATURE_CLI_KEY: &str = "agents.featureCli";
pub const CONFLICT_CLI_KEY: &str = "agents.conflictCli";
const NETWORK_POLICY_KEY: &str = "sandboxing.networkPolicy";
const CPU_COUNT_KEY: &str = "sandboxing.cpuCount";
const MEMORY_BYTES_KEY: &str = "sandboxing.memoryBytes";
const OUTPUT_BYTES_KEY: &str = "sandboxing.outputBytes";
pub const MICROVM_SCRATCH_ROOT_KEY: &str = "sandboxing.microvmScratchRoot";
pub const MICRO_VM_ONLY_KEYS: [&str; 5] = [
    NETWORK_POLICY_KEY,
    CPU_COUNT_KEY,
    MEMORY_BYTES_KEY,
    OUTPUT_BYTES_KEY,
    MICROVM_SCRATCH_ROOT_KEY,
];
pub const AGENT_CLI_KEYS: [&str; 3] = [REVIEWER_CLI_KEY, FEATURE_CLI_KEY, CONFLICT_CLI_KEY];
const CLI_OPTIONS: &[SettingOption] = &[
    SettingOption { value: CODEX_CLI_OPTION, label: "Codex" },
    SettingOption { value: CLAUDE_CODE_CLI_OPTION, label: "Claude Code" },
];

#[rustfmt::skip]
pub const SETTING_DESCRIPTORS: &[SettingDescriptor] = &[
    SettingDescriptor::global("general.restoreSessionOnLaunch", General, "Startup", "Restore session", "Reopen the previous tabs on launch.", Toggle).keywords("tabs startup reopen"),
    SettingDescriptor::global("appearance.density", Appearance, "Layout", "Row density", "Compact shows more rows, spacious is easier to hit.", choice(&[SettingOption { value: "compact", label: "Compact" }, SettingOption { value: "comfortable", label: "Standard" }, SettingOption { value: "spacious", label: "Spacious" }])),
    SettingDescriptor::global("appearance.theme", Appearance, "Colour", "Theme", "Light, dark or follow the system.", choice(&[SettingOption { value: "system", label: "System" }, SettingOption { value: "light", label: "Light" }, SettingOption { value: "dark", label: "Dark" }])).keywords("dark light mode colour scheme"),
    SettingDescriptor::global("appearance.accent", Appearance, "Colour", "Accent", "Accent colour of the interface.", choice(&[SettingOption { value: "violet", label: "Violet" }, SettingOption { value: "blue", label: "Blue" }, SettingOption { value: "teal", label: "Teal" }, SettingOption { value: "rose", label: "Rose" }, SettingOption { value: "amber", label: "Amber" }])).keywords("color highlight"),
    SettingDescriptor::global("appearance.fontSizePx", Appearance, "Text", "Font size", "Base interface font size.", number(MIN_UI_FONT_SIZE_PX as u64, MAX_UI_FONT_SIZE_PX as u64, 1, count("px"))).keywords("text size type"),
    SettingDescriptor::global("appearance.scalePercent", Appearance, "Text", "Interface scale", "Zoom of the whole interface.", number(MIN_INTERFACE_SCALE_PERCENT as u64, MAX_INTERFACE_SCALE_PERCENT as u64, INTERFACE_SCALE_STEP_PERCENT as u64, count("%"))).keywords("zoom dpi"),
    SettingDescriptor::global("appearance.contentWidth", Appearance, "Layout", "Content width", "Fluid or readable page width.", choice(&[SettingOption { value: "fluid", label: "Fluid" }, SettingOption { value: "readable", label: "Readable" }])),
    SettingDescriptor::global("appearance.graphHoverLineage", Appearance, "Layout", "Graph hover highlight", "Which commits stay bright while hovering a commit in the graph.", choice(&[SettingOption { value: "ancestors", label: "Ancestors only" }, SettingOption { value: "descendants", label: "Descendants only" }, SettingOption { value: "both", label: "Ancestors and descendants" }])).keywords("history lineage dim"),
    SettingDescriptor::global("diffLayout", Review, "Diff", "Diff layout", "Unified or split diff.", choice(&[SettingOption { value: "unified", label: "Unified" }, SettingOption { value: "split", label: "Split" }])).keywords("split unified side by side"),
    SettingDescriptor::global("reviewOrder", Review, "Ordering", "Review order", "Rules that order files in a review.", ReviewOrder),
    SettingDescriptor::global("dependencyInsights.offlineOnly", Dependencies, "Scanning", "Offline only", "Never contact advisory sources.", Toggle),
    SettingDescriptor::global("dependencyInsights.enabledEcosystems", Dependencies, "Scanning", "Ecosystems", "Package ecosystems to scan.", Ecosystems),
    SettingDescriptor::global("dependencyInsights.onlineScanEnabled", Dependencies, "Scanning", "Online scan", "Query advisory sources online.", Toggle),
    SettingDescriptor::global("dependencyInsights.syncCadenceHours", Dependencies, "Advisory data", "Sync cadence", "Hours between advisory syncs.", number(MIN_ADVISORY_SYNC_CADENCE_HOURS as u64, MAX_ADVISORY_SYNC_CADENCE_HOURS as u64, 1, HOURS)),
    SettingDescriptor::global("dependencyInsights.corpusBudgetBytes", Dependencies, "Advisory data", "Corpus budget", "Disk budget of the advisory corpus.", number(MIN_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_CORPUS_BYTES, CORPUS_BUDGET_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global("branchIntegration.defaultOperation", Git, "Branch integration", "Default integration", "Operation used to integrate a branch.", choice(&[SettingOption { value: "fastForwardOrMerge", label: "Fast-forward or merge" }, SettingOption { value: "merge", label: "Merge commit" }, SettingOption { value: "rebase", label: "Rebase" }])),
    SettingDescriptor::global("branchIntegration.showChoiceMenu", Git, "Branch integration", "Show choice menu", "Offer the other integration operations.", Toggle),
    SettingDescriptor::global("performance.graphPageSize", Performance, "Graph", "Graph page size", "Commits loaded per graph page.", number(MIN_GRAPH_PAGE_SIZE as u64, MAX_GRAPH_PAGE_SIZE as u64, GRAPH_PAGE_SIZE_STEP, count("commits"))),
    SettingDescriptor::global("performance.graphNodeLimit", Performance, "Graph", "Graph node limit", "Commits kept in a graph snapshot.", number(MIN_GRAPH_NODE_LIMIT as u64, MAX_GRAPH_NODE_LIMIT as u64, GRAPH_NODE_LIMIT_STEP, count("commits"))),
    SettingDescriptor::global("performance.refreshIntervalMs", Performance, "Refresh", "Refresh interval", "Delay between status refreshes.", number(MIN_REFRESH_INTERVAL_MS as u64, MAX_REFRESH_INTERVAL_MS as u64, REFRESH_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global("performance.reconciliationIntervalMs", Performance, "Refresh", "Reconciliation interval", "Delay between full reconciliations.", number(MIN_RECONCILIATION_INTERVAL_MS as u64, MAX_RECONCILIATION_INTERVAL_MS as u64, RECONCILIATION_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global("keyboard.bindings", Keyboard, "Shortcuts", "Shortcuts", "Chord bound to each shortcut id.", Bindings).keywords("hotkeys keybindings chords"),
    SettingDescriptor::global(REVIEWER_CLI_KEY, Agents, "Agent CLIs", "Reviewer CLI", "Agent CLI for review runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global(FEATURE_CLI_KEY, Agents, "Agent CLIs", "Feature CLI", "Agent CLI for feature runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global(CONFLICT_CLI_KEY, Agents, "Agent CLIs", "Conflict CLI", "Agent CLI for conflict runs.", choice(CLI_OPTIONS)),
    SettingDescriptor::global("agents.codexModel", Agents, "Models", "Codex model", "Model used by the Codex CLI.", Text),
    SettingDescriptor::global("agents.claudeCodeModel", Agents, "Models", "Claude Code model", "Model used by the Claude Code CLI.", Text),
    SettingDescriptor::global("agents.maxConcurrentAgents", Agents, "Limits", "Concurrent agents", "Agent runs executing at once.", number(MIN_CONCURRENT_AGENTS as u64, MAX_CONCURRENT_AGENTS as u64, 1, count("agents"))).keywords("parallel workers"),
    SettingDescriptor::global("sandboxing.isolationBackend", Sandboxing, "Isolation", "Isolation backend", "Sandbox that isolates agent runs.", choice(&[SettingOption { value: "microVm", label: "Micro VM" }])),
    SettingDescriptor::global(NETWORK_POLICY_KEY, Sandboxing, "Isolation", "Network policy", "Network access of agent runs.", choice(&[SettingOption { value: "off", label: "Off" }, SettingOption { value: "allowlist", label: "Allowlist" }])),
    SettingDescriptor::global(MICROVM_SCRATCH_ROOT_KEY, Sandboxing, "Isolation", "Scratch root", "Directory on an external disk for micro VM scratch space.", Text).keywords("disk path folder directory external"),
    SettingDescriptor::global(CPU_COUNT_KEY, Sandboxing, "Resource limits", "vCPUs", "Virtual CPUs per agent run.", number(MIN_AGENT_VCPUS as u64, MAX_AGENT_VCPUS as u64, 1, count("vCPUs"))).keywords("cores processors"),
    SettingDescriptor::global(MEMORY_BYTES_KEY, Sandboxing, "Resource limits", "Memory", "Memory per agent run.", number(MIN_AGENT_MEMORY_BYTES, MAX_AGENT_MEMORY_BYTES, AGENT_MEMORY_STEP_BYTES, NumberUnit::Bytes)).keywords("ram"),
    SettingDescriptor::global("sandboxing.runtimeSeconds", Sandboxing, "Resource limits", "Runtime limit", "Wall-clock limit per agent run.", number(MIN_AGENT_RUNTIME_SECONDS, MAX_AGENT_RUNTIME_SECONDS, AGENT_RUNTIME_STEP_SECONDS, SECONDS)),
    SettingDescriptor::global(OUTPUT_BYTES_KEY, Sandboxing, "Resource limits", "Output limit", "Output kept per agent run.", number(MIN_AGENT_OUTPUT_BYTES, MAX_AGENT_OUTPUT_BYTES, AGENT_OUTPUT_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global("worktrees.defaultParentTemplate", Worktrees, "Creation", "Parent directory", "Where new worktrees are created.", Text).keywords("folder path directory"),
    SettingDescriptor::global("worktrees.branchPrefix", Worktrees, "Creation", "Branch prefix", "Prefix of new worktree branches.", Text),
    SettingDescriptor::global("worktrees.pruneStaleOnOpen", Worktrees, "Maintenance", "Prune on open", "Prune stale worktrees on open.", Toggle),
    SettingDescriptor::global(STRUCTURAL_MERGE_KEY, Git, "Merging", "Structural merge", "Resolve merges structurally.", Toggle).repository_toggle(STRUCTURAL_MERGE_DEFAULT),
    SettingDescriptor::global(OS_SANDBOX_AGENTS_KEY, Sandboxing, "Isolation", "OS sandbox", "Run agents in an OS sandbox.", Toggle).repository_toggle(OS_SANDBOX_AGENTS_DEFAULT),
    SettingDescriptor::global(PULL_REQUESTS_AUTOMATIC_SYNC_KEY, PullRequests, "Synchronisation", "Automatic sync", "Sync pull requests in the background.", Toggle).repository_toggle(PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT),
    SettingDescriptor::global(FETCH_PRUNE_KEY, Git, "Fetch", "Prune on fetch", "Prune deleted remote branches.", Toggle).repository_toggle(FETCH_PRUNE_DEFAULT).keywords("delete remote branches"),
    SettingDescriptor::global(FETCH_TAGS_KEY, Git, "Fetch", "Fetch tags", "Fetch tags with every fetch.", Toggle).repository_toggle(FETCH_TAGS_DEFAULT),
];
