pub const NO_REPOSITORY: &str = "No repository open";
pub const ENCODING: &str = "UTF-8";
pub const MESSAGES_TRIGGER: &str = "Messages";
pub const SHORTCUTS_LABEL: &str = "Shortcuts";
pub const SHORTCUTS_CHORD: &str = if cfg!(target_os = "macos") { "⌘/" } else { "Ctrl+/" };
