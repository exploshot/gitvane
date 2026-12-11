pub const NO_REPOSITORY: &str = "No repository open";
pub const ENCODING: &str = "UTF-8";
pub const SHORTCUTS_LABEL: &str = "Shortcuts";
pub const AHEAD_PREFIX: &str = "↑";
pub const BEHIND_PREFIX: &str = "↓";
pub const REMOTE_SEPARATOR: &str = "·";
pub const CLEAN_TREE: &str = "clean";

pub fn change_count(count: usize) -> String {
    match count {
        1 => "1 change".to_owned(),
        _ => format!("{count} changes"),
    }
}

pub fn footer_remote_repository(name: &str, location: &str) -> String {
    format!("{name} {REMOTE_SEPARATOR} {location}")
}
