pub const NO_REPOSITORY: &str = "No repository open";
pub const ENCODING: &str = "UTF-8";
pub const MESSAGES_TRIGGER: &str = "Messages";
pub const SHORTCUTS_LABEL: &str = "Shortcuts";
pub const SHORTCUTS_CHORD: &str = if cfg!(target_os = "macos") { "⌘/" } else { "Ctrl+/" };
pub const AHEAD_PREFIX: &str = "↑";
pub const BEHIND_PREFIX: &str = "↓";
pub const CLEAN_TREE: &str = "clean";

pub fn change_count(count: usize) -> String {
    match count {
        1 => "1 change".to_owned(),
        _ => format!("{count} changes"),
    }
}
