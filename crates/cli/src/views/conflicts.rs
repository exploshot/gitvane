use super::{render_table, sanitize};
use shared_types::MergeConflict;

const LIST_TITLE: &str = "Merge conflicts";
const LIST_HEADERS: [&str; 2] = ["PATH", "HUNKS"];
const EMPTY: &str = "Merge conflicts\nNo conflicts.\n";
const RESOLVED: &str = "Resolved";

pub fn list(conflicts: &[MergeConflict]) -> String {
    if conflicts.is_empty() {
        return EMPTY.to_owned();
    }
    let rows = conflicts
        .iter()
        .map(|conflict| [sanitize(&conflict.path), conflict.hunks.len().to_string()])
        .collect();
    render_table(LIST_TITLE, LIST_HEADERS, rows)
}

pub fn resolve(path: &str) -> String {
    format!("{RESOLVED} {}\n", sanitize(path))
}
