use shared_types::settings_schema::{NumberUnit, SettingCategory, SettingGroup, SettingScope};
use shared_types::{Ecosystem, SourcedSigningValue};
use workspace_runtime::settings_document::NumberBounds;
use workspace_runtime::signing_rows::SigningKey;

use super::VALUE_UNSET;
use crate::model::{ManagedPage, SavedSession};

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
pub const SETTINGS_TEXT_PLACEHOLDER: &str = "Empty";
pub const SETTINGS_NO_MATCHES: &str = "No settings match your search.";
pub const SETTINGS_NO_REPOSITORY: &str = "Open a repository to edit its settings.";
pub const SETTINGS_UNAVAILABLE: &str = "Settings are unavailable";
pub const SETTINGS_NOT_ATTACHED: &str = "The settings view is not attached to the shell";
pub const SETTINGS_REPOSITORY_UNAVAILABLE: &str = "Repository settings are unavailable";
pub const SETTINGS_INVALID: &str = "A settings file is invalid";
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
pub const SIGNING_LOAD_FAILED: &str = "Commit signing settings could not be loaded";
pub const SIGNING_LOAD_GROUP: &str = "settings-signing-load";
pub const JOB_LOADING_SIGNING: &str = "Reading commit signing settings";
pub const SIGNING_EFFECTIVE_GROUP: &str = "Active repository";
pub const SIGNING_NO_REPOSITORY: &str = "Open a repository to inspect effective values.";
pub const SIGNING_DEFAULT_SOURCE: &str = "default";
pub const SETTINGS_LIVE_EFFECT: &str = "Live effect";
pub const SETTINGS_LIVE_EFFECT_FAILED: &str = "The live effect could not be shown";
pub const EFFECT_ENABLED: &str = "Enabled";
pub const EFFECT_DISABLED: &str = "Disabled";
pub const EFFECT_SIGNING: &str = "Commit signing";
pub const EFFECT_SHORTCUTS: &str = "Available shortcuts";
pub const EFFECT_KEYBOARD: &str = "Shortcuts are listed on the Keyboard page.";
pub const EFFECT_BACKEND: &str = "Isolation in use";
pub const EFFECT_NETWORK: &str = "Network";
pub const EFFECT_NETWORK_OFF: &str = "Off";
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
const EFFECT_LINE_SEPARATOR: &str = ": ";
const PLURAL_SUFFIX: char = 's';
const SINGULAR_COUNT: u64 = 1;
pub const APPEARANCE_PREVIEW_TITLE: &str = "Preview";
pub const APPEARANCE_PREVIEW_TEXT: &str =
    "The quick brown fox jumps over the lazy dog. Changes show here before they are saved.";
pub const APPEARANCE_PREVIEW_ACTION: &str = "Primary action";

const SETTING_TEXTS: &[SettingText] = &[
    SettingText {
        key: "general.restoreSessionOnLaunch",
        label: "Restore session",
        description: "Reopen the previous tabs on launch.",
        options: &[],
    },
    SettingText {
        key: "appearance.density",
        label: "Row density",
        description: "Compact shows more rows, spacious is easier to hit.",
        options: &[("compact", "Compact"), ("comfortable", "Standard"), ("spacious", "Spacious")],
    },
    SettingText {
        key: "appearance.theme",
        label: "Theme",
        description: "Light, dark or follow the system.",
        options: &[("system", "System"), ("light", "Light"), ("dark", "Dark")],
    },
    SettingText {
        key: "appearance.accent",
        label: "Accent",
        description: "Accent colour of the interface.",
        options: &[
            ("violet", "Violet"),
            ("blue", "Blue"),
            ("teal", "Teal"),
            ("rose", "Rose"),
            ("amber", "Amber"),
        ],
    },
    SettingText {
        key: "appearance.fontSizePx",
        label: "Font size",
        description: "Base interface font size.",
        options: &[],
    },
    SettingText {
        key: "appearance.scalePercent",
        label: "Interface scale",
        description: "Zoom of the whole interface.",
        options: &[],
    },
    SettingText {
        key: "appearance.contentWidth",
        label: "Content width",
        description: "Fluid or readable page width.",
        options: &[("fluid", "Fluid"), ("readable", "Readable")],
    },
    SettingText {
        key: "appearance.graphHoverLineage",
        label: "Graph hover highlight",
        description: "Which commits stay bright while hovering a commit in the graph.",
        options: &[
            ("ancestors", "Ancestors only"),
            ("descendants", "Descendants only"),
            ("both", "Ancestors and descendants"),
        ],
    },
    SettingText {
        key: "diffLayout",
        label: "Diff layout",
        description: "Unified or split diff.",
        options: &[("unified", "Unified"), ("split", "Split")],
    },
    SettingText {
        key: "reviewOrder",
        label: "Review order",
        description: "Rules that order files in a review.",
        options: &[],
    },
    SettingText {
        key: "dependencyInsights.offlineOnly",
        label: "Offline only",
        description: "Never contact advisory sources.",
        options: &[],
    },
    SettingText {
        key: "dependencyInsights.enabledEcosystems",
        label: "Ecosystems",
        description: "Package ecosystems to scan.",
        options: &[],
    },
    SettingText {
        key: "dependencyInsights.onlineScanEnabled",
        label: "Online scan",
        description: "Query advisory sources online.",
        options: &[],
    },
    SettingText {
        key: "dependencyInsights.syncCadenceHours",
        label: "Sync cadence",
        description: "Hours between advisory syncs.",
        options: &[],
    },
    SettingText {
        key: "dependencyInsights.corpusBudgetBytes",
        label: "Corpus budget",
        description: "Disk budget of the advisory corpus.",
        options: &[],
    },
    SettingText {
        key: "branchIntegration.defaultOperation",
        label: "Default integration",
        description: "Operation used to integrate a branch.",
        options: &[
            ("fastForwardOrMerge", "Fast-forward or merge"),
            ("merge", "Merge commit"),
            ("rebase", "Rebase"),
        ],
    },
    SettingText {
        key: "branchIntegration.showChoiceMenu",
        label: "Show choice menu",
        description: "Offer the other integration operations.",
        options: &[],
    },
    SettingText {
        key: "performance.graphPageSize",
        label: "Graph page size",
        description: "Commits loaded per graph page.",
        options: &[],
    },
    SettingText {
        key: "performance.graphNodeLimit",
        label: "Graph node limit",
        description: "Commits kept in a graph snapshot.",
        options: &[],
    },
    SettingText {
        key: "performance.refreshIntervalMs",
        label: "Refresh interval",
        description: "Delay between status refreshes.",
        options: &[],
    },
    SettingText {
        key: "performance.reconciliationIntervalMs",
        label: "Reconciliation interval",
        description: "Delay between full reconciliations.",
        options: &[],
    },
    SettingText {
        key: "keyboard.bindings",
        label: "Shortcuts",
        description: "Chord bound to each shortcut id.",
        options: &[],
    },
    SettingText {
        key: "agents.reviewerCli",
        label: "Reviewer CLI",
        description: "Agent CLI for review runs.",
        options: &[("codex", "Codex"), ("claudeCode", "Claude Code")],
    },
    SettingText {
        key: "agents.featureCli",
        label: "Feature CLI",
        description: "Agent CLI for feature runs.",
        options: &[("codex", "Codex"), ("claudeCode", "Claude Code")],
    },
    SettingText {
        key: "agents.conflictCli",
        label: "Conflict CLI",
        description: "Agent CLI for conflict runs.",
        options: &[("codex", "Codex"), ("claudeCode", "Claude Code")],
    },
    SettingText {
        key: "agents.codexModel",
        label: "Codex model",
        description: "Model used by the Codex CLI.",
        options: &[],
    },
    SettingText {
        key: "agents.claudeCodeModel",
        label: "Claude Code model",
        description: "Model used by the Claude Code CLI.",
        options: &[],
    },
    SettingText {
        key: "agents.maxConcurrentAgents",
        label: "Concurrent agents",
        description: "Agent runs executing at once.",
        options: &[],
    },
    SettingText {
        key: "sandboxing.isolationBackend",
        label: "Isolation backend",
        description: "Sandbox that isolates agent runs.",
        options: &[("microVm", "Micro VM")],
    },
    SettingText {
        key: "sandboxing.networkPolicy",
        label: "Network policy",
        description: "Network access of agent runs.",
        options: &[("off", "Off"), ("allowlist", "Allowlist")],
    },
    SettingText {
        key: "sandboxing.microvmScratchRoot",
        label: "Scratch root",
        description: "Directory on an external disk for micro VM scratch space.",
        options: &[],
    },
    SettingText {
        key: "sandboxing.cpuCount",
        label: "vCPUs",
        description: "Virtual CPUs per agent run.",
        options: &[],
    },
    SettingText {
        key: "sandboxing.memoryBytes",
        label: "Memory",
        description: "Memory per agent run.",
        options: &[],
    },
    SettingText {
        key: "sandboxing.runtimeSeconds",
        label: "Runtime limit",
        description: "Wall-clock limit per agent run.",
        options: &[],
    },
    SettingText {
        key: "sandboxing.outputBytes",
        label: "Output limit",
        description: "Output kept per agent run.",
        options: &[],
    },
    SettingText {
        key: "worktrees.defaultParentTemplate",
        label: "Parent directory",
        description: "Where new worktrees are created.",
        options: &[],
    },
    SettingText {
        key: "worktrees.branchPrefix",
        label: "Branch prefix",
        description: "Prefix of new worktree branches.",
        options: &[],
    },
    SettingText {
        key: "worktrees.pruneStaleOnOpen",
        label: "Prune on open",
        description: "Prune stale worktrees on open.",
        options: &[],
    },
    SettingText {
        key: "structuralMergeEnabled",
        label: "Structural merge",
        description: "Resolve merges structurally.",
        options: &[],
    },
    SettingText {
        key: "osSandboxAgentsEnabled",
        label: "OS sandbox",
        description: "Run agents in an OS sandbox.",
        options: &[],
    },
    SettingText {
        key: "pullRequests.automaticSync",
        label: "Automatic sync",
        description: "Sync pull requests in the background.",
        options: &[],
    },
    SettingText {
        key: "git.fetch.prune",
        label: "Prune on fetch",
        description: "Prune deleted remote branches.",
        options: &[],
    },
    SettingText {
        key: "git.fetch.tags",
        label: "Fetch tags",
        description: "Fetch tags with every fetch.",
        options: &[],
    },
];

struct SettingText {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    options: &'static [(&'static str, &'static str)],
}

fn setting_text(key: &str) -> Option<&'static SettingText> {
    SETTING_TEXTS.iter().find(|text| text.key == key)
}

pub fn setting_label(key: &str) -> Option<&'static str> {
    setting_text(key).map(|text| text.label)
}

pub fn setting_description(key: &str) -> Option<&'static str> {
    setting_text(key).map(|text| text.description)
}

pub fn setting_option_label(key: &str, value: &str) -> Option<&'static str> {
    setting_text(key)?.options.iter().find(|(option, _)| *option == value).map(|(_, label)| *label)
}

pub fn number_rejection(reason: &str, text: &str) -> String {
    format!("{reason}: {text}")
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
    }
}

pub const fn page_section_title(page: ManagedPage, scope: SettingScope) -> Option<&'static str> {
    match (page, scope) {
        (ManagedPage::EngineRemotes, SettingScope::Global) => Some("Approved remote hosts"),
        (ManagedPage::EngineRemotes, SettingScope::Repository) => Some("Repository remotes"),
        (ManagedPage::ModelProviders, _) => Some("Providers and accounts"),
        (ManagedPage::GuestImage, _) => Some("Image status"),
        (ManagedPage::About, _) => Some("This installation"),
        (ManagedPage::GitAccounts, _) | (ManagedPage::UserLayers, _) => None,
    }
}

pub fn page_description(page: ManagedPage) -> &'static str {
    match page {
        ManagedPage::GitAccounts => {
            "Connect or disconnect GitHub and GitLab accounts and the YouTrack and Jira issue trackers used for repository issues and pull requests."
        }
        ManagedPage::ModelProviders => "Manage model providers and their connections.",
        ManagedPage::GuestImage => "Inspect the guest image that agent microVMs boot from.",
        ManagedPage::UserLayers => "Manage the user layers added to the guest image.",
        ManagedPage::EngineRemotes => {
            "Inspect remotes, fetch and push, and review deployment approvals."
        }
        ManagedPage::About => {
            "Inspect the local cache database and the application identity reported by this installation."
        }
    }
}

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

pub fn effect_session_tabs(session: SavedSession) -> String {
    match session {
        SavedSession::Absent | SavedSession::Tabs(0) => EFFECT_SESSION_NONE.to_owned(),
        SavedSession::Tabs(count) => {
            format!("{} will be restored on the next launch.", super::plural(count, "tab", "tabs"))
        }
    }
}

pub fn number_value(unit: NumberUnit, value: u64) -> String {
    let singular = match unit {
        NumberUnit::Count(label) if value == SINGULAR_COUNT => label.strip_suffix(PLURAL_SUFFIX),
        _ => None,
    };
    match singular {
        Some(singular) => format!("{value} {singular}"),
        None => unit.format(value),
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

pub fn effect_density(value: &str) -> Option<&'static str> {
    match value {
        "comfortable" => Some("Rows, lists and panels use the standard spacing."),
        "compact" => Some("Rows, lists and panels are tighter, so more fit on screen."),
        "spacious" => Some("Rows, lists and panels have extra room around them."),
        _ => None,
    }
}

pub fn effect_theme(value: &str) -> Option<&'static str> {
    match value {
        "system" => Some("The interface follows the operating system appearance."),
        "light" => Some("The interface always uses the light theme."),
        "dark" => Some("The interface always uses the dark theme."),
        _ => None,
    }
}

pub fn effect_line(label: &str, value: &str) -> String {
    format!("{label}{EFFECT_LINE_SEPARATOR}{value}")
}

pub fn overridden_settings(count: usize) -> String {
    match count {
        1 => "1 overridden setting".to_owned(),
        _ => format!("{count} overridden settings"),
    }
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
