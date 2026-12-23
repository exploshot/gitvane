pub const NO_REPOSITORY: &str = "No repository open";
pub const ENCODING: &str = "UTF-8";
pub const SHORTCUTS_LABEL: &str = "Shortcuts";
pub const AHEAD_PREFIX: &str = "↑";
pub const BEHIND_PREFIX: &str = "↓";
pub const REMOTE_SEPARATOR: &str = "·";
pub const CLEAN_TREE: &str = "clean";

pub fn change_count(count: usize) -> String {
    super::plural(count, "change", "changes")
}

pub fn footer_remote_repository(name: &str, location: &str) -> String {
    format!("{name} {REMOTE_SEPARATOR} {location}")
}

pub const FETCH_AGE_UNAVAILABLE: &str = "Fetch time unavailable";
pub const NOT_FETCHED_YET: &str = "Repository not fetched yet";

pub fn fetch_age(stamp: Option<i64>) -> String {
    match stamp {
        Some(stamp) => format!(
            "Repository fetched {}",
            crate::model::times::relative_long(
                crate::model::times::epoch_seconds(std::time::SystemTime::now()),
                stamp
            )
        ),
        None => NOT_FETCHED_YET.to_owned(),
    }
}
