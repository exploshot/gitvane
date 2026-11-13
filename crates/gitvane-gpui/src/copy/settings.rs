use shared_types::SourcedSigningValue;
use shared_types::settings_schema::{SettingCategory, SettingScope};
use workspace_runtime::signing_rows::SigningKey;

pub const SETTINGS_TITLE: &str = "Settings";
pub const SETTINGS_SEARCH_PLACEHOLDER: &str = "Search settings";
pub const SETTINGS_SCOPE_GLOBAL: &str = "Global";
pub const SETTINGS_SCOPE_REPOSITORY: &str = "Repository";
pub const SETTINGS_CLOSE: &str = "Close";
pub const SETTINGS_OPEN_AS_FILE: &str = "Open as file";
pub const SETTINGS_RESET: &str = "Reset to inherited";
pub const SETTINGS_OVERRIDDEN: &str = "Overridden";
pub const SETTINGS_INHERITED: &str = "Inherited";
pub const SETTINGS_NOT_SET: &str = "Not set";
pub const SETTINGS_ENABLE: &str = "Enable";
pub const SETTINGS_SHORTCUT_RECORD: &str = "Record";
pub const SETTINGS_SHORTCUT_RECORDING: &str = "Press a chord";
pub const SETTINGS_SHORTCUT_DEFAULT: &str = "Default";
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
pub const SETTINGS_RULE_REMOVE: &str = "Remove";
pub const SETTINGS_RULE_PLACEHOLDER: &str = "Add: kind source => derived";
pub const SETTINGS_RULE_REJECTED: &str = "The rule was not added";
pub const SETTINGS_RULE_ARROW: &str = "=>";
pub const SETTINGS_RULE_NONE: &str = "No rules";
pub const SETTINGS_NUMBER_REJECTED: &str = "The value was not applied";

pub fn number_rejection(reason: &str, text: &str, range: &str) -> String {
    format!("{reason}: {text} ({range})")
}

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
pub const STEPPER_DECREASE: &str = "-";
pub const STEPPER_INCREASE: &str = "+";
pub const SETTINGS_FILE_MISSING: &str = "The settings file does not exist yet";
pub const SETTINGS_FILE_SUBJECT: &str = "settings file";
pub const SETTINGS_BINDINGS_SUBJECT: &str = "keyboard bindings";
pub const SETTINGS_LOAD_GROUP: &str = "settings-load";
pub const SETTINGS_TARGET_GROUP: &str = "settings-target";
pub const SETTINGS_GROUP: &str = "settings";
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

pub const SIGNING_LOAD_FAILED: &str = "Commit signing settings could not be loaded";
pub const SIGNING_LOAD_GROUP: &str = "settings-signing-load";
pub const JOB_LOADING_SIGNING: &str = "Reading commit signing settings";
pub const SIGNING_EFFECTIVE: &str = "In this repository";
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

pub fn signing_effective(effective: &SourcedSigningValue) -> String {
    let value = match &effective.value {
        Some(value) => value.as_str(),
        None => SETTINGS_NOT_SET,
    };
    let source = match &effective.level {
        Some(level) => level.as_str(),
        None => SIGNING_DEFAULT_SOURCE,
    };
    format!("{SIGNING_EFFECTIVE}: {value} ({source})")
}

pub const SETTINGS_LIVE_EFFECT: &str = "Live effect";
pub const SETTINGS_LIVE_EFFECT_FAILED: &str = "The live effect could not be shown";
pub const EFFECT_ENABLED: &str = "Enabled";
pub const EFFECT_DISABLED: &str = "Disabled";
pub const EFFECT_SIGNING: &str = "Commit signing";
pub const EFFECT_SHORTCUTS: &str = "Available shortcuts";
pub const EFFECT_KEYBOARD: &str = "Shortcuts can be changed in Settings.";
pub const EFFECT_BACKEND: &str = "Isolation in use";
pub const EFFECT_NETWORK: &str = "Network";
pub const EFFECT_NETWORK_OFF: &str = "Off";
pub const EFFECT_ENGINE_SCOPE: &str = "Applies to this repository.";
pub const EFFECT_ENGINE_NO_REPOSITORY: &str = "No repository is open.";
const EFFECT_LINE_SEPARATOR: &str = ": ";

pub fn effect_line(label: &str, value: &str) -> String {
    format!("{label}{EFFECT_LINE_SEPARATOR}{value}")
}
pub const APPEARANCE_PREVIEW_TITLE: &str = "Preview";
pub const APPEARANCE_PREVIEW_TEXT: &str =
    "The quick brown fox jumps over the lazy dog. Changes show here before they are saved.";
pub const APPEARANCE_PREVIEW_ACTION: &str = "Primary action";

pub fn overridden_settings(count: usize) -> String {
    match count {
        1 => "1 overridden setting".to_owned(),
        _ => format!("{count} overridden settings"),
    }
}
