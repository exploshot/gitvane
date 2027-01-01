use crate::symbols::{AHEAD_PREFIX, BEHIND_PREFIX};
#[cfg(target_os = "macos")]
pub const PERMISSION_DENIED: ::texts::Text = super::ROWS_PERMISSION_DENIED_MACOS;
#[cfg(not(target_os = "macos"))]
pub const PERMISSION_DENIED: ::texts::Text = super::ROWS_PERMISSION_DENIED_OTHER;
#[cfg(target_os = "macos")]
pub fn folder_denied(path: impl AsRef<std::path::Path>) -> String {
    super::rows_folder_denied_macos(super::home_relative(opened_folder(path.as_ref())))
}
#[cfg(not(target_os = "macos"))]
pub fn folder_denied(path: impl AsRef<std::path::Path>) -> String {
    super::rows_folder_denied_other(super::home_relative(opened_folder(path.as_ref())))
}
fn opened_folder(path: &std::path::Path) -> &std::path::Path {
    match path.ancestors().find(|part| part.ends_with(".git")).and_then(std::path::Path::parent) {
        Some(folder) => folder,
        None => path,
    }
}

pub fn commit_row_name(short: &str, summary: &str, author: &str) -> String {
    format!("{short} {summary}, {author}")
}

pub fn changed_files(count: usize) -> String {
    super::common_count_one_changed_file_other_changed(count)
}

pub fn conflict_files(count: usize) -> String {
    super::common_count_one_conflict_other_conflicts(count)
}

pub fn ahead_arrow(count: u32) -> String {
    format!("{}{count}", AHEAD_PREFIX)
}

pub fn behind_arrow(count: u32) -> String {
    format!("{}{count}", BEHIND_PREFIX)
}
