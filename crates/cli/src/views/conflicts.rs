use super::{render_table, sanitize, short_sha};
use crate::reply::Failure;
use crate::target::PathDisplay;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use shared_types::{ConflictBlob, ConflictSidesOnly, MergeConflict};

const LIST_TITLE: &str = "Merge conflicts";
const LIST_HEADERS: [&str; 2] = ["PATH", "HUNKS"];
const EMPTY: &str = "Merge conflicts\nNo conflicts.\n";
const STRUCTURAL_TITLE: &str = "Structurally resolved";
const RESOLVED: &str = "Resolved";
const HUNK: &str = "Hunk";
const OURS: &str = "ours";
const BASE: &str = "base";
const THEIRS: &str = "theirs";
const BASE64: &str = "base64";
const EMPTY_SIDE: &str = "(empty)";

pub fn location(paths: &Result<Vec<String>, Failure>) -> String {
    match paths {
        Ok(paths) => format!(
            "conflicts{}; run `gv conflicts list` to see them all\n",
            shared_errors::render_conflict_location(paths)
        ),
        Err(failure) => {
            format!("run `gv conflicts list` to see the conflicts; {}\n", unread(failure))
        }
    }
}

pub fn unread(failure: &Failure) -> String {
    format!("the conflicted paths could not be read: {}", failure.message())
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
    let rows =
        entries.iter().map(|(path, conflict)| [path.clone(), hunks_cell(conflict)]).collect();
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

fn hunks_cell(conflict: &MergeConflict) -> String {
    let side = |blob: &Option<ConflictBlob>| match blob {
        Some(blob) => short_sha(&blob.oid),
        None => EMPTY_SIDE.to_owned(),
    };
    match &conflict.sides_only {
        None => conflict.hunks.len().to_string(),
        Some(ConflictSidesOnly::Large { bytes }) => {
            format!("large file, {bytes} bytes: --ours or --theirs")
        }
        Some(ConflictSidesOnly::Submodule) => {
            format!(
                "submodule: {OURS}={} {THEIRS}={}",
                side(&conflict.ours),
                side(&conflict.theirs)
            )
        }
        Some(ConflictSidesOnly::Unreadable { reason }) => {
            format!("unreadable: {}", sanitize(reason))
        }
        Some(ConflictSidesOnly::StoredForm { driver }) => {
            format!("shown as stored by filter {}: --ours or --theirs", sanitize(driver))
        }
    }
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
