use shared_errors::SettingsEditRejection;
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{
    CountUnit, NumberUnit, SettingCategory, SettingGroup, SettingScope,
};
use shared_types::{Ecosystem, SourcedSigningValue};
use workspace_runtime::settings_document::NumberBounds;
use workspace_runtime::signing_rows::SigningKey;

use super::VALUE_UNSET;
use crate::model::{ManagedPage, SyntaxKind};

pub const SETTINGS_TITLE: &str = "Settings";
pub const SETTINGS_SEARCH_PLACEHOLDER: &str = "Search settings";
pub const SETTINGS_SCOPE_GLOBAL: &str = "Application";
pub const SETTINGS_SCOPE_REPOSITORY: &str = "Repository";
pub const SETTINGS_CLOSE: &str = "Close";
pub const SETTINGS_OPEN_AS_FILE: &str = "Open as file";
pub const SETTINGS_RESET_INHERITED: &str = "Reset to inherited";
pub const SETTINGS_RESET_DEFAULT: &str = "Reset to default";
pub const SETTINGS_OVERRIDDEN: &str = "Overridden";
pub const SETTINGS_INHERITED: &str = "Inherited";
pub const SETTINGS_OVERRIDE: &str = "Override";
pub const SETTINGS_SHORTCUT_RECORD: &str = "Record";
pub const SETTINGS_SHORTCUT_RECORDING: &str = "Press a chord";
pub const SETTINGS_DEFAULT: &str = "Default";
pub const SETTINGS_SHORTCUT_CLEAR: &str = "Clear";
pub const SETTINGS_SHORTCUT_CHANGED: &str = "Changed";
pub const SETTINGS_SHORTCUT_RESET_ALL: &str = "Reset all shortcuts";
pub const SETTINGS_SHORTCUT_UNBOUND: &str = "Unbound";
pub const SETTINGS_SHORTCUT_REJECTED: &str = "The shortcut was not changed";
pub const SETTINGS_SHORTCUT_RECORDING_CANCELLED: &str =
    "Recording stopped because the settings lost focus";
pub const SETTINGS_RULE_UP: &str = "Up";
pub const SETTINGS_RULE_DOWN: &str = "Down";
pub const SETTINGS_RULE_ADD: &str = "Add rule";
pub const SETTINGS_RULE_KIND: &str = "Kind";
pub const SETTINGS_RULE_SOURCE: &str = "Source pattern";
pub const SETTINGS_RULE_DERIVED: &str = "Derived pattern";
pub const SETTINGS_RULE_REJECTED: &str = "The rule was not added";
pub const SETTINGS_RULE_NONE: &str = "No rules yet";
pub const SETTINGS_NUMBER_REJECTED: &str = "The value was not applied";
pub const SETTINGS_NUMBER_OUT_OF_RANGE: &str = "The number is outside the allowed range";
pub const SETTINGS_NUMBER_NOT_PARSABLE: &str = "The value is not a number";
pub const SETTINGS_VALUE_KIND_MISMATCH: &str = "The value is not one of the available choices";
pub const SETTINGS_VALUE_MISSING: &str = "The setting has no stored value";
pub const SETTINGS_TEXT_PLACEHOLDER: &str = "Empty";
pub const SETTINGS_NO_MATCHES: &str = "No matches";
pub const SETTINGS_NO_REPOSITORY: &str = "No repository open";
pub const SETTINGS_REMOTE_STATE: &str = "Not for remote repositories";
pub const SETTINGS_UNAVAILABLE: &str = "Settings are unavailable";
pub const SETTINGS_NOT_ATTACHED: &str = "The settings view is not attached to the shell";
pub const SETTINGS_REPOSITORY_UNAVAILABLE: &str = "Repository settings are unavailable";
pub const SETTINGS_INVALID: &str = "A settings file is invalid";
pub const SETTINGS_SHOW_FILE: &str = "Show file";
pub const SETTINGS_START_DEFAULTS: &str = "Start with default settings";
pub const SETTINGS_START_DEFAULTS_TITLE: &str = "Start with default settings?";
pub const SETTINGS_START_DEFAULTS_WARNING: &str = "All settings return to default. Agent network, team relay, automatic fetch and version check turn off; dependency checks stay offline.";
pub const SETTINGS_START_REPOSITORY_DEFAULTS_WARNING: &str = "Every setting of this repository goes \
     back to its default, except that automatic pull request sync is turned off.";
pub fn settings_kept_as(path: &std::path::Path) -> String {
    format!("The damaged file is kept unchanged as {}.", super::home_relative(path))
}
pub const SETTINGS_WRITE_FAILED: &str = "The setting could not be saved";
pub const SETTINGS_OPEN_FAILED: &str = "The settings file could not be located";
pub const SETTINGS_LOAD_FAILED: &str = "Settings could not be loaded";
pub const SETTINGS_EVENT_UNRESOLVED: &str = "A settings file change could not be attributed";
pub const SETTINGS_WATCH_FAILED: &str = "Settings changes are not being watched";
pub const SETTINGS_SLIDER: &str = "Adjust value";
pub const STEPPER_DECREASE: &str = "Decrease";
pub const STEPPER_INCREASE: &str = "Increase";
pub const SETTINGS_FILE_MISSING: &str = "The settings file does not exist yet";
pub const SETTINGS_FILE_SUBJECT: &str = "settings file";
pub const SETTINGS_BINDINGS_SUBJECT: &str = "keyboard bindings";
pub const SETTINGS_LOAD_GROUP: &str = "settings-load";
pub const SETTINGS_TARGET_GROUP: &str = "settings-target";
pub const SETTINGS_GROUP: &str = "settings";
pub const SETTINGS_BREADCRUMB_SEPARATOR: &str = " › ";
pub const SETTINGS_GROUP_SIGNING: &str = "Commit signing";
pub const SETTINGS_GROUP_OFFLINE_STORAGE: &str = "Offline storage";
pub const SETTINGS_GROUP_AGENT_STATUS: &str = "Agent status";
pub const SETTINGS_DANGER_ROW_LABEL: &str = "Repository overrides";
pub const SETTINGS_GLOBAL_INVALID_GROUP: &str = "settings-invalid-global";
pub const SETTINGS_REPOSITORY_INVALID_GROUP: &str = "settings-invalid-repository";
pub const SETTINGS_DANGER_TITLE: &str = "Danger zone";
pub const SETTINGS_DANGER_ACTION: &str = "Reset all repository overrides";
pub const SETTINGS_DANGER_CONFIRM_TITLE: &str = "Reset repository overrides?";
pub const SETTINGS_DANGER_WARNING: &str =
    "Every overridden setting returns to its inherited value. This cannot be undone.";
pub const SETTINGS_DANGER_CONFIRM: &str = "Reset overrides";
pub const SETTINGS_DANGER_KEY: &str = "settings-reset-all";
pub const JOB_SAVING_SETTING: &str = "Saving setting";

pub struct SettingCopy {
    pub label: &'static str,
    pub section: &'static str,
    pub keywords: &'static str,
}

const fn setting(
    label: &'static str,
    section: &'static str,
    keywords: &'static str,
) -> SettingCopy {
    SettingCopy { label, section, keywords }
}

#[rustfmt::skip]
pub const fn setting_copy(id: SettingId) -> SettingCopy {
    match id {
        SettingId::AutomaticFetchScope => setting("Automatic fetch", "Automatic fetch", ""),
        SettingId::AutomaticFetchInterval => setting("Fetch interval", "Automatic fetch", ""),
        SettingId::AutomaticFetchPrune => setting("Remove deleted remote branches", "Automatic fetch", ""),
        SettingId::RestoreSessionOnLaunch => setting("Restore session", "Startup", "tabs startup reopen"),
        SettingId::AskBeforeMultilinePaste => setting("Ask before pasting several lines", "Terminal", "paste confirm lines shell"),
        SettingId::FeedbackEmail => setting("Feedback email", "Feedback", "contact report mail"),
        SettingId::FeedbackIdentified => setting("Identify feedback", "Feedback", "anonymous identity report"),
        SettingId::ShowPointer => setting("Show my pointer to other members", "Shared programmes", "presence cursor live team multiplayer"),
        SettingId::TeamRelay => setting("Relay", "Shared programmes", "relay network phone companion roaming self-hosted"),
        SettingId::TeamRelayUrl => setting("Own relay address", "Shared programmes", "relay server url self-hosted"),
        SettingId::ShareWeeklyTotals => setting("Share weekly agent totals", "Shared spaces", "agents statistics insights team privacy"),
        SettingId::NotifyChecks => setting("Checks", "Kinds", "ci build failed passed desktop"),
        SettingId::NotifyAgentWaiting => setting("Agent waits for an answer", "Kinds", "question tool approval desktop"),
        SettingId::NotifyAgentFinished => setting("Agent run finished", "Kinds", "done desktop"),
        SettingId::NotifyAgentFailed => setting("Agent run failed", "Kinds", "error desktop"),
        SettingId::NotifyNightBuild => setting("Night build summary", "Kinds", "programme morning desktop"),
        SettingId::NotifyReviewRequested => setting("Review requested", "Kinds", "reviewer desktop"),
        SettingId::NotifyReviewReceived => setting("Review of your pull request", "Kinds", "approved desktop"),
        SettingId::NotifyTitles => setting("Show titles", "Content", "privacy lock screen"),
        SettingId::NotifyQuietHours => setting("Quiet hours", "Quiet hours", "do not disturb night"),
        SettingId::NotifyQuietFrom => setting("Quiet from", "Quiet hours", "time"),
        SettingId::NotifyQuietUntil => setting("Quiet until", "Quiet hours", "time"),
        SettingId::NotifyNightSummaryAt => setting("Night build summary at", "Quiet hours", "time programme"),
        SettingId::Density => setting("Row density", "Layout", ""),
        SettingId::Theme => setting("Theme", "Colour", "dark light mode colour scheme"),
        SettingId::Accent => setting("Accent", "Colour", "color highlight"),
        SettingId::SyntaxScheme => setting("Syntax colour scheme", "Syntax highlighting", "code highlight tokens theme"),
        SettingId::SyntaxColors => setting("Syntax colour overrides", "Syntax highlighting", "code highlight override language token"),
        SettingId::FontSizePx => setting("Font size", "Text", "text size type"),
        SettingId::ScalePercent => setting("Interface scale", "Text", "zoom dpi"),
        SettingId::GraphHoverLineage => setting("Graph hover highlight", "Layout", "history lineage dim"),
        SettingId::MarkAgentCommits => setting("Mark commits written by agents", "Layout", "agent run icon author"),
        SettingId::DiffLayout => setting("Diff layout", "Diff", "split unified side by side"),
        SettingId::DiffScope => setting("Diff view", "Diff", "scrolling per file all files"),
        SettingId::AfterReviewSubmit => setting("After submitting a review", "Review", "close next pull request submit keep open"),
        SettingId::ReviewOrder => setting("Review order", "Ordering", ""),
        SettingId::DependencyNetworkMode => setting("Advisory lookups", "Scanning", ""),
        SettingId::EnabledEcosystems => setting("Ecosystems", "Scanning", ""),
        SettingId::SyncCadenceHours => setting("Sync cadence", "Advisory data", ""),
        SettingId::CorpusBudgetBytes => setting("Corpus budget", "Advisory data", ""),
        SettingId::DefaultIntegration => setting("Default integration", "Branch integration", ""),
        SettingId::ShowIntegrationChoiceMenu => setting("Show choice menu", "Branch integration", ""),
        SettingId::OfflineQuotaBytes => setting("Offline storage quota", "Offline", "disk space snapshots"),
        SettingId::ShowEngineMetrics => setting("Storage engine metrics", "Status bar", "footer telemetry queue latency"),
        SettingId::KeyboardBindings => setting("Shortcuts", "Shortcuts", "hotkeys keybindings chords"),
        SettingId::ReviewerCli => setting("Reviewer CLI", "Agent CLIs", ""),
        SettingId::FeatureCli => setting("Feature CLI", "Agent CLIs", ""),
        SettingId::ConflictCli => setting("Conflict CLI", "Agent CLIs", ""),
        SettingId::CodexModel => setting("Codex model", "Models", ""),
        SettingId::ClaudeCodeModel => setting("Claude Code model", "Models", ""),
        SettingId::AntigravityModel => setting("Antigravity model", "Models", "google gemini"),
        SettingId::MaxConcurrentAgents => setting("Concurrent agents", "Limits", "parallel workers"),
        SettingId::ContinueWithOtherAccountAtLimit => setting("At a limit, continue with another of my accounts", "Limits", "subscription usage switch"),
        SettingId::NetworkPolicy => setting("Network policy", "Isolation", ""),
        SettingId::MicrovmScratchRoot => setting("Working folder for virtual machines", "Isolation", "disk path folder directory scratch root"),
        SettingId::CpuCount => setting("vCPUs", "Resource limits", "cores processors"),
        SettingId::MemoryBytes => setting("Memory", "Resource limits", "ram"),
        SettingId::RuntimeSeconds => setting("Runtime limit", "Resource limits", ""),
        SettingId::OutputBytes => setting("Output limit", "Resource limits", ""),
        SettingId::WorktreeParentTemplate => setting("Parent directory", "Creation", "folder path directory"),
        SettingId::WorktreeBranchPrefix => setting("Branch prefix", "Creation", ""),
        SettingId::StructuralMerge => setting("Structural merge", "Merging", ""),
        SettingId::PullRequestsAutomaticSync => setting("Automatic sync", "Synchronisation", ""),
    }
}

pub const fn choice_label(choice: SettingChoice) -> &'static str {
    match choice {
        SettingChoice::ActiveRepository => "Open repository only",
        SettingChoice::AllRepositories => "All open tabs",
        SettingChoice::FiveMinutes => "5 minutes",
        SettingChoice::FifteenMinutes => "15 minutes",
        SettingChoice::SixtyMinutes => "60 minutes",
        SettingChoice::Compact => "Compact",
        SettingChoice::Comfortable => "Standard",
        SettingChoice::Spacious => "Spacious",
        SettingChoice::System => "System",
        SettingChoice::Light => "Light",
        SettingChoice::Dark => "Dark",
        SettingChoice::Classic => "Classic",
        SettingChoice::Vivid => "Vivid",
        SettingChoice::Muted => "Muted",
        SettingChoice::Violet => "Violet",
        SettingChoice::Blue => "Blue",
        SettingChoice::Teal => "Teal",
        SettingChoice::Rose => "Rose",
        SettingChoice::Amber => "Amber",
        SettingChoice::Ancestors => "Ancestors only",
        SettingChoice::Descendants => "Descendants only",
        SettingChoice::Both => "Ancestors and descendants",
        SettingChoice::Unified => "Unified",
        SettingChoice::Split => "Split",
        SettingChoice::PerFile => "Diff per file",
        SettingChoice::Scrolling => "Scrolling diff",
        SettingChoice::OpenNextReview => "Open next PR",
        SettingChoice::CloseReview => "Close review",
        SettingChoice::KeepReviewOpen => "Keep review open",
        SettingChoice::FastForwardOrMerge => "Fast-forward or merge",
        SettingChoice::Merge => "Merge commit",
        SettingChoice::Rebase => "Rebase",
        SettingChoice::Codex => "Codex",
        SettingChoice::ClaudeCode => "Claude Code",
        SettingChoice::FailedChecks => "Only failed",
        SettingChoice::EveryCheck => "Every result",
        SettingChoice::Ask => "Ask me",
        SettingChoice::On => "On",
        SettingChoice::Off => "Off",
        SettingChoice::Account => "Account relay",
        SettingChoice::Own => "Own address",
        SettingChoice::Allowlist => "Allowlist",
        SettingChoice::Offline => "Offline",
        SettingChoice::Online => "Online",
        SettingChoice::OpenPgp => "OpenPGP",
        SettingChoice::Ssh => "SSH",
        SettingChoice::X509 => "X.509",
    }
}

pub fn invalid_group(scope: SettingScope) -> &'static str {
    match scope {
        SettingScope::Global => SETTINGS_GLOBAL_INVALID_GROUP,
        SettingScope::Repository => SETTINGS_REPOSITORY_INVALID_GROUP,
    }
}

pub fn category_label(category: SettingCategory) -> &'static str {
    match category {
        SettingCategory::General => "General",
        SettingCategory::Appearance => "Appearance",
        SettingCategory::Git => "Git",
        SettingCategory::PullRequests => "Pull requests",
        SettingCategory::Review => "Review",
        SettingCategory::Dependencies => "Dependencies",
        SettingCategory::Performance => "Performance",
        SettingCategory::Keyboard => "Keyboard",
        SettingCategory::Agents => "Agents",
        SettingCategory::Sandboxing => "Sandboxing",
        SettingCategory::Worktrees => "Worktrees",
        SettingCategory::Notifications => "Notifications",
    }
}

pub fn group_label(group: SettingGroup) -> &'static str {
    match group {
        SettingGroup::Application => "Application",
        SettingGroup::Git => "Git",
        SettingGroup::Connections => "Connections",
        SettingGroup::Orchestration => "Orchestration",
        SettingGroup::System => "System",
    }
}

pub fn ecosystem_label(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => "npm",
        Ecosystem::CratesIo => "crates.io",
        Ecosystem::NuGet => "NuGet",
        Ecosystem::PyPi => "PyPI",
        Ecosystem::Go => "Go",
        Ecosystem::Maven => "Maven and Gradle",
        Ecosystem::Conan => "Conan",
        Ecosystem::Vcpkg => "vcpkg",
        Ecosystem::Other => "Other (from SBOM files)",
    }
}

pub const fn page_section_title(page: ManagedPage, scope: SettingScope) -> Option<&'static str> {
    match (page, scope) {
        (ManagedPage::EngineRemotes, SettingScope::Global) => Some("Approved remote hosts"),
        (ManagedPage::EngineRemotes, SettingScope::Repository) => Some("Repository remotes"),
        (ManagedPage::ModelProviders, _) => Some(super::MODEL_ACCOUNTS_TITLE),
        (ManagedPage::GuestImage, _) => Some("Image status"),
        (ManagedPage::About, _) => Some("This installation"),
        (
            ManagedPage::GitAccounts
            | ManagedPage::TeamSpace
            | ManagedPage::AiHelp
            | ManagedPage::UserLayers
            | ManagedPage::RepositoryAccess
            | ManagedPage::Companion,
            _,
        ) => None,
    }
}

pub const SIGNING_LOAD_FAILED: &str = "Commit signing settings could not be loaded";
pub const SIGNING_LOAD_GROUP: &str = "settings-signing-load";
pub const JOB_LOADING_SIGNING: &str = "Reading commit signing settings";
pub const SIGNING_EFFECTIVE_GROUP: &str = "Active repository";
pub const SIGNING_NO_REPOSITORY: &str = "No repository open";
pub const SIGNING_DEFAULT_SOURCE: &str = "default";

pub fn signing_label(key: SigningKey) -> &'static str {
    match key {
        SigningKey::Format => "Signature format",
        SigningKey::Key => "Signing key",
        SigningKey::CommitSign => "Sign commits",
        SigningKey::TagSign => "Sign tags",
        SigningKey::GpgProgram => "GPG program",
        SigningKey::SshProgram => "SSH signing program",
    }
}

pub fn signing_effective(effective: &SourcedSigningValue) -> String {
    let value = match &effective.value {
        Some(value) => value.as_str(),
        None => VALUE_UNSET,
    };
    let source = match &effective.level {
        Some(level) => level.as_str(),
        None => SIGNING_DEFAULT_SOURCE,
    };
    format!("{value} ({source})")
}

pub const EFFECT_ENABLED: &str = "Enabled";
pub const EFFECT_DISABLED: &str = "Disabled";
const PLURAL_SUFFIX: char = 's';
const SINGULAR_COUNT: u64 = 1;

const fn unit_label(unit: CountUnit) -> &'static str {
    match unit {
        CountUnit::Pixels => "px",
        CountUnit::Percent => "%",
        CountUnit::Commits => "commits",
        CountUnit::Agents => "agents",
        CountUnit::Vcpus => "vCPUs",
    }
}

pub fn number_value(unit: NumberUnit, value: u64) -> String {
    let singular = match unit {
        NumberUnit::Count(count) if value == SINGULAR_COUNT => {
            unit_label(count).strip_suffix(PLURAL_SUFFIX)
        }
        _ => None,
    };
    match (unit, singular) {
        (NumberUnit::Count(_), Some(singular)) => format!("{value} {singular}"),
        (NumberUnit::Count(count), None) => {
            format!("{} {}", unit.format(value), unit_label(count))
        }
        (NumberUnit::Duration(_) | NumberUnit::Bytes, _) => unit.format(value),
    }
}

fn without_suffix<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let split = text.len().checked_sub(suffix.len())?;
    let tail = text.get(split..)?;
    text.get(..split).filter(|_| tail.eq_ignore_ascii_case(suffix))
}

pub fn settings_rejection_summary(reason: SettingsEditRejection) -> &'static str {
    match reason {
        SettingsEditRejection::NumberOutOfRange | SettingsEditRejection::StoredNumberInvalid => {
            SETTINGS_NUMBER_OUT_OF_RANGE
        }
        SettingsEditRejection::NumberNotParsable
        | SettingsEditRejection::NumberNotWhole
        | SettingsEditRejection::NumberUnitMismatch => SETTINGS_NUMBER_NOT_PARSABLE,
        SettingsEditRejection::StoredValueMissing => SETTINGS_VALUE_MISSING,
        SettingsEditRejection::ValueKindMismatch => SETTINGS_VALUE_KIND_MISMATCH,
        SettingsEditRejection::UnknownKey
        | SettingsEditRejection::WrongScope
        | SettingsEditRejection::NoRepository
        | SettingsEditRejection::MissingSlot
        | SettingsEditRejection::StoredValueMismatch
        | SettingsEditRejection::ChordConflict
        | SettingsEditRejection::DerivationNotParsable
        | SettingsEditRejection::UnknownShortcut
        | SettingsEditRejection::ChordInvalid
        | SettingsEditRejection::ChordReserved => SETTINGS_NUMBER_REJECTED,
    }
}

pub fn is_incomplete_number(reason: SettingsEditRejection) -> bool {
    matches!(
        reason,
        SettingsEditRejection::NumberOutOfRange
            | SettingsEditRejection::StoredNumberInvalid
            | SettingsEditRejection::NumberNotParsable
            | SettingsEditRejection::NumberNotWhole
            | SettingsEditRejection::NumberUnitMismatch
    )
}

pub fn parse_number(bounds: NumberBounds, text: &str) -> Result<u64, SettingsEditRejection> {
    bounds.parse(number_digits(bounds.unit, text))
}

fn number_digits(unit: NumberUnit, text: &str) -> &str {
    let text = text.trim();
    let NumberUnit::Count(count) = unit else {
        return text;
    };
    let label = unit_label(count);
    let stripped = [Some(label), label.strip_suffix(PLURAL_SUFFIX)]
        .into_iter()
        .flatten()
        .find_map(|suffix| without_suffix(text, suffix));
    match stripped {
        Some(digits) => digits.trim_end(),
        None => text,
    }
}

pub fn number_range(bounds: &NumberBounds) -> String {
    format!("{} - {}", bounds.unit.format(bounds.min), number_value(bounds.unit, bounds.max))
}

pub const APPEARANCE_PREVIEW_TITLE: &str = "Preview";
pub const APPEARANCE_PREVIEW_TEXT: &str =
    "The quick brown fox jumps over the lazy dog. Changes show here before they are saved.";
pub const APPEARANCE_PREVIEW_ACTION: &str = "Primary action";

pub fn overridden_settings(count: usize) -> String {
    super::plural(count, "overridden setting", "overridden settings")
}

pub fn breadcrumb(root: &str, group: &str, page: &str) -> String {
    [root, group, page].join(SETTINGS_BREADCRUMB_SEPARATOR)
}

pub fn search_caption(category: SettingCategory, section: &str) -> String {
    [category_label(category), section].join(SETTINGS_BREADCRUMB_SEPARATOR)
}

pub fn default_toggle(on: bool) -> String {
    let value = if on { EFFECT_ENABLED } else { EFFECT_DISABLED };
    format!("{SETTINGS_DEFAULT}: {value}")
}

pub const fn reset_label(scope: SettingScope) -> &'static str {
    match scope {
        SettingScope::Global => SETTINGS_RESET_DEFAULT,
        SettingScope::Repository => SETTINGS_RESET_INHERITED,
    }
}

pub const SYNTAX_RESET: &str = "Reset";
pub const SYNTAX_HEX_PLACEHOLDER: &str = "#rrggbb";

pub const SYNTAX_LANGUAGE_COPY: [(&str, &str, &str); 17] = [
    (
        "typescript",
        "TypeScript",
        "export async function load(id: string): Promise<User> { return fetch(`/u/${id}`); } // 42",
    ),
    ("tsx", "TSX", "const Row = ({ n }: Props) => <li className=\"row\">{n + 1}</li>; // 42"),
    ("javascript", "JavaScript", "const total = items.map((item) => item.price * 2).length; // 42"),
    (
        "rust",
        "Rust",
        "pub fn load(id: u32) -> Result<User, Error> { users.get(&id).cloned().ok_or(Error::Missing) } // 42",
    ),
    ("json", "JSON", "{ \"name\": \"gitvane\", \"version\": 42, \"private\": true }"),
    ("toml", "TOML", "[package] name = \"gitvane\" version = \"0.42.0\" # 42"),
    ("yaml", "YAML", "name: gitvane # 42 version: \"0.42\" enabled: true"),
    (
        "csharp",
        "C#",
        "public async Task<User> LoadAsync(int id) { return await repo.FindAsync(id); } // 42",
    ),
    ("markdown", "Markdown", "# Title with `code` and a [link](https://example.com)"),
    ("python", "Python", "def load(id: int) -> User: return users.get(id)  # 42"),
    ("bash", "Shell", "for f in *.rs; do echo \"$f\" | wc -l; done # 42"),
    ("css", "CSS", ".row > a:hover { color: #1f6feb; margin: 4px 8px; } /* 42 */"),
    ("html", "HTML", "<a class=\"row\" href=\"/u/42\">Profile</a> <!-- 42 -->"),
    ("go", "Go", "func Load(id int) (*User, error) { return users[id], nil } // 42"),
    ("c", "C", "static int load(const char *path) { return open(path, O_RDONLY); } /* 42 */"),
    ("cpp", "C++", "std::vector<User> load(int id) { return repo.find(id); } // 42"),
    ("make", "Makefile", "build: main.o util.o ; $(CC) -o app $^ # 42"),
];

pub const fn syntax_kind_label(kind: SyntaxKind) -> &'static str {
    match kind {
        SyntaxKind::Keyword => "Keyword",
        SyntaxKind::String => "String",
        SyntaxKind::Number => "Number",
        SyntaxKind::Comment => "Comment",
        SyntaxKind::Type => "Type",
        SyntaxKind::Interface => "Interface",
        SyntaxKind::Function => "Function",
        SyntaxKind::Macro => "Macro",
        SyntaxKind::Property => "Property",
        SyntaxKind::Attribute => "Attribute",
        SyntaxKind::Tag => "Tag",
        SyntaxKind::Constant => "Constant",
        SyntaxKind::Label => "Label",
    }
}

pub const SHARE_TOTALS_ASK_TITLE: &str = "Share weekly totals?";
pub const SHARE_TOTALS_ASK_WARNING: &str =
    "The last four weeks go out at once. Every member of the space sees them.";
pub const SHARE_TOTALS_ASK_CONFIRM: &str = "Share";
