use super::{render_table, sanitize};
use shared_types::{
    DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffLine, DiffLineOrigin,
};
use workspace_runtime::hunk_id::HunkEntry;

const NO_DIFFERENCES: &str = "No differences.\n";
const DEV_NULL: &str = "/dev/null";
const OLD_PREFIX: &str = "a/";
const NEW_PREFIX: &str = "b/";
const BINARY_NOTICE: &str = "Binary files differ\n";
const NAMES_TITLE: &str = "Diff";
const NAMES_HEADERS: [&str; 2] = ["STATUS", "PATH"];
const STATS_TITLE: &str = "Diff stats";
const STATS_HEADERS: [&str; 4] = ["PATH", "ADDED", "DELETED", "NOTE"];
const TEXT_NOTE: &str = "-";
const BINARY_NOTE: &str = "binary";
const UNAVAILABLE_MARKER: &str = "?";
const TRUNCATED_MARKER: &str = "(truncated)";
const UNKNOWN_PATH: &str = "(unknown)";
const HUNKS_TITLE: &str = "Hunks";
const HUNKS_HEADERS: [&str; 2] = ["ID", "HEADER"];

pub fn hunks(entries: &[HunkEntry]) -> String {
    if entries.is_empty() {
        return NO_DIFFERENCES.to_owned();
    }
    let rows = entries
        .iter()
        .map(|entry| [sanitize(&entry.id), sanitize(entry.header.trim_end())])
        .collect();
    render_table(HUNKS_TITLE, HUNKS_HEADERS, rows)
}

pub fn patch(files: &[DiffFile]) -> String {
    if files.is_empty() {
        return NO_DIFFERENCES.to_owned();
    }
    let mut output = String::new();
    for file in files {
        output.push_str(&render_file(file));
    }
    output
}

fn render_file(file: &DiffFile) -> String {
    let old_name = display_path(&file.old_path, &file.new_path);
    let new_name = display_path(&file.new_path, &file.old_path);
    let mut output = format!("diff --git {OLD_PREFIX}{old_name} {NEW_PREFIX}{new_name}\n");
    if file.binary {
        output.push_str(BINARY_NOTICE);
        return output;
    }
    let old_side = side(OLD_PREFIX, &old_name, file.status == DiffFileStatus::Added);
    let new_side = side(NEW_PREFIX, &new_name, file.status == DiffFileStatus::Deleted);
    output.push_str(&format!("--- {old_side}\n+++ {new_side}\n"));
    for hunk in &file.hunks {
        output.push_str(&sanitize(hunk.header.trim_end()));
        output.push('\n');
        for line in &hunk.lines {
            output.push_str(&render_line(line));
        }
    }
    output
}

fn display_path(primary: &Option<String>, other: &Option<String>) -> String {
    match (primary, other) {
        (Some(path), _) | (None, Some(path)) => sanitize(path),
        (None, None) => UNKNOWN_PATH.to_owned(),
    }
}

fn side(prefix: &str, name: &str, absent: bool) -> String {
    if absent {
        return DEV_NULL.to_owned();
    }
    format!("{prefix}{name}")
}

fn render_line(line: &DiffLine) -> String {
    let marker = match line.origin {
        DiffLineOrigin::Context => ' ',
        DiffLineOrigin::Addition => '+',
        DiffLineOrigin::Deletion => '-',
    };
    let content = sanitize(line.content.trim_end_matches('\n'));
    format!("{marker}{content}\n")
}

pub fn names(files: &[DiffFileSummary]) -> String {
    if files.is_empty() {
        return NO_DIFFERENCES.to_owned();
    }
    let rows = files
        .iter()
        .map(|file| {
            [status_letter(file.status).to_owned(), path_label(&file.old_path, &file.new_path)]
        })
        .collect();
    render_table(NAMES_TITLE, NAMES_HEADERS, rows)
}

fn status_letter(status: DiffFileStatus) -> &'static str {
    match status {
        DiffFileStatus::Added => "A",
        DiffFileStatus::Modified => "M",
        DiffFileStatus::Deleted => "D",
        DiffFileStatus::Renamed => "R",
        DiffFileStatus::Copied => "C",
    }
}

fn path_label(old_path: &Option<String>, new_path: &Option<String>) -> String {
    match (old_path, new_path) {
        (Some(old), Some(new)) if old != new => {
            format!("{} -> {}", sanitize(old), sanitize(new))
        }
        (_, Some(new)) => sanitize(new),
        (Some(old), None) => sanitize(old),
        (None, None) => UNKNOWN_PATH.to_owned(),
    }
}

pub fn stats(entries: &[DiffFileStats]) -> String {
    if entries.is_empty() {
        return NO_DIFFERENCES.to_owned();
    }
    let rows = entries.iter().map(stat_row).collect();
    render_table(STATS_TITLE, STATS_HEADERS, rows)
}

fn stat_row(entry: &DiffFileStats) -> [String; 4] {
    match entry {
        DiffFileStats::Ready { path, additions, deletions, binary } => {
            let note = if *binary { BINARY_NOTE } else { TEXT_NOTE };
            [sanitize(path), additions.to_string(), deletions.to_string(), note.to_owned()]
        }
        DiffFileStats::Unavailable { path, reason } => [
            sanitize(path),
            UNAVAILABLE_MARKER.to_owned(),
            UNAVAILABLE_MARKER.to_owned(),
            sanitize(reason),
        ],
        DiffFileStats::Truncated { shown, total } => [
            TRUNCATED_MARKER.to_owned(),
            UNAVAILABLE_MARKER.to_owned(),
            UNAVAILABLE_MARKER.to_owned(),
            format!("Showing {shown} of {total} changed files"),
        ],
    }
}
