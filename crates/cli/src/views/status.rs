use super::{render_table, sanitize};
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};

const TITLE: &str = "Changes";
const HEADERS: [&str; 3] = ["INDEX", "WORKTREE", "PATH"];
const ON_BRANCH: &str = "On branch";
const DETACHED: &str = "HEAD detached at";
const UNBORN: &str = "No commits yet";
const CLEAN: &str = "Working tree clean.\n";
const RENAME_ARROW: &str = " -> ";

pub fn render(status: &RepositoryStatus) -> String {
    let mut output = format!("{}\n", head(status));
    if status.entries.is_empty() {
        output.push_str(CLEAN);
        return output;
    }
    let rows = status.entries.iter().map(row).collect();
    output.push_str(&render_table(TITLE, HEADERS, rows));
    output
}

fn head(status: &RepositoryStatus) -> String {
    match (&status.head, &status.head_sha, status.detached) {
        (_, Some(sha), true) => format!("{DETACHED} {}", sanitize(sha)),
        (Some(branch), Some(sha), false) => {
            format!("{ON_BRANCH} {} ({})", sanitize(branch), sanitize(sha))
        }
        (Some(branch), None, _) => format!("{ON_BRANCH} {} ({UNBORN})", sanitize(branch)),
        (None, _, _) => UNBORN.to_owned(),
    }
}

fn row(entry: &StatusEntry) -> [String; 3] {
    let path = match &entry.orig_path {
        Some(original) => format!("{}{RENAME_ARROW}{}", sanitize(original), sanitize(&entry.path)),
        None => sanitize(&entry.path),
    };
    [letter(entry.index_status).to_owned(), letter(entry.worktree_status).to_owned(), path]
}

pub fn letter(status: WorkingTreeStatus) -> &'static str {
    match status {
        WorkingTreeStatus::Unmodified => "-",
        WorkingTreeStatus::Modified => "M",
        WorkingTreeStatus::Added => "A",
        WorkingTreeStatus::Deleted => "D",
        WorkingTreeStatus::Renamed => "R",
        WorkingTreeStatus::Copied => "C",
        WorkingTreeStatus::Untracked => "?",
        WorkingTreeStatus::Ignored => "!",
        WorkingTreeStatus::Conflicted => "U",
    }
}
