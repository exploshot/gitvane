use super::WORKING_TITLE;

use crate::symbols::DOT_SEPARATOR;

pub const WORKTREE_PATH_LIST_SEPARATOR: &str = "\n";

pub fn composer_unfinished_line(operation: &str, takes_message: bool) -> String {
    match takes_message {
        true => super::composer_unfinished_message(operation),
        false => super::composer_unfinished_keeps(operation),
    }
}

pub fn composer_commit_label(count: usize) -> String {
    super::composer_commit_files(count)
}

pub fn discard_lines_selected(count: usize) -> String {
    super::discard_selected_lines(count)
}

pub fn filter_count(matched: usize, total: usize) -> String {
    format!("{matched} / {total}")
}

pub fn group_count(label: &str, count: usize) -> String {
    format!("{label} ({count})")
}

pub fn worktree_title(name: &str) -> String {
    format!("{WORKING_TITLE}{DOT_SEPARATOR}{name}")
}
