use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    DiffBlob, DiffFile, DiffFileStats, DiffFileStatus, DiffFileSummary, DiffLine, DiffLineOrigin,
    LfsBlobStatus,
};
use workspace_runtime::hunk_id::HunkEntry;

const DEV_NULL: &str = "/dev/null";
const OLD_PREFIX: &str = "a/";
const NEW_PREFIX: &str = "b/";
const BINARY_NOTICE: &str = "Binary files differ\n";
const CONTENT_UNCHANGED_NOTICE: &str = "Content unchanged\n";
const STAT_BAR_LIMIT: usize = 70;
const SCORE_WIDTH: usize = 3;
const UNKNOWN_PATH: &str = "(unknown)";
const LFS_SIZE_UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
const LFS_SIZE_STEP: f64 = 1024.0;
const LFS_DOWNLOAD_HINT_PREFIX: &str = "  gv lfs download ";

pub fn hunks(entries: &[HunkEntry]) -> String {
    if entries.is_empty() {
        return format!("{}\n", copy::DIFF_NONE);
    }
    let rows = entries
        .iter()
        .map(|entry| [sanitize(&entry.id), sanitize(entry.header.trim_end())])
        .collect();
    let headers = [copy::COMMON_ID_2.as_str(), copy::DIFF_HUNKS_HEADER_HEADER.as_str()];
    render_table(&copy::DIFF_HUNKS_TITLE, headers, rows)
}

pub fn patch(files: &[DiffFile], lfs_notice: bool) -> String {
    described(files, lfs_notice, &[])
}

pub fn described(files: &[DiffFile], lfs_notice: bool, details: &[Option<String>]) -> String {
    if files.is_empty() {
        return format!("{}\n", copy::DIFF_NONE);
    }
    let mut output = String::new();
    for (index, file) in files.iter().enumerate() {
        let rendered = render_file(file, lfs_notice);
        match details.get(index).and_then(Option::as_ref) {
            Some(detail) => {
                output.push_str(&rendered.replace(BINARY_NOTICE, ""));
                output.push_str(detail);
            }
            None => output.push_str(&rendered),
        }
    }
    output
}

fn lfs_size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= LFS_SIZE_STEP && unit < LFS_SIZE_UNITS.len() - 1 {
        value /= LFS_SIZE_STEP;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", LFS_SIZE_UNITS[0])
    } else {
        format!("{value:.0} {}", LFS_SIZE_UNITS[unit])
    }
}

fn lfs_blob_status(blob: &Option<DiffBlob>) -> Option<&LfsBlobStatus> {
    blob.as_ref()?.lfs.as_ref()
}

fn lfs_size_and_state(status: &LfsBlobStatus) -> (u64, &'static str) {
    match status {
        LfsBlobStatus::Found { size } => (*size, copy::DIFF_LFS_HERE.as_str()),
        LfsBlobStatus::NotDownloaded { size } => {
            (*size, copy::PREVIEW_IMAGE_NOT_DOWNLOADED.as_str())
        }
        LfsBlobStatus::Damaged { size } => (*size, copy::DIFF_LFS_DAMAGED.as_str()),
    }
}

fn matching_lfs_blob(file: &DiffFile) -> Option<&DiffBlob> {
    if lfs_blob_status(&file.new_blob).is_some() {
        file.new_blob.as_ref()
    } else if lfs_blob_status(&file.old_blob).is_some() {
        file.old_blob.as_ref()
    } else {
        None
    }
}

fn lfs_notice_line(file: &DiffFile) -> Option<String> {
    let blob = matching_lfs_blob(file)?;
    let status = blob.lfs.as_ref()?;
    let (size, state) = lfs_size_and_state(status);
    let mut line = format!("{}\n", copy::diff_lfs_file(lfs_size(size), state));
    if matches!(status, LfsBlobStatus::NotDownloaded { .. })
        && let Some(oid) = &blob.oid
    {
        line.push_str(LFS_DOWNLOAD_HINT_PREFIX);
        line.push_str(oid);
        line.push('\n');
    }
    Some(line)
}

fn render_file(file: &DiffFile, lfs_notice: bool) -> String {
    let old_name = display_path(&file.old_path, &file.new_path);
    let new_name = display_path(&file.new_path, &file.old_path);
    let mut output = format!("diff --git {OLD_PREFIX}{old_name} {NEW_PREFIX}{new_name}\n");
    if lfs_notice
        && file.binary
        && let Some(notice) = lfs_notice_line(file)
    {
        output.push_str(&notice);
        return output;
    }
    if file.content_unchanged {
        output.push_str(CONTENT_UNCHANGED_NOTICE);
        return output;
    }
    if file.binary {
        output.push_str(BINARY_NOTICE);
        return output;
    }
    if let Some(reason) = file.unread_reason() {
        output.push_str(&format!("{}\n", sanitize(reason)));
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
            if let Some(score) = file.similarity {
                output.push_str(&format!("{score:0SCORE_WIDTH$}"));
            }
            output.push('\t');
            if matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied)
                && let Some(old) = &file.old_path
            {
                output.push_str(&sanitize(old));
                output.push('\t');
            }
        }
        output.push_str(&display_path(&file.new_path, &file.old_path));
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
        DiffFileStatus::TypeChanged => "T",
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
            DiffFileStats::Unavailable { .. }
            | DiffFileStats::Truncated { .. }
            | DiffFileStats::Lfs { .. } => None,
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
    output.push_str(&format!(" {}", copy::common_count_one_file_changed_other_files(files)));
    if insertions > 0 || deletions == 0 {
        output.push_str(&format!(", {}", copy::diff_insertions(insertions)));
    }
    if deletions > 0 || insertions == 0 {
        output.push_str(&format!(", {}", copy::diff_deletions(deletions)));
    }
    output.push('\n');
    for entry in entries {
        match entry {
            DiffFileStats::Unavailable { path, reason } => {
                output.push_str(&format!(" {} | ? {}\n", sanitize(path), sanitize(reason)));
            }
            DiffFileStats::Truncated { shown, total } => {
                output.push_str(&format!(" {}\n", copy::diff_showing(shown, total)));
            }
            DiffFileStats::Lfs { path, status } => {
                output.push_str(&format!(" {} | {}\n", sanitize(path), lfs_stat_line(status)));
            }
            DiffFileStats::Ready { .. } => {}
        }
    }
    output
}

fn lfs_stat_line(status: &LfsBlobStatus) -> String {
    let (size, state) = lfs_size_and_state(status);
    format!("Git LFS, {}, {state}", lfs_size(size))
}
