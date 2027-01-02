use super::{
    COMMON_DEFAULT, COMMON_DEFAULT_STANDARD, COMMON_ENABLED, COMMON_NOT_SET, EFFECT_DISABLED,
    SETTINGS_DEFINED_ELSEWHERE, SETTINGS_NUMBER_NOT_PARSABLE, SETTINGS_NUMBER_OUT_OF_RANGE,
    SETTINGS_NUMBER_REJECTED, SETTINGS_RESET_DEFAULT, SETTINGS_RESET_INHERITED,
    SETTINGS_VALUE_KIND_MISMATCH, SETTINGS_VALUE_MISSING,
};
use engine_git::signing::{APPLICATION_LEVEL, GLOBAL_LEVEL, LOCAL_LEVEL, SYSTEM_LEVEL};
use shared_errors::{NEWER_SETTINGS_REASON, UNKNOWN_SETTING_REASON};

use crate::element_ids::{SETTINGS_GLOBAL_INVALID_GROUP, SETTINGS_REPOSITORY_INVALID_GROUP};
use crate::symbols::SETTINGS_BREADCRUMB_SEPARATOR;
use shared_errors::SettingsEditRejection;
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{
    CountUnit, NumberUnit, SettingCategory, SettingGroup, SettingScope,
};
use shared_types::{Ecosystem, SourcedSigningValue};
use workspace_runtime::settings_document::NumberBounds;
use workspace_runtime::signing_rows::SigningKey;

use crate::model::{ManagedPage, SyntaxKind};

pub fn settings_kept_as(path: &std::path::Path) -> String {
    super::settings_damaged_file_kept(super::home_relative(path))
}

pub struct SettingCopy {
    pub label: ::texts::Caption,
    pub section: ::texts::Caption,
    pub keywords: ::texts::Caption,
}

fn setting(
    label: impl Into<::texts::Caption>,
    section: impl Into<::texts::Caption>,
    keywords: impl Into<::texts::Caption>,
) -> SettingCopy {
    SettingCopy { label: label.into(), section: section.into(), keywords: keywords.into() }
}

#[rustfmt::skip]
pub fn setting_copy(id: SettingId) -> SettingCopy {
    match id {
        SettingId::AutomaticFetchScope => setting(super::SETTINGS_AUTOMATIC_FETCH, super::SETTINGS_AUTOMATIC_FETCH, ""),
        SettingId::AutomaticFetchInterval => setting(super::SETTINGS_FETCH_INTERVAL, super::SETTINGS_AUTOMATIC_FETCH, ""),
        SettingId::AutomaticFetchPrune => setting(super::SETTINGS_REMOVE_DELETED_REMOTE_BRANCHES, super::SETTINGS_AUTOMATIC_FETCH, ""),
        SettingId::Language => setting(super::SETTINGS_LANGUAGE, super::SETTINGS_STARTUP, super::SETTINGS_LANGUAGE_GERMAN_ENGLISH),
        SettingId::RestoreSessionOnLaunch => setting(super::SETTINGS_RESTORE_SESSION, super::SETTINGS_STARTUP, super::SETTINGS_TABS_STARTUP_REOPEN),
        SettingId::AskBeforeMultilinePaste => setting(super::SETTINGS_ASK_BEFORE_PASTING_SEVERAL_LINES, "Terminal", super::SETTINGS_PASTE_CONFIRM_LINES_SHELL),
        SettingId::FeedbackEmail => setting(super::SETTINGS_FEEDBACK_EMAIL, "Feedback", super::SETTINGS_CONTACT_REPORT_MAIL),
        SettingId::FeedbackIdentified => setting(super::SETTINGS_IDENTIFY_FEEDBACK, "Feedback", super::SETTINGS_ANONYMOUS_IDENTITY_REPORT),
        SettingId::ShowPointer => setting(super::SETTINGS_SHOW_MY_POINTER_TO_OTHER_MEMBERS, super::SETTINGS_SHARED_PROGRAMMES, super::SETTINGS_PRESENCE_CURSOR_LIVE_TEAM_MULTIPLAYER),
        SettingId::TeamRelay => setting("Relay", super::SETTINGS_SHARED_PROGRAMMES, super::SETTINGS_RELAY_NETWORK_PHONE_COMPANION_ROAMING_SELF),
        SettingId::TeamRelayUrl => setting(super::SETTINGS_OWN_RELAY_ADDRESS, super::SETTINGS_SHARED_PROGRAMMES, super::SETTINGS_RELAY_SERVER_URL_SELF_HOSTED),
        SettingId::ShareWeeklyTotals => setting(super::SETTINGS_SHARE_WEEKLY_AGENT_TOTALS, super::SETTINGS_SHARED_SPACES, super::SETTINGS_AGENTS_STATISTICS_INSIGHTS_TEAM_PRIVACY),
        SettingId::NotifyChecks => setting(super::COMMON_CHECKS, super::SETTINGS_KINDS, super::SETTINGS_CI_BUILD_FAILED_PASSED_DESKTOP),
        SettingId::NotifyAgentWaiting => setting(super::SETTINGS_AGENT_WAITS_FOR_AN_ANSWER, super::SETTINGS_KINDS, super::SETTINGS_QUESTION_TOOL_APPROVAL_DESKTOP),
        SettingId::NotifyAgentFinished => setting(super::SETTINGS_AGENT_RUN_FINISHED, super::SETTINGS_KINDS, super::SETTINGS_DONE_DESKTOP),
        SettingId::NotifyAgentFailed => setting(super::SETTINGS_AGENT_RUN_FAILED, super::SETTINGS_KINDS, super::SETTINGS_ERROR_DESKTOP),
        SettingId::NotifyNightBuild => setting(super::SETTINGS_NIGHT_BUILD_SUMMARY, super::SETTINGS_KINDS, super::SETTINGS_PROGRAMME_MORNING_DESKTOP),
        SettingId::NotifyReviewRequested => setting(super::COMMON_REVIEW_REQUESTED, super::SETTINGS_KINDS, super::SETTINGS_REVIEWER_DESKTOP),
        SettingId::NotifyReviewReceived => setting(super::SETTINGS_REVIEW_OF_YOUR_PULL_REQUEST, super::SETTINGS_KINDS, super::SETTINGS_APPROVED_DESKTOP),
        SettingId::NotifyTitles => setting(super::SETTINGS_SHOW_TITLES, super::SETTINGS_CONTENT, super::SETTINGS_PRIVACY_LOCK_SCREEN),
        SettingId::NotifyQuietHours => setting(super::SETTINGS_QUIET_HOURS, super::SETTINGS_QUIET_HOURS, super::SETTINGS_DO_NOT_DISTURB_NIGHT),
        SettingId::NotifyQuietFrom => setting(super::SETTINGS_QUIET_FROM, super::SETTINGS_QUIET_HOURS, super::SETTINGS_TIME),
        SettingId::NotifyQuietUntil => setting(super::SETTINGS_QUIET_UNTIL, super::SETTINGS_QUIET_HOURS, super::SETTINGS_TIME),
        SettingId::NotifyNightSummaryAt => setting(super::SETTINGS_NIGHT_BUILD_SUMMARY_AT, super::SETTINGS_QUIET_HOURS, super::SETTINGS_TIME_PROGRAMME),
        SettingId::Density => setting(super::SETTINGS_ROW_DENSITY, super::SETTINGS_LAYOUT, ""),
        SettingId::Theme => setting(super::SETTINGS_THEME, super::SETTINGS_COLOUR, super::SETTINGS_DARK_LIGHT_MODE_COLOUR_SCHEME),
        SettingId::Accent => setting(super::SETTINGS_ACCENT, super::SETTINGS_COLOUR, super::SETTINGS_COLOR_HIGHLIGHT),
        SettingId::SyntaxScheme => setting(super::SETTINGS_SYNTAX_COLOUR_SCHEME, super::SETTINGS_SYNTAX_HIGHLIGHTING, super::SETTINGS_CODE_HIGHLIGHT_TOKENS_THEME),
        SettingId::SyntaxColors => setting(super::SETTINGS_SYNTAX_COLOUR_OVERRIDES, super::SETTINGS_SYNTAX_HIGHLIGHTING, super::SETTINGS_CODE_HIGHLIGHT_OVERRIDE_LANGUAGE_TOKEN),
        SettingId::FontSizePx => setting(super::SETTINGS_FONT_SIZE, super::COMMON_TEXT, super::SETTINGS_TEXT_SIZE_TYPE),
        SettingId::ScalePercent => setting(super::SETTINGS_INTERFACE_SCALE, super::COMMON_TEXT, super::SETTINGS_ZOOM_DPI),
        SettingId::GraphHoverLineage => setting(super::SETTINGS_GRAPH_HOVER_HIGHLIGHT, super::SETTINGS_LAYOUT, super::SETTINGS_HISTORY_LINEAGE_DIM),
        SettingId::MarkAgentCommits => setting(super::SETTINGS_MARK_COMMITS_WRITTEN_BY_AGENTS, super::SETTINGS_LAYOUT, super::SETTINGS_AGENT_RUN_ICON_AUTHOR),
        SettingId::DiffLayout => setting(super::SETTINGS_DIFF_LAYOUT, "Diff", super::SETTINGS_SPLIT_UNIFIED_SIDE_BY_SIDE),
        SettingId::DiffScope => setting(super::SETTINGS_DIFF_VIEW, "Diff", super::SETTINGS_SCROLLING_PER_FILE_ALL_FILES),
        SettingId::AfterReviewSubmit => setting(super::SETTINGS_AFTER_SUBMITTING_A_REVIEW, "Review", super::SETTINGS_CLOSE_NEXT_PULL_REQUEST_SUBMIT_KEEP),
        SettingId::ReviewOrder => setting(super::SETTINGS_REVIEW_ORDER, super::SETTINGS_ORDERING, ""),
        SettingId::DependencyNetworkMode => setting(super::SETTINGS_ADVISORY_LOOKUPS, super::SETTINGS_SCANNING, ""),
        SettingId::EnabledEcosystems => setting(super::SETTINGS_ECOSYSTEMS, super::SETTINGS_ECOSYSTEMS, ""),
        SettingId::SyncCadenceHours => setting(super::SETTINGS_SYNC_CADENCE, super::SETTINGS_ADVISORY_DATA, ""),
        SettingId::CorpusBudgetBytes => setting(super::SETTINGS_CORPUS_BUDGET, super::SETTINGS_ADVISORY_DATA, ""),
        SettingId::DefaultIntegration => setting(super::SETTINGS_DEFAULT_INTEGRATION, super::SETTINGS_BRANCH_INTEGRATION, ""),
        SettingId::ShowIntegrationChoiceMenu => setting(super::SETTINGS_SHOW_CHOICE_MENU, super::SETTINGS_BRANCH_INTEGRATION, ""),
        SettingId::OfflineQuotaBytes => setting(super::SETTINGS_OFFLINE_STORAGE_QUOTA, "Offline", super::SETTINGS_DISK_SPACE_SNAPSHOTS),
        SettingId::ShowEngineMetrics => setting(super::SETTINGS_STORAGE_ENGINE_METRICS, super::SETTINGS_STATUS_BAR, super::SETTINGS_FOOTER_TELEMETRY_QUEUE_LATENCY),
        SettingId::KeyboardBindings => setting(super::COMMON_SHORTCUTS, super::COMMON_SHORTCUTS, super::SETTINGS_HOTKEYS_KEYBINDINGS_CHORDS),
        SettingId::ReviewerCli => setting(super::SETTINGS_REVIEWER_CLI, super::SETTINGS_AGENT_CLIS, ""),
        SettingId::FeatureCli => setting(super::SETTINGS_FEATURE_CLI, super::SETTINGS_AGENT_CLIS, ""),
        SettingId::ConflictCli => setting(super::SETTINGS_CONFLICT_CLI, super::SETTINGS_AGENT_CLIS, ""),
        SettingId::CodexModel => setting(super::SETTINGS_CODEX_MODEL, super::COMMON_MODELS, ""),
        SettingId::ClaudeCodeModel => setting(super::SETTINGS_CLAUDE_CODE_MODEL, super::COMMON_MODELS, ""),
        SettingId::AntigravityModel => setting(super::SETTINGS_ANTIGRAVITY_MODEL, super::COMMON_MODELS, super::SETTINGS_GOOGLE_GEMINI),
        SettingId::MaxConcurrentAgents => setting(super::SETTINGS_CONCURRENT_AGENTS, super::COMMON_LIMITS, super::SETTINGS_PARALLEL_WORKERS),
        SettingId::ContinueWithOtherAccountAtLimit => setting(super::SETTINGS_CONTINUE_WITH_ANOTHER_ACCOUNT_AT_A, super::COMMON_LIMITS, super::SETTINGS_SUBSCRIPTION_USAGE_SWITCH),
        SettingId::NetworkPolicy => setting(super::SETTINGS_NETWORK_POLICY, super::SETTINGS_ISOLATION, ""),
        SettingId::MicrovmScratchRoot => setting(super::SETTINGS_WORKING_FOLDER_FOR_VIRTUAL_MACHINES, super::SETTINGS_ISOLATION, super::SETTINGS_DISK_PATH_FOLDER_DIRECTORY_SCRATCH_ROOT),
        SettingId::CpuCount => setting("vCPUs", super::SETTINGS_RESOURCE_LIMITS, super::SETTINGS_CORES_PROCESSORS),
        SettingId::MemoryBytes => setting(super::SETTINGS_MEMORY, super::SETTINGS_RESOURCE_LIMITS, super::SETTINGS_RAM),
        SettingId::RuntimeSeconds => setting(super::SETTINGS_RUNTIME_LIMIT, super::SETTINGS_RESOURCE_LIMITS, ""),
        SettingId::OutputBytes => setting(super::SETTINGS_OUTPUT_LIMIT, super::SETTINGS_RESOURCE_LIMITS, ""),
        SettingId::WorktreeParentTemplate => setting(super::SETTINGS_PARENT_DIRECTORY, super::SETTINGS_CREATION, super::SETTINGS_FOLDER_PATH_DIRECTORY),
        SettingId::WorktreeBranchPrefix => setting(super::SETTINGS_BRANCH_PREFIX, super::SETTINGS_CREATION, ""),
        SettingId::StructuralMerge => setting(super::SETTINGS_STRUCTURAL_MERGE, super::COMMON_MERGING, ""),
        SettingId::PullRequestsAutomaticSync => setting(super::SETTINGS_AUTOMATIC_SYNC, super::SETTINGS_SYNCHRONISATION, ""),
    }
}

pub fn choice_label(choice: SettingChoice) -> &'static str {
    match choice {
        SettingChoice::ActiveRepository => super::SETTINGS_OPEN_REPOSITORY_ONLY.as_str(),
        SettingChoice::AllRepositories => super::SETTINGS_ALL_OPEN_TABS.as_str(),
        SettingChoice::FiveMinutes => super::SETTINGS_5_MINUTES.as_str(),
        SettingChoice::FifteenMinutes => super::SETTINGS_15_MINUTES.as_str(),
        SettingChoice::SixtyMinutes => super::SETTINGS_60_MINUTES.as_str(),
        SettingChoice::Compact => super::SETTINGS_COMPACT.as_str(),
        SettingChoice::Comfortable => "Standard",
        SettingChoice::Spacious => super::SETTINGS_SPACIOUS.as_str(),
        SettingChoice::System => "System",
        SettingChoice::English => super::SETTINGS_LANGUAGE_ENGLISH.as_str(),
        SettingChoice::German => super::SETTINGS_LANGUAGE_GERMAN.as_str(),
        SettingChoice::Light => super::SETTINGS_LIGHT.as_str(),
        SettingChoice::Dark => super::SETTINGS_DARK.as_str(),
        SettingChoice::Classic => super::SETTINGS_CLASSIC.as_str(),
        SettingChoice::Vivid => super::SETTINGS_VIVID.as_str(),
        SettingChoice::Muted => super::SETTINGS_MUTED.as_str(),
        SettingChoice::Violet => super::SETTINGS_VIOLET.as_str(),
        SettingChoice::Blue => super::SETTINGS_BLUE.as_str(),
        SettingChoice::Teal => super::SETTINGS_TEAL.as_str(),
        SettingChoice::Rose => super::SETTINGS_ROSE.as_str(),
        SettingChoice::Amber => super::SETTINGS_AMBER.as_str(),
        SettingChoice::Ancestors => super::SETTINGS_ANCESTORS_ONLY.as_str(),
        SettingChoice::Descendants => super::SETTINGS_DESCENDANTS_ONLY.as_str(),
        SettingChoice::Both => super::SETTINGS_ANCESTORS_AND_DESCENDANTS.as_str(),
        SettingChoice::Unified => super::SETTINGS_UNIFIED.as_str(),
        SettingChoice::Split => super::SETTINGS_SPLIT.as_str(),
        SettingChoice::PerFile => super::SETTINGS_DIFF_PER_FILE.as_str(),
        SettingChoice::Scrolling => super::SETTINGS_SCROLLING_DIFF.as_str(),
        SettingChoice::OpenNextReview => super::SETTINGS_OPEN_NEXT_PR.as_str(),
        SettingChoice::CloseReview => super::SETTINGS_CLOSE_REVIEW.as_str(),
        SettingChoice::KeepReviewOpen => super::SETTINGS_KEEP_REVIEW_OPEN.as_str(),
        SettingChoice::FastForwardOrMerge => super::SETTINGS_FAST_FORWARD_OR_MERGE.as_str(),
        SettingChoice::Merge => super::COMMON_MERGE_COMMIT.as_str(),
        SettingChoice::Rebase => "Rebase",
        SettingChoice::Codex => "Codex",
        SettingChoice::ClaudeCode => "Claude Code",
        SettingChoice::FailedChecks => super::SETTINGS_ONLY_FAILED.as_str(),
        SettingChoice::EveryCheck => super::SETTINGS_EVERY_RESULT.as_str(),
        SettingChoice::Ask => super::SETTINGS_ASK_ME.as_str(),
        SettingChoice::On => super::COMMON_ON.as_str(),
        SettingChoice::Off => super::COMMON_OFF.as_str(),
        SettingChoice::Account => super::SETTINGS_ACCOUNT_RELAY.as_str(),
        SettingChoice::Own => super::SETTINGS_OWN_ADDRESS.as_str(),
        SettingChoice::Allowlist => super::SETTINGS_ALLOWLIST.as_str(),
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

pub fn category_label(category: SettingCategory) -> ::texts::Caption {
    match category {
        SettingCategory::General => super::COMMON_GENERAL.into(),
        SettingCategory::Appearance => super::SETTINGS_APPEARANCE.into(),
        SettingCategory::Git => "Git".into(),
        SettingCategory::PullRequests => super::COMMON_PULL_REQUESTS.into(),
        SettingCategory::Review => "Review".into(),
        SettingCategory::Dependencies => super::COMMON_DEPENDENCIES.into(),
        SettingCategory::Performance => super::SETTINGS_PERFORMANCE.into(),
        SettingCategory::Keyboard => super::SETTINGS_KEYBOARD.into(),
        SettingCategory::Agents => "Agents".into(),
        SettingCategory::Sandboxing => "Sandboxing".into(),
        SettingCategory::Worktrees => "Worktrees".into(),
        SettingCategory::Notifications => super::SETTINGS_NOTIFICATIONS.into(),
    }
}

pub fn group_label(group: SettingGroup) -> &'static str {
    match group {
        SettingGroup::Application => super::COMMON_APPLICATION.as_str(),
        SettingGroup::Git => "Git",
        SettingGroup::Connections => super::SETTINGS_CONNECTIONS.as_str(),
        SettingGroup::Orchestration => super::SETTINGS_ORCHESTRATION.as_str(),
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
        Ecosystem::Maven => super::SETTINGS_MAVEN_AND_GRADLE.as_str(),
        Ecosystem::Conan => "Conan",
        Ecosystem::Vcpkg => "vcpkg",
        Ecosystem::Other => super::SETTINGS_OTHER_FROM_SBOM_FILES.as_str(),
    }
}

pub fn page_section_title(page: ManagedPage, scope: SettingScope) -> Option<&'static str> {
    match (page, scope) {
        (ManagedPage::EngineRemotes, SettingScope::Global) => {
            Some(super::SETTINGS_APPROVED_REMOTE_HOSTS.as_str())
        }
        (ManagedPage::EngineRemotes, SettingScope::Repository) => {
            Some(super::SETTINGS_REPOSITORY_REMOTES.as_str())
        }
        (ManagedPage::GuestImage, _) => Some(super::SETTINGS_IMAGE_STATUS.as_str()),
        (ManagedPage::About, _) => Some(super::SETTINGS_THIS_INSTALLATION.as_str()),
        (
            ManagedPage::GitAccounts
            | ManagedPage::TeamSpace
            | ManagedPage::ModelProviders
            | ManagedPage::AiHelp
            | ManagedPage::UserLayers
            | ManagedPage::RepositoryAccess
            | ManagedPage::Companion,
            _,
        ) => None,
    }
}

pub fn signing_label(key: SigningKey) -> ::texts::Caption {
    match key {
        SigningKey::UserName => super::COMMON_NAME.into(),
        SigningKey::UserEmail => super::SETTINGS_COMMIT_EMAIL.into(),
        SigningKey::Format => super::SETTINGS_SIGNATURE_FORMAT.into(),
        SigningKey::Key => super::SETTINGS_SIGNING_KEY.into(),
        SigningKey::CommitSign => super::SETTINGS_SIGN_COMMITS.into(),
        SigningKey::TagSign => super::SETTINGS_SIGN_TAGS.into(),
        SigningKey::GpgProgram => super::SETTINGS_GPG_PROGRAM.into(),
        SigningKey::SshProgram => super::SETTINGS_SSH_SIGNING_PROGRAM.into(),
    }
}

pub fn signing_effective(effective: &SourcedSigningValue) -> String {
    let value = match &effective.value {
        Some(value) => value.as_str(),
        None => COMMON_NOT_SET.as_str(),
    };
    let source = match effective.level.as_deref() {
        Some(LOCAL_LEVEL) => super::COMMON_THIS_REPOSITORY.as_str().to_owned(),
        Some(GLOBAL_LEVEL) => super::IDENTITY_SCOPE_EVERYWHERE.as_str().to_owned(),
        Some(SYSTEM_LEVEL) => super::SIGNING_LEVEL_SYSTEM.as_str().to_owned(),
        Some(APPLICATION_LEVEL) => super::COMMON_APPLICATION.as_str().to_owned(),
        Some(file) => super::home_relative(file),
        None => COMMON_DEFAULT_STANDARD.as_str().to_owned(),
    };
    format!("{value} ({source})")
}

const SINGULAR_COUNT: u64 = 1;
const PLURAL_COUNT: u64 = 2;

fn counted(unit: CountUnit, value: u64, shown: &str) -> String {
    match unit {
        CountUnit::Pixels => format!("{shown} px"),
        CountUnit::Percent => format!("{shown} %"),
        CountUnit::Commits => super::settings_commit_count(shown, value),
        CountUnit::Agents => super::settings_agent_count(shown, value),
        CountUnit::Vcpus => super::settings_vcpu_count(shown, value),
    }
}

pub fn number_value(unit: NumberUnit, value: u64) -> String {
    match unit {
        NumberUnit::Count(count) => counted(count, value, &unit.format(value)),
        NumberUnit::Duration(_) | NumberUnit::Bytes => unit.format(value),
    }
}

fn without_suffix<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let split = text.len().checked_sub(suffix.len())?;
    let tail = text.get(split..)?;
    text.get(..split).filter(|_| tail.eq_ignore_ascii_case(suffix))
}

pub fn settings_rejection_summary(reason: SettingsEditRejection) -> ::texts::Text {
    match reason {
        SettingsEditRejection::NumberOutOfRange | SettingsEditRejection::StoredNumberInvalid => {
            SETTINGS_NUMBER_OUT_OF_RANGE
        }
        SettingsEditRejection::NumberNotParsable
        | SettingsEditRejection::NumberNotWhole
        | SettingsEditRejection::NumberUnitMismatch => SETTINGS_NUMBER_NOT_PARSABLE,
        SettingsEditRejection::StoredValueMissing => SETTINGS_VALUE_MISSING,
        SettingsEditRejection::ValueKindMismatch => SETTINGS_VALUE_KIND_MISMATCH,
        SettingsEditRejection::DefinedElsewhere => SETTINGS_DEFINED_ELSEWHERE,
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
    let stripped = [PLURAL_COUNT, SINGULAR_COUNT]
        .into_iter()
        .find_map(|value| without_suffix(text, counted(count, value, "").trim()));
    match stripped {
        Some(digits) => digits.trim_end(),
        None => text,
    }
}

pub fn number_range(bounds: &NumberBounds) -> String {
    format!("{} - {}", bounds.unit.format(bounds.min), number_value(bounds.unit, bounds.max))
}

pub fn breadcrumb(root: &str, group: &str, page: &str) -> String {
    [root, group, page].join(SETTINGS_BREADCRUMB_SEPARATOR)
}

pub fn search_caption(category: SettingCategory, section: &str) -> String {
    [category_label(category).as_str(), section].join(SETTINGS_BREADCRUMB_SEPARATOR)
}

pub fn default_toggle(on: bool) -> String {
    let value = if on { COMMON_ENABLED } else { EFFECT_DISABLED };
    format!("{COMMON_DEFAULT}: {value}")
}

pub const fn reset_label(scope: SettingScope) -> ::texts::Text {
    match scope {
        SettingScope::Global => SETTINGS_RESET_DEFAULT,
        SettingScope::Repository => SETTINGS_RESET_INHERITED,
    }
}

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

pub fn syntax_kind_label(kind: SyntaxKind) -> &'static str {
    match kind {
        SyntaxKind::Keyword => super::SETTINGS_KEYWORD.as_str(),
        SyntaxKind::String => super::SETTINGS_STRING.as_str(),
        SyntaxKind::Number => super::SETTINGS_NUMBER.as_str(),
        SyntaxKind::Comment => super::COMMON_COMMENT.as_str(),
        SyntaxKind::Type => super::COMMON_TYPE.as_str(),
        SyntaxKind::Interface => "Interface",
        SyntaxKind::Function => super::SETTINGS_FUNCTION.as_str(),
        SyntaxKind::Macro => super::SETTINGS_MACRO.as_str(),
        SyntaxKind::Property => super::SETTINGS_PROPERTY.as_str(),
        SyntaxKind::Attribute => super::SETTINGS_ATTRIBUTE.as_str(),
        SyntaxKind::Tag => "Tag",
        SyntaxKind::Constant => super::SETTINGS_CONSTANT.as_str(),
        SyntaxKind::Label => "Label",
    }
}

pub fn settings_file_sentence(path: &str, line: Option<u32>, reason: &str) -> String {
    if reason.ends_with(NEWER_SETTINGS_REASON) {
        return super::settings_file_newer(path);
    }
    let place = match line {
        Some(line) => super::settings_file_place(line, path),
        None => path.to_owned(),
    };
    match reason.split_once(UNKNOWN_SETTING_REASON) {
        Some((_, name)) => super::settings_file_unknown(place, name.trim_start()),
        None => super::settings_file_unreadable(place),
    }
}
