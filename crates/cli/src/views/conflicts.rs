use super::{render_table, sanitize};
use crate::reply::Failure;
use crate::target::PathDisplay;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use shared_types::MergeConflict;

const LIST_TITLE: &str = "Merge conflicts";
const LIST_HEADERS: [&str; 3] = ["PATH", "KIND", "HUNKS"];
const KIND_CONTENT: &str = "content";
const KIND_BINARY: &str = "binary";
const KIND_DELETED_BY_BOTH: &str = "deleted-by-both";
const KIND_DELETED_BY_US: &str = "deleted-by-us";
const KIND_DELETED_BY_THEM: &str = "deleted-by-them";
const KIND_ADDED_BY_BOTH: &str = "added-by-both";
const KIND_UNMARKED: &str = "unmarked";
const NUL: u8 = 0;
const EMPTY: &str = "Merge conflicts\nNo conflicts.\n";
const STRUCTURAL_TITLE: &str = "Structurally resolved";
const RESOLVED: &str = "Resolved";
const HUNK: &str = "Hunk";
const OURS: &str = "ours";
const BASE: &str = "base";
const THEIRS: &str = "theirs";
const BASE64: &str = "base64";
const EMPTY_SIDE: &str = "(empty)";

pub fn kind(conflict: &MergeConflict) -> &'static str {
    if !conflict.hunks.is_empty() {
        return KIND_CONTENT;
    }
    let (Some(ours), Some(theirs)) = (&conflict.ours, &conflict.theirs) else {
        return match (&conflict.ours, &conflict.theirs) {
            (None, None) => KIND_DELETED_BY_BOTH,
            (None, Some(_)) => KIND_DELETED_BY_US,
            _ => KIND_DELETED_BY_THEM,
        };
    };
    let binary = |content: &[u8]| content.contains(&NUL) || std::str::from_utf8(content).is_err();
    if binary(&ours.content) || binary(&theirs.content) {
        KIND_BINARY
    } else if conflict.ancestor.is_none() {
        KIND_ADDED_BY_BOTH
    } else {
        KIND_UNMARKED
    }
}

pub fn list(
    conflicts: &[MergeConflict],
    structurally_resolved_paths: &[String],
    paths: &PathDisplay,
) -> Result<String, Failure> {
    if conflicts.is_empty() {
        let mut output = EMPTY.to_owned();
        render_structural_paths(&mut output, structurally_resolved_paths, paths)?;
        return Ok(output);
    }
    let entries = conflicts
        .iter()
        .map(|conflict| Ok((sanitize(&paths.path(&conflict.path)?), conflict)))
        .collect::<Result<Vec<_>, Failure>>()?;
    let rows = entries
        .iter()
        .map(|(path, conflict)| {
            [path.clone(), kind(conflict).to_owned(), conflict.hunks.len().to_string()]
        })
        .collect();
    let mut output = render_table(LIST_TITLE, LIST_HEADERS, rows);
    for (path, conflict) in entries {
        for (index, hunk) in conflict.hunks.iter().enumerate() {
            output.push_str(&format!(
                "\n{HUNK} {} ({path}) lines {}-{} {OURS}={} {THEIRS}={}\n",
                index + 1,
                hunk.marker_start_line,
                hunk.marker_end_line,
                sanitize(&hunk.ours_label),
                sanitize(&hunk.theirs_label)
            ));
            render_side(&mut output, OURS, &hunk.ours);
            if let Some(ancestor) = &hunk.ancestor {
                render_side(&mut output, BASE, ancestor);
            }
            render_side(&mut output, THEIRS, &hunk.theirs);
        }
    }
    render_structural_paths(&mut output, structurally_resolved_paths, paths)?;
    Ok(output)
}

fn render_structural_paths(
    output: &mut String,
    structurally_resolved_paths: &[String],
    paths: &PathDisplay,
) -> Result<(), Failure> {
    if !structurally_resolved_paths.is_empty() {
        output.push_str(&format!("\n{STRUCTURAL_TITLE}\n"));
        for path in structurally_resolved_paths {
            output.push_str(&format!("{}\n", sanitize(&paths.path(path)?)));
        }
    }
    Ok(())
}

fn render_side(output: &mut String, label: &str, content: &[u8]) {
    match std::str::from_utf8(content) {
        Ok(text) => {
            output.push_str(&format!("  {label}:\n"));
            if text.is_empty() {
                output.push_str(&format!("    {EMPTY_SIDE}\n"));
            } else {
                for line in text.split_terminator('\n') {
                    output.push_str(&format!("    {}\n", sanitize(line)));
                }
            }
        }
        Err(_) => output.push_str(&format!("  {label} ({BASE64}): {}\n", STANDARD.encode(content))),
    }
}

pub fn resolve(path: &str) -> String {
    format!("{RESOLVED} {}\n", sanitize(path))
}
