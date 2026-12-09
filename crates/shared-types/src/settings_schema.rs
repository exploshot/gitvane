use crate::dependency_insights::{
    MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS, MIN_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_SYNC_CADENCE_HOURS,
};
use crate::durable::*;
use crate::settings_id::{SettingChoice, SettingChoice::*, SettingId};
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
pub enum SettingKind {
    Toggle,
    RepositoryToggle { default: bool },
    Choice { options: &'static [SettingChoice] },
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
    pub id: SettingId,
    pub key: &'static str,
    pub category: SettingCategory,
    pub section: &'static str,
    pub keywords: &'static str,
    pub kind: SettingKind,
    pub scope: SettingScope,
}

impl SettingDescriptor {
    const fn global(
        id: SettingId,
        category: SettingCategory,
        section: &'static str,
        kind: SettingKind,
    ) -> Self {
        Self {
            id,
            key: id.key(),
            category,
            section,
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

const fn choice(options: &'static [SettingChoice]) -> SettingKind {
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
pub const STRUCTURAL_MERGE_KEY: &str = SettingId::StructuralMerge.key();
pub const OS_SANDBOX_AGENTS_KEY: &str = SettingId::OsSandboxAgents.key();
pub const PULL_REQUESTS_AUTOMATIC_SYNC_KEY: &str = SettingId::PullRequestsAutomaticSync.key();
pub const FETCH_PRUNE_KEY: &str = SettingId::FetchPrune.key();
pub const FETCH_TAGS_KEY: &str = SettingId::FetchTags.key();
pub const CODEX_CLI_OPTION: &str = Codex.value();
pub const CLAUDE_CODE_CLI_OPTION: &str = ClaudeCode.value();
pub const REVIEWER_CLI_KEY: &str = SettingId::ReviewerCli.key();
pub const FEATURE_CLI_KEY: &str = SettingId::FeatureCli.key();
pub const CONFLICT_CLI_KEY: &str = SettingId::ConflictCli.key();
const NETWORK_POLICY_KEY: &str = SettingId::NetworkPolicy.key();
const CPU_COUNT_KEY: &str = SettingId::CpuCount.key();
const MEMORY_BYTES_KEY: &str = SettingId::MemoryBytes.key();
const OUTPUT_BYTES_KEY: &str = SettingId::OutputBytes.key();
pub const MICROVM_SCRATCH_ROOT_KEY: &str = SettingId::MicrovmScratchRoot.key();
pub const MICRO_VM_ONLY_KEYS: [&str; 5] = [
    NETWORK_POLICY_KEY,
    CPU_COUNT_KEY,
    MEMORY_BYTES_KEY,
    OUTPUT_BYTES_KEY,
    MICROVM_SCRATCH_ROOT_KEY,
];
pub const AGENT_CLI_KEYS: [&str; 3] = [REVIEWER_CLI_KEY, FEATURE_CLI_KEY, CONFLICT_CLI_KEY];
const CLI_OPTIONS: &[SettingChoice] = &[Codex, ClaudeCode];

#[rustfmt::skip]
pub const SETTING_DESCRIPTORS: &[SettingDescriptor] = &[
    SettingDescriptor::global(SettingId::RestoreSessionOnLaunch, General, "Startup", Toggle).keywords("tabs startup reopen"),
    SettingDescriptor::global(SettingId::Density, Appearance, "Layout", choice(&[Compact, Comfortable, Spacious])),
    SettingDescriptor::global(SettingId::Theme, Appearance, "Colour", choice(&[System, Light, Dark])).keywords("dark light mode colour scheme"),
    SettingDescriptor::global(SettingId::Accent, Appearance, "Colour", choice(&[Violet, Blue, Teal, Rose, Amber])).keywords("color highlight"),
    SettingDescriptor::global(SettingId::FontSizePx, Appearance, "Text", number(MIN_UI_FONT_SIZE_PX as u64, MAX_UI_FONT_SIZE_PX as u64, 1, count("px"))).keywords("text size type"),
    SettingDescriptor::global(SettingId::ScalePercent, Appearance, "Text", number(MIN_INTERFACE_SCALE_PERCENT as u64, MAX_INTERFACE_SCALE_PERCENT as u64, INTERFACE_SCALE_STEP_PERCENT as u64, count("%"))).keywords("zoom dpi"),
    SettingDescriptor::global(SettingId::ContentWidth, Appearance, "Layout", choice(&[Fluid, Readable])),
    SettingDescriptor::global(SettingId::GraphHoverLineage, Appearance, "Layout", choice(&[Ancestors, Descendants, Both])).keywords("history lineage dim"),
    SettingDescriptor::global(SettingId::DiffLayout, Review, "Diff", choice(&[Unified, Split])).keywords("split unified side by side"),
    SettingDescriptor::global(SettingId::ReviewOrder, Review, "Ordering", ReviewOrder),
    SettingDescriptor::global(SettingId::OfflineOnly, Dependencies, "Scanning", Toggle),
    SettingDescriptor::global(SettingId::EnabledEcosystems, Dependencies, "Scanning", Ecosystems),
    SettingDescriptor::global(SettingId::OnlineScanEnabled, Dependencies, "Scanning", Toggle),
    SettingDescriptor::global(SettingId::SyncCadenceHours, Dependencies, "Advisory data", number(MIN_ADVISORY_SYNC_CADENCE_HOURS as u64, MAX_ADVISORY_SYNC_CADENCE_HOURS as u64, 1, HOURS)),
    SettingDescriptor::global(SettingId::CorpusBudgetBytes, Dependencies, "Advisory data", number(MIN_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_CORPUS_BYTES, CORPUS_BUDGET_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::DefaultIntegration, Git, "Branch integration", choice(&[FastForwardOrMerge, Merge, Rebase])),
    SettingDescriptor::global(SettingId::ShowIntegrationChoiceMenu, Git, "Branch integration", Toggle),
    SettingDescriptor::global(SettingId::GraphPageSize, Performance, "Graph", number(MIN_GRAPH_PAGE_SIZE as u64, MAX_GRAPH_PAGE_SIZE as u64, GRAPH_PAGE_SIZE_STEP, count("commits"))),
    SettingDescriptor::global(SettingId::GraphNodeLimit, Performance, "Graph", number(MIN_GRAPH_NODE_LIMIT as u64, MAX_GRAPH_NODE_LIMIT as u64, GRAPH_NODE_LIMIT_STEP, count("commits"))),
    SettingDescriptor::global(SettingId::RefreshIntervalMs, Performance, "Refresh", number(MIN_REFRESH_INTERVAL_MS as u64, MAX_REFRESH_INTERVAL_MS as u64, REFRESH_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global(SettingId::ReconciliationIntervalMs, Performance, "Refresh", number(MIN_RECONCILIATION_INTERVAL_MS as u64, MAX_RECONCILIATION_INTERVAL_MS as u64, RECONCILIATION_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global(SettingId::KeyboardBindings, Keyboard, "Shortcuts", Bindings).keywords("hotkeys keybindings chords"),
    SettingDescriptor::global(SettingId::ReviewerCli, Agents, "Agent CLIs", choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::FeatureCli, Agents, "Agent CLIs", choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::ConflictCli, Agents, "Agent CLIs", choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::CodexModel, Agents, "Models", Text),
    SettingDescriptor::global(SettingId::ClaudeCodeModel, Agents, "Models", Text),
    SettingDescriptor::global(SettingId::MaxConcurrentAgents, Agents, "Limits", number(MIN_CONCURRENT_AGENTS as u64, MAX_CONCURRENT_AGENTS as u64, 1, count("agents"))).keywords("parallel workers"),
    SettingDescriptor::global(SettingId::IsolationBackend, Sandboxing, "Isolation", choice(&[MicroVm])),
    SettingDescriptor::global(SettingId::NetworkPolicy, Sandboxing, "Isolation", choice(&[Off, Allowlist])),
    SettingDescriptor::global(SettingId::MicrovmScratchRoot, Sandboxing, "Isolation", Text).keywords("disk path folder directory external"),
    SettingDescriptor::global(SettingId::CpuCount, Sandboxing, "Resource limits", number(MIN_AGENT_VCPUS as u64, MAX_AGENT_VCPUS as u64, 1, count("vCPUs"))).keywords("cores processors"),
    SettingDescriptor::global(SettingId::MemoryBytes, Sandboxing, "Resource limits", number(MIN_AGENT_MEMORY_BYTES, MAX_AGENT_MEMORY_BYTES, AGENT_MEMORY_STEP_BYTES, NumberUnit::Bytes)).keywords("ram"),
    SettingDescriptor::global(SettingId::RuntimeSeconds, Sandboxing, "Resource limits", number(MIN_AGENT_RUNTIME_SECONDS, MAX_AGENT_RUNTIME_SECONDS, AGENT_RUNTIME_STEP_SECONDS, SECONDS)),
    SettingDescriptor::global(SettingId::OutputBytes, Sandboxing, "Resource limits", number(MIN_AGENT_OUTPUT_BYTES, MAX_AGENT_OUTPUT_BYTES, AGENT_OUTPUT_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::WorktreeParentTemplate, Worktrees, "Creation", Text).keywords("folder path directory"),
    SettingDescriptor::global(SettingId::WorktreeBranchPrefix, Worktrees, "Creation", Text),
    SettingDescriptor::global(SettingId::PruneStaleOnOpen, Worktrees, "Maintenance", Toggle),
    SettingDescriptor::global(SettingId::StructuralMerge, Git, "Merging", Toggle).repository_toggle(STRUCTURAL_MERGE_DEFAULT),
    SettingDescriptor::global(SettingId::OsSandboxAgents, Sandboxing, "Isolation", Toggle).repository_toggle(OS_SANDBOX_AGENTS_DEFAULT),
    SettingDescriptor::global(SettingId::PullRequestsAutomaticSync, PullRequests, "Synchronisation", Toggle).repository_toggle(PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT),
    SettingDescriptor::global(SettingId::FetchPrune, Git, "Fetch", Toggle).repository_toggle(FETCH_PRUNE_DEFAULT).keywords("delete remote branches"),
    SettingDescriptor::global(SettingId::FetchTags, Git, "Fetch", Toggle).repository_toggle(FETCH_TAGS_DEFAULT),
];
