use super::{render_table, sanitize, short_sha};
use crate::copy;
use crate::reply::Failure;
use crate::target::PathDisplay;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use shared_types::{ConflictBlob, ConflictSidesOnly, MergeConflict};

const OURS: &str = "ours";
const BASE: &str = "base";
const THEIRS: &str = "theirs";
const BASE64: &str = "base64";

pub fn location(paths: &Result<Vec<String>, Failure>) -> String {
    match paths {
        Ok(paths) => format!(
            "{}\n",
            copy::conflicts_location(shared_errors::render_conflict_location(paths))
        ),
        Err(failure) => {
            format!("{}\n", copy::conflicts_location_unread(unread(failure)))
        }
    }
}

pub fn unread(failure: &Failure) -> String {
    copy::conflicts_unread(failure.message())
}

pub fn list(
    conflicts: &[MergeConflict],
    structurally_resolved_paths: &[String],
    paths: &PathDisplay,
) -> Result<String, Failure> {
    if conflicts.is_empty() {
        let mut output = format!("{}\n{}\n", copy::CONFLICTS_TITLE, copy::CONFLICTS_NONE);
        render_structural_paths(&mut output, structurally_resolved_paths, paths)?;
        return Ok(output);
    }
    let entries = conflicts
        .iter()
        .map(|conflict| Ok((sanitize(&paths.path(&conflict.path)?), conflict)))
        .collect::<Result<Vec<_>, Failure>>()?;
    let rows =
        entries.iter().map(|(path, conflict)| [path.clone(), hunks_cell(conflict)]).collect();
    let headers = [copy::CONFLICTS_HEADER_PATH.as_str(), copy::CONFLICTS_HEADER_HUNKS.as_str()];
    let mut output = render_table(&copy::CONFLICTS_TITLE, headers, rows);
    for (path, conflict) in entries {
        for (index, hunk) in conflict.hunks.iter().enumerate() {
            output.push_str(&format!(
                "\n{} {OURS}={} {THEIRS}={}\n",
                copy::conflicts_hunk_lines(
                    index + 1,
                    &path,
                    hunk.marker_start_line,
                    hunk.marker_end_line
                ),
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
        None => copy::CONFLICTS_EMPTY_SIDE.to_owned(),
    };
    match &conflict.sides_only {
        None => conflict.hunks.len().to_string(),
        Some(ConflictSidesOnly::Large { bytes }) => copy::conflicts_large(bytes),
        Some(ConflictSidesOnly::Submodule) => {
            format!(
                "submodule: {OURS}={} {THEIRS}={}",
                side(&conflict.ours),
                side(&conflict.theirs)
            )
        }
        Some(ConflictSidesOnly::Unreadable { reason }) => {
            copy::conflicts_unreadable(sanitize(reason))
        }
        Some(ConflictSidesOnly::StoredForm { driver }) => {
            copy::conflicts_stored_form(sanitize(driver))
        }
    }
}

fn render_structural_paths(
    output: &mut String,
    structurally_resolved_paths: &[String],
    paths: &PathDisplay,
) -> Result<(), Failure> {
    if !structurally_resolved_paths.is_empty() {
        output.push_str(&format!("\n{}\n", copy::CONFLICTS_STRUCTURAL_TITLE));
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
                output.push_str(&format!("    {}\n", copy::CONFLICTS_EMPTY_SIDE));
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
    format!("{}\n", copy::conflicts_resolved(sanitize(path)))
}
