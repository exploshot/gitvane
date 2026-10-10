use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use shared_errors::{Error, Result};
use shared_types::{CommitNode, DiffFileStats, DiffTarget};

pub const MAX_HOTSPOT_COMMITS: usize = 10_000;
pub const MAX_HOTSPOT_SOURCE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_HOTSPOT_FILES: usize = 1_024;
pub const MAX_HOTSPOT_PATH_BYTES: usize = 4_096;
pub const HOTSPOT_COMMIT_FLOOR: u32 = 2;
pub const HOTSPOT_LINE_FLOOR: u64 = 10;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileHotspot {
    pub path: String,
    pub insertions: u64,
    pub deletions: u64,
    pub commit_count: u32,
    pub last_touch: i64,
    pub hotspot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileHotspots {
    Available { since: i64, files: Vec<FileHotspot> },
    IndexBuilding,
    SnapshotReplaced,
    Unavailable { reason: String },
}

pub(crate) fn hotspot_order(left: &FileHotspot, right: &FileHotspot) -> Ordering {
    right
        .hotspot
        .cmp(&left.hotspot)
        .then_with(|| right.commit_count.cmp(&left.commit_count))
        .then_with(|| {
            right
                .insertions
                .saturating_add(right.deletions)
                .cmp(&left.insertions.saturating_add(left.deletions))
        })
        .then_with(|| right.last_touch.cmp(&left.last_touch))
        .then_with(|| left.path.cmp(&right.path))
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

pub(crate) fn source_bytes(commit: &CommitNode) -> usize {
    std::mem::size_of::<CommitNode>()
        .saturating_add(commit.sha.len())
        .saturating_add(commit.summary.len())
        .saturating_add(commit.body.as_ref().map_or(0, String::len))
        .saturating_add(
            commit.parents.iter().fold(0usize, |total, parent| total.saturating_add(parent.len())),
        )
        .saturating_add(commit.author.name.len())
        .saturating_add(commit.author.email.len())
        .saturating_add(commit.committer.name.len())
        .saturating_add(commit.committer.email.len())
}

pub fn from_indexed_commits(
    repository_path: &str,
    commits: &[CommitNode],
    since: i64,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<FileHotspots> {
    checkpoint()?;
    match git_engine::repository_metadata(repository_path) {
        Ok(_) => {}
        Err(
            Error::RepositoryNotFound { .. }
            | Error::RepositoryPathUnavailable { .. }
            | Error::Repo { .. },
        ) => {
            return Ok(FileHotspots::Unavailable {
                reason: "repository is unavailable".to_owned(),
            });
        }
        Err(error) => return Err(error),
    }
    let mut selected_commits = 0usize;
    let mut source_total = 0usize;
    let mut files: BTreeMap<String, FileHotspot> = BTreeMap::new();
    for commit in commits.iter().filter(|commit| commit.committer.timestamp >= since) {
        selected_commits = selected_commits.saturating_add(1);
        if selected_commits > MAX_HOTSPOT_COMMITS {
            return Ok(FileHotspots::Unavailable {
                reason: "history exceeds the hotspot analysis limit".to_owned(),
            });
        }
        source_total = source_total.saturating_add(source_bytes(commit));
        if source_total > MAX_HOTSPOT_SOURCE_BYTES {
            return Ok(FileHotspots::Unavailable {
                reason: "history exceeds the hotspot memory limit".to_owned(),
            });
        }
        checkpoint()?;
        let mut touched_in_commit = HashSet::new();
        let target = match commit.parents.first() {
            Some(parent) => {
                DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: commit.sha.clone() }
            }
            None => DiffTarget::EmptyTreeToTree { new_sha: commit.sha.clone() },
        };
        let stats = git_engine::get_diff_file_stats_with_checkpoint(
            repository_path,
            &target,
            &[],
            true,
            checkpoint,
        );
        let stats = match stats {
            Ok(stats) => stats,
            Err(
                Error::RepositoryNotFound { .. }
                | Error::RepositoryPathUnavailable { .. }
                | Error::Repo { .. },
            ) => {
                return Ok(FileHotspots::Unavailable {
                    reason: "repository is unavailable".to_owned(),
                });
            }
            Err(error) => return Err(error),
        };
        for stat in stats {
            let (path, insertions, deletions) = match stat {
                DiffFileStats::Ready { path, additions, deletions, .. } => {
                    (path, u64::from(additions), u64::from(deletions))
                }
                DiffFileStats::Unavailable { .. } => {
                    return Ok(FileHotspots::Unavailable {
                        reason: "file statistics are unavailable".to_owned(),
                    });
                }
                DiffFileStats::Truncated { .. } => {
                    return Ok(FileHotspots::Unavailable {
                        reason: "file statistics were truncated".to_owned(),
                    });
                }
            };
            if path.is_empty()
                || path.len() > MAX_HOTSPOT_PATH_BYTES
                || path.chars().any(char::is_control)
            {
                return Ok(FileHotspots::Unavailable {
                    reason: "file path cannot be represented in hotspot analysis".to_owned(),
                });
            }
            let row = files.entry(path.clone()).or_insert(FileHotspot {
                path,
                insertions: 0,
                deletions: 0,
                commit_count: 0,
                last_touch: commit.committer.timestamp,
                hotspot: false,
            });
            row.insertions = row
                .insertions
                .checked_add(insertions)
                .ok_or_else(|| invalid("hotspot insertion count overflowed"))?;
            row.deletions = row
                .deletions
                .checked_add(deletions)
                .ok_or_else(|| invalid("hotspot deletion count overflowed"))?;
            if touched_in_commit.insert(row.path.clone()) {
                row.commit_count = row
                    .commit_count
                    .checked_add(1)
                    .ok_or_else(|| invalid("hotspot commit count overflowed"))?;
            }
            row.last_touch = row.last_touch.max(commit.committer.timestamp);
            if files.len() > MAX_HOTSPOT_FILES {
                return Ok(FileHotspots::Unavailable {
                    reason: "file count exceeds the hotspot analysis limit".to_owned(),
                });
            }
        }
    }
    let mut files = files.into_values().collect::<Vec<_>>();
    for file in &mut files {
        file.hotspot = file.commit_count >= HOTSPOT_COMMIT_FLOOR
            && file.insertions.saturating_add(file.deletions) >= HOTSPOT_LINE_FLOOR;
    }
    files.sort_by(hotspot_order);
    Ok(FileHotspots::Available { since, files })
}
