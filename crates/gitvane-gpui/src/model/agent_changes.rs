use std::path::PathBuf;

use shared_types::agent_run_changes::{
    AgentRunChangeSet, AgentRunChangedFile, AgentRunChangesUnavailable,
};

use super::detail::{FileEntry, FileStats, LineCounts};
use crate::copy;
use crate::messages::escape_control;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesTarget {
    Worktree { path: PathBuf, start: String },
    Commits { old: String, new: String },
}

pub fn changes_target(set: &AgentRunChangeSet, worktree: Option<PathBuf>) -> Option<ChangesTarget> {
    if set.total_files == 0 {
        return None;
    }
    match worktree {
        Some(path) => Some(ChangesTarget::Worktree { path, start: set.start_commit.clone() }),
        None => set.commits.first().map(|head| ChangesTarget::Commits {
            old: set.start_commit.clone(),
            new: head.oid.clone(),
        }),
    }
}

pub fn changed_file_entry(file: &AgentRunChangedFile) -> FileEntry {
    let path = escape_control(&file.path);
    let title = match path.rsplit_once('/') {
        Some((folder, name)) => copy::agent_changed_file(name, folder),
        None => path.clone(),
    };
    let stats = match (file.binary, file.added, file.removed) {
        (true, ..) => FileStats::Binary,
        (false, Some(additions), Some(deletions)) => {
            FileStats::Ready(LineCounts { additions, deletions })
        }
        _ => FileStats::Unavailable,
    };
    FileEntry {
        title: title.into(),
        path: path.into(),
        status: file.status.into(),
        stats,
        stats_reason: None,
    }
}

pub fn changes_unavailable_label(reason: AgentRunChangesUnavailable) -> ::texts::Text {
    match reason {
        AgentRunChangesUnavailable::NotStarted => copy::AGENT_CHANGES_NOT_STARTED,
        AgentRunChangesUnavailable::WorktreeGone => copy::AGENT_CHANGES_WORKTREE_GONE,
        AgentRunChangesUnavailable::WorktreeChanged => copy::AGENT_CHANGES_WORKTREE_CHANGED,
        AgentRunChangesUnavailable::StartUnknown => copy::AGENT_CHANGES_START_UNKNOWN,
    }
}
