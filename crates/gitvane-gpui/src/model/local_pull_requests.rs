use std::cmp::Reverse;
use std::path::PathBuf;
use std::time::SystemTime;

use gitvane_core::repository_pull_requests::{LocalListing, RepositoryPullRequests};

use super::pr_list_query::PrListSort;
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

    pub fn sorted(&self, sort: PrListSort) -> Vec<&LocalRowView> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        match sort {
            PrListSort::Oldest => rows.sort_by_key(|row| row.committed_at),
            PrListSort::Newest | PrListSort::Updated | PrListSort::Comments | PrListSort::Size => {
                rows.sort_by_key(|row| Reverse(row.committed_at))
            }
        }
        rows
    }
}

pub fn local_pull_request_count(groups: &[LocalPullRequestGroup]) -> usize {
    groups.iter().map(|group| group.rows.len()).sum()
}
