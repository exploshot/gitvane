use shared_errors::SettingsEditRejection;
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{
    CountUnit, NumberUnit, SettingCategory, SettingGroup, SettingScope,
};
use shared_types::{Ecosystem, SourcedSigningValue};
use workspace_runtime::settings_document::NumberBounds;
use workspace_runtime::signing_rows::SigningKey;

use super::VALUE_UNSET;
use crate::model::{ManagedPage, SavedSession, SyntaxKind};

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
pub const SETTINGS_SHORTCUT_HINT: &str =
    "Select a shortcut and press a key combination to change it.";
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
pub const SETTINGS_RULE_EXAMPLE: &str = "A rule pairs files that belong together, for example a source file and its test, so the review shows them one after the other. Use * to match any name.";
pub const SETTINGS_RULE_REJECTED: &str = "The rule was not added";
pub const SETTINGS_RULE_NONE: &str = "No rules yet. A rule tells the review which files belong together so they are read in sequence.";
pub const SETTINGS_NUMBER_REJECTED: &str = "The value was not applied";
pub const SETTINGS_NUMBER_OUT_OF_RANGE: &str = "The number is outside the allowed range";
pub const SETTINGS_NUMBER_NOT_PARSABLE: &str = "The value is not a number";
pub const SETTINGS_VALUE_KIND_MISMATCH: &str = "The value is not one of the available choices";
pub const SETTINGS_VALUE_MISSING: &str = "The setting has no stored value";
pub const SETTINGS_TEXT_PLACEHOLDER: &str = "Empty";
pub const SETTINGS_NO_MATCHES: &str = "No settings match your search.";
pub const SETTINGS_NO_REPOSITORY: &str = "Open a repository to edit its settings.";
pub const SETTINGS_UNAVAILABLE: &str = "Settings are unavailable";
pub const SETTINGS_NOT_ATTACHED: &str = "The settings view is not attached to the shell";
pub const SETTINGS_REPOSITORY_UNAVAILABLE: &str = "Repository settings are unavailable";
pub const SETTINGS_INVALID: &str = "A settings file is invalid";
pub const SETTINGS_SHOW_FILE: &str = "Show file";
pub const SETTINGS_START_DEFAULTS: &str = "Start with default settings";
pub const SETTINGS_START_DEFAULTS_TITLE: &str = "Start with default settings?";
pub const SETTINGS_START_DEFAULTS_WARNING: &str = "Every setting goes back to its default, except \
     that the agent network, the team relay, automatic fetch and the version check are turned off \
     and dependency checks stay offline.";
pub const SETTINGS_START_REPOSITORY_DEFAULTS_WARNING: &str = "Every setting of this repository goes \
     back to its default, except that automatic pull request sync is turned off.";
pub fn settings_condition_note(
    condition: &store::SettingsCondition,
    file: &str,
    line: Option<u32>,
) -> String {
    use store::SettingsCondition::{Damaged, Newer, Unopenable, Usable};
    match condition {
        Usable => format!("GitVane could not follow changes to {file}. The details say why."),
        Newer => {
            shared_errors::settings_file_sentence(file, None, shared_errors::NEWER_SETTINGS_REASON)
        }
        Damaged { rejected: Some(rejected) } => format!(
            "GitVane cannot use {rejected} in {file}. Your settings stay unchanged until the file \
             is repaired."
        ),
        Damaged { rejected: None } | Unopenable => {
            shared_errors::settings_file_sentence(file, line, "")
        }
    }
}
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
pub const SETTINGS_DANGER_DESCRIPTION: &str =
    "Remove every repository override and fall back to the global values.";
pub const SETTINGS_DANGER_ACTION: &str = "Reset all repository overrides";
pub const SETTINGS_DANGER_CONFIRM_TITLE: &str = "Reset repository overrides?";
pub const SETTINGS_DANGER_WARNING: &str =
    "Every overridden setting returns to its inherited value. This cannot be undone.";
pub const SETTINGS_DANGER_CONFIRM: &str = "Reset overrides";
pub const SETTINGS_DANGER_KEY: &str = "settings-reset-all";
pub const JOB_SAVING_SETTING: &str = "Saving setting";

pub struct SettingCopy {
    pub label: &'static str,
    pub description: &'static str,
    pub section: &'static str,
    pub keywords: &'static str,
}

const fn setting(
    label: &'static str,
    description: &'static str,
    section: &'static str,
    keywords: &'static str,
) -> SettingCopy {
    SettingCopy { label, description, section, keywords }
}

#[rustfmt::skip]
pub const fn setting_copy(id: SettingId) -> SettingCopy {
    match id {
        SettingId::AutomaticFetchScope => setting("Automatic fetch", "Fetch remote-tracking branches in the background.", "Automatic fetch", ""),
        SettingId::AutomaticFetchInterval => setting("Fetch interval", "Time between successful automatic fetches.", "Automatic fetch", ""),
        SettingId::AutomaticFetchPrune => setting("Remove deleted remote branches", "Remove tracking branches that are gone on the remote.", "Automatic fetch", ""),
        SettingId::RestoreSessionOnLaunch => setting("Restore session", "Reopen the previous tabs on launch.", "Startup", "tabs startup reopen"),
        SettingId::AskBeforeMultilinePaste => setting("Ask before pasting several lines", "Ask before sending a paste of several lines to the shell. Text with hidden or control characters still asks.", "Terminal", "paste confirm lines shell"),
        SettingId::FeedbackEmail => setting("Feedback email", "Address remembered for feedback reports.", "Feedback", "contact report mail"),
        SettingId::FeedbackIdentified => setting("Identify feedback", "Attach your email to feedback reports instead of sending them anonymously.", "Feedback", "anonymous identity report"),
        SettingId::ShowPointer => setting("Show my pointer to other members", "On shared programmes, members of the space see your pointer, selection and typing, and you see theirs. Devices connect directly when they can, so members can see each other's IP address.", "Shared programmes", "presence cursor live team multiplayer"),
        SettingId::TeamRelay => setting("Relay", "Connects devices that cannot reach each other directly: your GitVane account's relay (none without an account), your own, or none. The relay cannot read the content, but it sees your IP address, which devices talk, when and how much. Signing out in the app applies at once; signing out with gv while the app runs, signing in or changing this applies after a restart.", "Shared programmes", "relay network phone companion roaming self-hosted"),
        SettingId::TeamRelayUrl => setting("Own relay address", "Used when Relay is set to Own address: https, without user name or password. Empty means no relay. A change applies after a restart.", "Shared programmes", "relay server url self-hosted"),
        SettingId::ShareWeeklyTotals => setting("Share weekly agent totals", "Shares weekly figures about this device's agent runs with the spaces its repositories are linked to. Per agent and repository: how many runs there were, how many finished, succeeded, reached a pull request, were merged and were edited afterwards, and how long they took. It starts with the last four finished weeks and corrects them when a figure changes. Every member of the space can see this device's totals; the relay cannot. Titles, paths, user names and prompts are never written. Turning this off or unlinking a repository removes its totals, but members can still read earlier ones in the document's history.", "Shared spaces", "agents statistics insights team privacy"),
        SettingId::NotifyChecks => setting("Checks", "Checks of your pull requests, of those that wait for your review and of branches you push.", "Kinds", "ci build failed passed desktop"),
        SettingId::NotifyAgentWaiting => setting("Agent waits for an answer", "A run started in this window or in an open repository asks for your decision.", "Kinds", "question tool approval desktop"),
        SettingId::NotifyAgentFinished => setting("Agent run finished", "An agent run of any repository on this computer completed.", "Kinds", "done desktop"),
        SettingId::NotifyAgentFailed => setting("Agent run failed", "An agent run of any repository on this computer failed.", "Kinds", "error desktop"),
        SettingId::NotifyNightBuild => setting("Night build summary", "One summary of the scheduled programme builds.", "Kinds", "programme morning desktop"),
        SettingId::NotifyReviewRequested => setting("Review requested", "Someone asks you to review a pull request.", "Kinds", "reviewer desktop"),
        SettingId::NotifyReviewReceived => setting("Review of your pull request", "Your pull request is approved or changes are requested.", "Kinds", "approved desktop"),
        SettingId::NotifyTitles => setting("Show titles", "Add pull request titles and run names. They can appear on a locked screen.", "Content", "privacy lock screen"),
        SettingId::NotifyQuietHours => setting("Quiet hours", "Hold notifications during these hours and show them afterwards.", "Quiet hours", "do not disturb night"),
        SettingId::NotifyQuietFrom => setting("Quiet from", "Start of the quiet hours as HH:MM.", "Quiet hours", "time"),
        SettingId::NotifyQuietUntil => setting("Quiet until", "End of the quiet hours as HH:MM.", "Quiet hours", "time"),
        SettingId::NotifyNightSummaryAt => setting("Night build summary at", "Time of the morning summary as HH:MM.", "Quiet hours", "time programme"),
        SettingId::Density => setting("Row density", "Compact shows more rows, spacious is easier to hit.", "Layout", ""),
        SettingId::Theme => setting("Theme", "Light, dark or follow the system.", "Colour", "dark light mode colour scheme"),
        SettingId::Accent => setting("Accent", "Accent colour of the interface.", "Colour", "color highlight"),
        SettingId::SyntaxScheme => setting("Syntax colour scheme", "Colours used for code in diffs, files and the built-in editor.", "Syntax highlighting", "code highlight tokens theme"),
        SettingId::SyntaxColors => setting("Syntax colour overrides", "Override the colour of one syntax element kind for one language.", "Syntax highlighting", "code highlight override language token"),
        SettingId::FontSizePx => setting("Font size", "Base interface font size.", "Text", "text size type"),
        SettingId::ScalePercent => setting("Interface scale", "Zoom of the whole interface.", "Text", "zoom dpi"),
        SettingId::ContentWidth => setting("Content width", "Fluid or readable page width.", "Layout", ""),
        SettingId::GraphHoverLineage => setting("Graph hover highlight", "Which commits stay bright while hovering a commit in the graph.", "Layout", "history lineage dim"),
        SettingId::MarkAgentCommits => setting("Mark commits written by agents", "Show an icon on commits written by agent runs on this computer. A commit without a mark does not mean that a person wrote it.", "Layout", "agent run icon author"),
        SettingId::DiffLayout => setting("Diff layout", "Unified or split diff.", "Diff", "split unified side by side"),
        SettingId::DiffScope => setting("Diff view", "Show one file at a time or scroll through every changed file, in changes and in commits.", "Diff", "scrolling per file all files"),
        SettingId::AfterReviewSubmit => setting("After submitting a review", "Open the next pull request in the list, close the review, or keep it open.", "Review", "close next pull request submit keep open"),
        SettingId::ReviewOrder => setting("Review order", "Rules that order files in a review.", "Ordering", ""),
        SettingId::DependencyNetworkMode => setting("Advisory lookups", "Offline never contacts advisory sources; online queries them.", "Scanning", ""),
        SettingId::EnabledEcosystems => setting("Ecosystems", "Package ecosystems to scan.", "Scanning", ""),
        SettingId::SyncCadenceHours => setting("Sync cadence", "Hours between advisory syncs.", "Advisory data", ""),
        SettingId::CorpusBudgetBytes => setting("Corpus budget", "Disk budget of the advisory corpus.", "Advisory data", ""),
        SettingId::DefaultIntegration => setting("Default integration", "Operation used to integrate a branch.", "Branch integration", ""),
        SettingId::ShowIntegrationChoiceMenu => setting("Show choice menu", "Offer the other integration operations.", "Branch integration", ""),
        SettingId::GraphPageSize => setting("Graph page size", "Commits loaded per graph page.", "Graph", ""),
        SettingId::GraphNodeLimit => setting("Graph node limit", "Commits kept in a graph snapshot.", "Graph", ""),
        SettingId::RefreshIntervalMs => setting("Refresh interval", "Delay between status refreshes.", "Refresh", ""),
        SettingId::ReconciliationIntervalMs => setting("Reconciliation interval", "Delay between full reconciliations.", "Refresh", ""),
        SettingId::OfflineQuotaBytes => setting("Offline storage quota", "Disk budget of offline pull request snapshots.", "Offline", "disk space snapshots"),
        SettingId::ShowEngineMetrics => setting("Storage engine metrics", "Show storage engine timings in the status bar.", "Status bar", "footer telemetry queue latency"),
        SettingId::KeyboardBindings => setting("Shortcuts", "Chord bound to each shortcut id.", "Shortcuts", "hotkeys keybindings chords"),
        SettingId::ReviewerCli => setting("Reviewer CLI", "Agent CLI for review runs.", "Agent CLIs", ""),
        SettingId::FeatureCli => setting("Feature CLI", "Agent CLI for feature runs.", "Agent CLIs", ""),
        SettingId::ConflictCli => setting("Conflict CLI", "Agent CLI for conflict runs.", "Agent CLIs", ""),
        SettingId::CodexModel => setting("Codex model", "Model used by the Codex CLI.", "Models", ""),
        SettingId::ClaudeCodeModel => setting("Claude Code model", "Model used by the Claude Code CLI.", "Models", ""),
        SettingId::AntigravityModel => setting("Antigravity model", "Model used by the Antigravity CLI.", "Models", "google gemini"),
        SettingId::MaxConcurrentAgents => setting("Concurrent agents", "Agent runs executing at once.", "Limits", "parallel workers"),
        SettingId::NetworkPolicy => setting("Network policy", "Network access of agent runs in a microVM.", "Isolation", ""),
        SettingId::MicrovmScratchRoot => setting("Scratch root", "Directory on an external disk for micro VM scratch space.", "Isolation", "disk path folder directory external"),
        SettingId::CpuCount => setting("vCPUs", "Virtual CPUs per agent run.", "Resource limits", "cores processors"),
        SettingId::MemoryBytes => setting("Memory", "Memory per agent run.", "Resource limits", "ram"),
        SettingId::RuntimeSeconds => setting("Runtime limit", "Working time per agent run. Up to 30 minutes of waiting for your approval do not count.", "Resource limits", ""),
        SettingId::OutputBytes => setting("Output limit", "Output kept per agent run.", "Resource limits", ""),
        SettingId::WorktreeParentTemplate => setting("Parent directory", "Where new worktrees are created.", "Creation", "folder path directory"),
        SettingId::WorktreeBranchPrefix => setting("Branch prefix", "Prefix of new worktree branches.", "Creation", ""),
        SettingId::PruneStaleOnOpen => setting("Prune on open", "Prune stale worktrees on open.", "Maintenance", ""),
        SettingId::StructuralMerge => setting("Structural merge", "Resolve merges structurally.", "Merging", ""),
        SettingId::PullRequestsAutomaticSync => setting("Automatic sync", "Sync pull requests in the background.", "Synchronisation", ""),
        SettingId::FetchPrune => setting("Prune on fetch", "Prune deleted remote branches.", "Fetch", "delete remote branches"),
        SettingId::FetchTags => setting("Fetch tags", "Fetch tags with every fetch.", "Fetch", ""),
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
        SettingChoice::Fluid => "Fluid",
        SettingChoice::Readable => "Readable",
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
    }
}

pub fn category_description(category: SettingCategory, scope: SettingScope) -> &'static str {
    match (category, scope) {
        (SettingCategory::Git, SettingScope::Repository) => {
            "Choose how merges and fetches behave in this repository."
        }
        _ => global_category_description(category),
    }
}

fn global_category_description(category: SettingCategory) -> &'static str {
    match category {
        SettingCategory::General => "Choose how GitVane opens and restores your workspace.",
        SettingCategory::Appearance => "Adjust the colours, type and spacing of the interface.",
        SettingCategory::Git => {
            "Configure branch integration and the identity used to sign commits."
        }
        SettingCategory::PullRequests => "Choose how pull requests are synchronised and listed.",
        SettingCategory::Review => "Choose how diffs and review threads are presented.",
        SettingCategory::Dependencies => "Control dependency scans and the ecosystems they cover.",
        SettingCategory::Performance => "Adjust history loading and repository refresh intervals.",
        SettingCategory::Keyboard => "Keyboard shortcuts available throughout GitVane.",
        SettingCategory::Agents => "Choose agent CLIs, concurrency and inspect MCP availability.",
        SettingCategory::Sandboxing => "Configure the boundaries for agent execution.",
        SettingCategory::Worktrees => "Manage defaults for isolated repository worktrees.",
        SettingCategory::Notifications => {
            "Choose what GitVane tells you while its window is not in front."
        }
    }
}

pub const fn page_section_title(page: ManagedPage, scope: SettingScope) -> Option<&'static str> {
    match (page, scope) {
        (ManagedPage::EngineRemotes, SettingScope::Global) => Some("Approved remote hosts"),
        (ManagedPage::EngineRemotes, SettingScope::Repository) => Some("Repository remotes"),
        (ManagedPage::ModelProviders, _) => Some("Providers and accounts"),
        (ManagedPage::GuestImage, _) => Some("Image status"),
        (ManagedPage::About, _) => Some("This installation"),
        (
            ManagedPage::GitAccounts
            | ManagedPage::TeamSpace
            | ManagedPage::AiHelp
            | ManagedPage::UserLayers
            | ManagedPage::Companion,
            _,
        ) => None,
    }
}

pub fn page_description(page: ManagedPage) -> &'static str {
    match page {
        ManagedPage::GitAccounts => {
            "Connect or disconnect GitHub, GitLab and Forgejo accounts and the YouTrack and Jira issue trackers used for repository issues and pull requests."
        }
        ManagedPage::TeamSpace => super::SPACE_PAGE_DESCRIPTION,
        ManagedPage::ModelProviders => "Manage model providers and their connections.",
        ManagedPage::AiHelp => super::AI_HELP_PAGE_DESCRIPTION,
        ManagedPage::GuestImage => super::GUEST_IMAGE_EXPLANATION,
        ManagedPage::UserLayers => super::GUEST_LAYER_EXPLANATION,
        ManagedPage::EngineRemotes => {
            "Inspect remotes, fetch and push, and review deployment approvals."
        }
        ManagedPage::Companion => {
            "Pair a phone to follow repositories, agent runs and approvals. A freshly paired phone can only read until you allow more."
        }
        ManagedPage::About => {
            "Inspect the local cache database and the application identity reported by this installation."
        }
    }
}

pub const SIGNING_LOAD_FAILED: &str = "Commit signing settings could not be loaded";
pub const SIGNING_LOAD_GROUP: &str = "settings-signing-load";
pub const JOB_LOADING_SIGNING: &str = "Reading commit signing settings";
pub const SIGNING_EFFECTIVE_GROUP: &str = "Active repository";
pub const SIGNING_NO_REPOSITORY: &str = "Open a repository to inspect effective values.";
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

pub fn signing_description(key: SigningKey) -> &'static str {
    match key {
        SigningKey::Format => "Signature format used for commits and tags.",
        SigningKey::Key => "Key identifier or public key path used to sign.",
        SigningKey::CommitSign => "Sign every commit.",
        SigningKey::TagSign => "Sign every tag.",
        SigningKey::GpgProgram => "Program that creates OpenPGP and X.509 signatures.",
        SigningKey::SshProgram => "Program that creates SSH signatures.",
    }
}

pub fn signing_effective(key: SigningKey, effective: &SourcedSigningValue) -> String {
    let value = match &effective.value {
        Some(value) => value.as_str(),
        None => VALUE_UNSET,
    };
    let source = match &effective.level {
        Some(level) => level.as_str(),
        None => SIGNING_DEFAULT_SOURCE,
    };
    format!("{}: {value} ({source})", signing_label(key))
}

pub const SETTINGS_LIVE_EFFECT: &str = "Live effect";
pub const SETTINGS_LIVE_EFFECT_FAILED: &str = "The live effect could not be shown";
pub const EFFECT_ENABLED: &str = "Enabled";
pub const EFFECT_DISABLED: &str = "Disabled";
pub const EFFECT_SIGNING: &str = "Commit signing";
pub const EFFECT_SHORTCUTS: &str = "Available shortcuts";
pub const EFFECT_KEYBOARD: &str = "Shortcuts are listed on the Keyboard page.";
pub const EFFECT_BACKEND: &str = "Isolation in use";
pub const EFFECT_ENGINE_SCOPE: &str =
    "Fetch and push apply to this repository and its current branch.";
pub const EFFECT_ENGINE_NO_REPOSITORY: &str =
    "No repository is open, so remote operations are unavailable.";
pub const EFFECT_BRANCH_LOADING: &str = "Loading branches\u{2026}";
pub const EFFECT_SESSION_NONE: &str = "No tabs will be restored on the next launch.";
pub const EFFECT_SESSION_OFF: &str =
    "The next launch will start without reopening the saved workspace.";
pub const EFFECT_STORE_RECORDS: &str = "Cache records";
pub const EFFECT_STORE_SNAPSHOT: &str = "Counts reflect the latest read of the cache database.";
pub const EFFECT_DISK: &str = "Disk usage unavailable";
pub const EFFECT_DISK_REASON: &str = "The store reports record counts, not disk usage in bytes.";
pub const EFFECT_APPLICATION: &str = "This installation";
pub const EFFECT_ACCOUNTS: &str = "Connected accounts";
pub const EFFECT_WORKTREE_PARENT_DEFAULT: &str = "Beside the repository folder";
pub const EFFECT_WORKTREE_PREFIX_NONE: &str = "None, new branches keep the name you give them";
pub const SETTINGS_SESSION_READ_FAILED: &str = "Could not read the saved session for Settings";
pub const SETTINGS_SESSION_READ_GROUP: &str = "settings-session-read";

pub fn effect_session_tabs(session: SavedSession) -> String {
    match session {
        SavedSession::Absent | SavedSession::Tabs(0) => EFFECT_SESSION_NONE.to_owned(),
        SavedSession::Tabs(count) => {
            format!("{} will be restored on the next launch.", super::plural(count, "tab", "tabs"))
        }
    }
}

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
    format!(
        "{} - {} · default {}",
        number_value(bounds.unit, bounds.min),
        number_value(bounds.unit, bounds.max),
        number_value(bounds.unit, bounds.default)
    )
}

pub fn effect_accounts(count: usize) -> String {
    super::plural(count, "account", "accounts")
}

const EFFECT_CHOICES: [(SettingChoice, &str); 6] = [
    (SettingChoice::Comfortable, "Rows, lists and panels use the standard spacing."),
    (SettingChoice::Compact, "Rows, lists and panels are tighter, so more fit on screen."),
    (SettingChoice::Spacious, "Rows, lists and panels have extra room around them."),
    (SettingChoice::System, "The interface follows the operating system appearance."),
    (SettingChoice::Light, "The interface always uses the light theme."),
    (SettingChoice::Dark, "The interface always uses the dark theme."),
];

pub fn effect_choice(choice: SettingChoice) -> Option<&'static str> {
    EFFECT_CHOICES.iter().find(|(candidate, _)| *candidate == choice).map(|(_, text)| *text)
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
