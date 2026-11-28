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
const STAT_BAR_LIMIT: usize = 70;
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

pub fn names(files: &[DiffFileSummary], with_status: bool) -> String {
    let mut output = String::new();
    for file in files {
        if with_status {
            output.push_str(status_letter(file.status));
            output.push('\t');
            if matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied)
                && let Some(old) = &file.old_path
            {
                output.push_str(&sanitize(old));
                output.push('\t');
            }
        }
        output.push_str(&path_label(&file.old_path, &file.new_path));
        output.push('\n');
    }
    output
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
        (_, Some(new)) => sanitize(new),
        (Some(old), None) => sanitize(old),
        (None, None) => UNKNOWN_PATH.to_owned(),
    }
}

pub fn stats(entries: &[DiffFileStats]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let ready: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            DiffFileStats::Ready { path, additions, deletions, binary, old_bytes, new_bytes } => {
                Some((sanitize(path), *additions, *deletions, *binary, *old_bytes, *new_bytes))
            }
            DiffFileStats::Unavailable { .. } | DiffFileStats::Truncated { .. } => None,
        })
        .collect();
    let path_width = ready.iter().fold(0, |width, (path, ..)| width.max(path.len()));
    let count_width = ready.iter().fold(1, |width, (_, added, deleted, ..)| {
        width.max((u64::from(*added) + u64::from(*deleted)).to_string().len())
    });
    let mut output = String::new();
    let mut insertions = 0u64;
    let mut deletions = 0u64;
    for (path, added, deleted, binary, old_bytes, new_bytes) in &ready {
        insertions += u64::from(*added);
        deletions += u64::from(*deleted);
        if *binary {
            output
                .push_str(&format!(" {path:path_width$} | Bin {old_bytes} -> {new_bytes} bytes\n"));
            continue;
        }
        let changes = u64::from(*added) + u64::from(*deleted);
        let total = changes as usize;
        let plus = if total > STAT_BAR_LIMIT {
            (*added as usize * STAT_BAR_LIMIT) / total
        } else {
            *added as usize
        };
        let minus = if total > STAT_BAR_LIMIT { STAT_BAR_LIMIT - plus } else { *deleted as usize };
        let bars = format!("{}{}", "+".repeat(plus), "-".repeat(minus));
        output.push_str(&format!(" {path:path_width$} | {changes:>count_width$} {bars}\n"));
    }
    let files = ready.len();
    output.push_str(&format!(" {files} file{} changed", if files == 1 { "" } else { "s" }));
    if insertions > 0 || deletions == 0 {
        output.push_str(&format!(
            ", {insertions} insertion{}(+)",
            if insertions == 1 { "" } else { "s" }
        ));
    }
    if deletions > 0 || insertions == 0 {
        output.push_str(&format!(
            ", {deletions} deletion{}(-)",
            if deletions == 1 { "" } else { "s" }
        ));
    }
    output.push('\n');
    for entry in entries {
        match entry {
            DiffFileStats::Unavailable { path, reason } => {
                output.push_str(&format!(" {} | ? {}\n", sanitize(path), sanitize(reason)));
            }
            DiffFileStats::Truncated { shown, total } => {
                output.push_str(&format!(" Showing {shown} of {total} changed files\n"));
            }
            DiffFileStats::Ready { .. } => {}
        }
    }
    output
}
