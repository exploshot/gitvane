use shared_errors::{Error, Result};
use shared_types::{FileBlame, FileHistoryEntry};

use crate::history_index::{HistoryAdmission, HistoryIndexService};

pub fn history(
    repository: &str,
    path: &str,
    revision: Option<&str>,
    index: Option<&HistoryIndexService>,
    admission: Option<&HistoryAdmission>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<FileHistoryEntry>> {
    let order = match (index, admission) {
        (Some(index), Some(admission)) => index.completed_commit_order(admission)?,
        _ => None,
    };
    git_engine::file_history_with_index(repository, path, revision, order.as_deref(), checkpoint)
}

pub fn blame(
    repository: &str,
    path: &str,
    revision: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<FileBlame> {
    git_engine::file_blame(repository, path, revision, checkpoint)
}
