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
    Notifications,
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
            Self::General | Self::Appearance | Self::Keyboard | Self::Notifications => {
                SettingGroup::Application
            }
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
    SyntaxColors,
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
pub enum CountUnit {
    Pixels,
    Percent,
    Commits,
    Agents,
    Vcpus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberUnit {
    Count(CountUnit),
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
            Self::Count(_) => group_digits(value),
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
            Self::Count(_) => {
                if suffix.is_empty() {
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
    pub category: SettingCategory,
    pub kind: SettingKind,
    pub scope: SettingScope,
}

impl SettingDescriptor {
    const fn global(id: SettingId, category: SettingCategory, kind: SettingKind) -> Self {
        Self { id, category, kind, scope: SettingScope::Global }
    }

    const fn repository_toggle(self, default: bool) -> Self {
        Self {
            scope: SettingScope::Repository,
            kind: SettingKind::RepositoryToggle { default },
            ..self
        }
    }

    pub fn repository_toggle_default(id: SettingId) -> Option<bool> {
        SETTING_DESCRIPTORS.iter().find_map(|descriptor| match descriptor.kind {
            SettingKind::RepositoryToggle { default } if descriptor.id == id => Some(default),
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
const OFFLINE_QUOTA_STEP_BYTES: u64 = 512 * 1024 * 1024;
const AGENT_MEMORY_STEP_BYTES: u64 = 256 * 1024 * 1024;
const AGENT_RUNTIME_STEP_SECONDS: u64 = 60;
const AGENT_OUTPUT_STEP_BYTES: u64 = 1024 * 1024;
const MILLISECONDS: NumberUnit = NumberUnit::Duration(DurationUnit::Milliseconds);
const SECONDS: NumberUnit = NumberUnit::Duration(DurationUnit::Seconds);
const HOURS: NumberUnit = NumberUnit::Duration(DurationUnit::Hours);

const fn count(unit: CountUnit) -> NumberUnit {
    NumberUnit::Count(unit)
}

pub const STRUCTURAL_MERGE_DEFAULT: bool = true;
pub const PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT: bool = true;
pub const FETCH_PRUNE_DEFAULT: bool = false;
pub const FETCH_TAGS_DEFAULT: bool = true;
pub const MICRO_VM_ONLY_KEYS: [SettingId; 5] = [
    SettingId::NetworkPolicy,
    SettingId::CpuCount,
    SettingId::MemoryBytes,
    SettingId::OutputBytes,
    SettingId::MicrovmScratchRoot,
];
pub const AGENT_CLI_KEYS: [SettingId; 3] =
    [SettingId::ReviewerCli, SettingId::FeatureCli, SettingId::ConflictCli];
const CLI_OPTIONS: &[SettingChoice] = &[Codex, ClaudeCode];

#[rustfmt::skip]
pub const SETTING_DESCRIPTORS: &[SettingDescriptor] = &[
    SettingDescriptor::global(SettingId::AutomaticFetchScope, Git, choice(&[Off, ActiveRepository, AllRepositories])),
    SettingDescriptor::global(SettingId::AutomaticFetchInterval, Git, choice(&[FiveMinutes, FifteenMinutes, SixtyMinutes])),
    SettingDescriptor::global(SettingId::AutomaticFetchPrune, Git, Toggle),
    SettingDescriptor::global(SettingId::RestoreSessionOnLaunch, General, Toggle),
    SettingDescriptor::global(SettingId::AskBeforeMultilinePaste, General, Toggle),
    SettingDescriptor::global(SettingId::FeedbackEmail, General, Text),
    SettingDescriptor::global(SettingId::FeedbackIdentified, General, Toggle),
    SettingDescriptor::global(SettingId::ShowPointer, General, choice(&[Ask, On, Off])),
    SettingDescriptor::global(SettingId::TeamRelay, General, choice(&[Account, Own, Off])),
    SettingDescriptor::global(SettingId::TeamRelayUrl, General, Text),
    SettingDescriptor::global(SettingId::ShareWeeklyTotals, General, Toggle),
    SettingDescriptor::global(SettingId::NotifyChecks, Notifications, choice(&[Off, FailedChecks, EveryCheck])),
    SettingDescriptor::global(SettingId::NotifyAgentWaiting, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyAgentFinished, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyAgentFailed, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyNightBuild, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyReviewRequested, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyReviewReceived, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyTitles, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyQuietHours, Notifications, Toggle),
    SettingDescriptor::global(SettingId::NotifyQuietFrom, Notifications, Text),
    SettingDescriptor::global(SettingId::NotifyQuietUntil, Notifications, Text),
    SettingDescriptor::global(SettingId::NotifyNightSummaryAt, Notifications, Text),
    SettingDescriptor::global(SettingId::Density, Appearance, choice(&[Compact, Comfortable, Spacious])),
    SettingDescriptor::global(SettingId::Theme, Appearance, choice(&[System, Light, Dark])),
    SettingDescriptor::global(SettingId::Accent, Appearance, choice(&[Violet, Blue, Teal, Rose, Amber])),
    SettingDescriptor::global(SettingId::FontSizePx, Appearance, number(MIN_UI_FONT_SIZE_PX as u64, MAX_UI_FONT_SIZE_PX as u64, 1, count(CountUnit::Pixels))),
    SettingDescriptor::global(SettingId::ScalePercent, Appearance, number(MIN_INTERFACE_SCALE_PERCENT as u64, MAX_INTERFACE_SCALE_PERCENT as u64, INTERFACE_SCALE_STEP_PERCENT as u64, count(CountUnit::Percent))),
    SettingDescriptor::global(SettingId::ContentWidth, Appearance, choice(&[Fluid, Readable])),
    SettingDescriptor::global(SettingId::GraphHoverLineage, Appearance, choice(&[Ancestors, Descendants, Both, Off])),
    SettingDescriptor::global(SettingId::MarkAgentCommits, Appearance, Toggle),
    SettingDescriptor::global(SettingId::SyntaxScheme, Appearance, choice(&[Classic, Vivid, Muted])),
    SettingDescriptor::global(SettingId::SyntaxColors, Appearance, SettingKind::SyntaxColors),
    SettingDescriptor::global(SettingId::DiffLayout, Review, choice(&[Unified, Split])),
    SettingDescriptor::global(SettingId::DiffScope, Review, choice(&[PerFile, Scrolling])),
    SettingDescriptor::global(
        SettingId::AfterReviewSubmit,
        Review,
        choice(&[OpenNextReview, CloseReview, KeepReviewOpen]),
    ),
    SettingDescriptor::global(SettingId::ReviewOrder, Review, ReviewOrder),
    SettingDescriptor::global(SettingId::DependencyNetworkMode, Dependencies, choice(&[Offline, Online])),
    SettingDescriptor::global(SettingId::EnabledEcosystems, Dependencies, Ecosystems),
    SettingDescriptor::global(SettingId::SyncCadenceHours, Dependencies, number(MIN_ADVISORY_SYNC_CADENCE_HOURS as u64, MAX_ADVISORY_SYNC_CADENCE_HOURS as u64, 1, HOURS)),
    SettingDescriptor::global(SettingId::CorpusBudgetBytes, Dependencies, number(MIN_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_CORPUS_BYTES, CORPUS_BUDGET_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::DefaultIntegration, Git, choice(&[FastForwardOrMerge, Merge, Rebase])),
    SettingDescriptor::global(SettingId::ShowIntegrationChoiceMenu, Git, Toggle),
    SettingDescriptor::global(SettingId::GraphPageSize, Performance, number(MIN_GRAPH_PAGE_SIZE as u64, MAX_GRAPH_PAGE_SIZE as u64, GRAPH_PAGE_SIZE_STEP, count(CountUnit::Commits))),
    SettingDescriptor::global(SettingId::GraphNodeLimit, Performance, number(MIN_GRAPH_NODE_LIMIT as u64, MAX_GRAPH_NODE_LIMIT as u64, GRAPH_NODE_LIMIT_STEP, count(CountUnit::Commits))),
    SettingDescriptor::global(SettingId::RefreshIntervalMs, Performance, number(MIN_REFRESH_INTERVAL_MS as u64, MAX_REFRESH_INTERVAL_MS as u64, REFRESH_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global(SettingId::ReconciliationIntervalMs, Performance, number(MIN_RECONCILIATION_INTERVAL_MS as u64, MAX_RECONCILIATION_INTERVAL_MS as u64, RECONCILIATION_INTERVAL_STEP_MS, MILLISECONDS)),
    SettingDescriptor::global(SettingId::OfflineQuotaBytes, Performance, number(MIN_OFFLINE_QUOTA_BYTES, MAX_OFFLINE_QUOTA_BYTES, OFFLINE_QUOTA_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::ShowEngineMetrics, Performance, Toggle),
    SettingDescriptor::global(SettingId::KeyboardBindings, Keyboard, Bindings),
    SettingDescriptor::global(SettingId::ReviewerCli, Agents, choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::FeatureCli, Agents, choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::ConflictCli, Agents, choice(CLI_OPTIONS)),
    SettingDescriptor::global(SettingId::CodexModel, Agents, Text),
    SettingDescriptor::global(SettingId::ClaudeCodeModel, Agents, Text),
    SettingDescriptor::global(SettingId::AntigravityModel, Agents, Text),
    SettingDescriptor::global(SettingId::MaxConcurrentAgents, Agents, number(MIN_CONCURRENT_AGENTS as u64, MAX_CONCURRENT_AGENTS as u64, 1, count(CountUnit::Agents))),
    SettingDescriptor::global(SettingId::NetworkPolicy, Sandboxing, choice(&[Off, Allowlist])),
    SettingDescriptor::global(SettingId::MicrovmScratchRoot, Sandboxing, Text),
    SettingDescriptor::global(SettingId::CpuCount, Sandboxing, number(MIN_AGENT_VCPUS as u64, MAX_AGENT_VCPUS as u64, 1, count(CountUnit::Vcpus))),
    SettingDescriptor::global(SettingId::MemoryBytes, Sandboxing, number(MIN_AGENT_MEMORY_BYTES, MAX_AGENT_MEMORY_BYTES, AGENT_MEMORY_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::RuntimeSeconds, Sandboxing, number(MIN_AGENT_RUNTIME_SECONDS, MAX_AGENT_RUNTIME_SECONDS, AGENT_RUNTIME_STEP_SECONDS, SECONDS)),
    SettingDescriptor::global(SettingId::OutputBytes, Sandboxing, number(MIN_AGENT_OUTPUT_BYTES, MAX_AGENT_OUTPUT_BYTES, AGENT_OUTPUT_STEP_BYTES, NumberUnit::Bytes)),
    SettingDescriptor::global(SettingId::WorktreeParentTemplate, Worktrees, Text),
    SettingDescriptor::global(SettingId::WorktreeBranchPrefix, Worktrees, Text),
    SettingDescriptor::global(SettingId::PruneStaleOnOpen, Worktrees, Toggle),
    SettingDescriptor::global(SettingId::StructuralMerge, Git, Toggle).repository_toggle(STRUCTURAL_MERGE_DEFAULT),
    SettingDescriptor::global(SettingId::PullRequestsAutomaticSync, PullRequests, Toggle).repository_toggle(PULL_REQUESTS_AUTOMATIC_SYNC_DEFAULT),
    SettingDescriptor::global(SettingId::FetchPrune, Git, Toggle).repository_toggle(FETCH_PRUNE_DEFAULT),
    SettingDescriptor::global(SettingId::FetchTags, Git, Toggle).repository_toggle(FETCH_TAGS_DEFAULT),
];
