use super::{render_table, sanitize};
use crate::reply::Failure;
use crate::target::PathDisplay;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};

const TITLE: &str = "Changes";
const HEADERS: [&str; 3] = ["INDEX", "WORKTREE", "PATH"];
const ON_BRANCH: &str = "On branch";
const DETACHED: &str = "HEAD detached at";
const UNBORN: &str = "No commits yet";
const CLEAN: &str = "Working tree clean.\n";
const RENAME_ARROW: &str = " -> ";

pub fn render(status: &RepositoryStatus, paths: &PathDisplay) -> Result<String, Failure> {
    let mut output = format!("{}\n", head(status));
    if status.entries.is_empty() {
        output.push_str(CLEAN);
        return Ok(output);
    }
    let rows =
        status.entries.iter().map(|entry| row(entry, paths)).collect::<Result<Vec<_>, _>>()?;
    output.push_str(&render_table(TITLE, HEADERS, rows));
    Ok(output)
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

fn row(entry: &StatusEntry, paths: &PathDisplay) -> Result<[String; 3], Failure> {
    let path = match &entry.orig_path {
        Some(original) => format!(
            "{}{RENAME_ARROW}{}",
            sanitize(&paths.path(original)?),
            sanitize(&paths.path(&entry.path)?)
        ),
        None => sanitize(&paths.path(&entry.path)?),
    };
    Ok([letter(entry.index_status).to_owned(), letter(entry.worktree_status).to_owned(), path])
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
