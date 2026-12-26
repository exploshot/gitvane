use std::path::PathBuf;
use std::time::SystemTime;

use gitvane_core::repository_pull_requests::{LocalListing, RepositoryPullRequests};

use super::repository_pull_requests::{LocalRowView, local_rows};
use super::times::epoch_seconds;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestGroup {
    pub path: PathBuf,
    pub label: String,
    pub rows: Vec<LocalRowView>,
}

impl LocalPullRequestGroup {
    pub fn of(path: PathBuf, label: String, loaded: &RepositoryPullRequests) -> Option<Self> {
        let now = epoch_seconds(SystemTime::now());
        match loaded {
            RepositoryPullRequests::Local(records) => {
                Some(Self { path, label, rows: local_rows(records, now) })
            }
            RepositoryPullRequests::Linked(linked) => match &linked.local {
                LocalListing::Listed(records) if !records.is_empty() => {
                    Some(Self { path, label, rows: local_rows(records, now) })
                }
                _ => None,
            },
            _ => None,
        }
    }
}

pub fn local_pull_request_count(groups: &[LocalPullRequestGroup]) -> usize {
    groups.iter().map(|group| group.rows.len()).sum()
}
