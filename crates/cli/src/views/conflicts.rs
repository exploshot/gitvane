use super::{render_table, sanitize};
use crate::reply::Failure;
use crate::target::PathDisplay;
use shared_types::MergeConflict;

const LIST_TITLE: &str = "Merge conflicts";
const LIST_HEADERS: [&str; 2] = ["PATH", "HUNKS"];
const EMPTY: &str = "Merge conflicts\nNo conflicts.\n";
const RESOLVED: &str = "Resolved";

pub fn list(conflicts: &[MergeConflict], paths: &PathDisplay) -> Result<String, Failure> {
    if conflicts.is_empty() {
        return Ok(EMPTY.to_owned());
    }
    let rows = conflicts
        .iter()
        .map(|conflict| {
            Ok([sanitize(&paths.path(&conflict.path)?), conflict.hunks.len().to_string()])
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    Ok(render_table(LIST_TITLE, LIST_HEADERS, rows))
}

pub fn resolve(path: &str) -> String {
    format!("{RESOLVED} {}\n", sanitize(path))
}
