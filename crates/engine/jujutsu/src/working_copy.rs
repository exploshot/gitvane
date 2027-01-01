use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::StreamExt as _;
use jj_lib::gitignore::GitIgnoreFile;
use jj_lib::matchers::NothingMatcher;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::working_copy::{LockedWorkingCopy, SnapshotOptions, SnapshotStats};
use jj_lib::workspace::WorkingCopyFreshness;
use shared_errors::Error;
use shared_types::{DiffFileStatus, RepositoryStatus, StatusEntry, WorkingTreeStatus};

use crate::comparison::{JujutsuChangedFile, JujutsuComparison};
use crate::read::{contained, unreadable};
use crate::settings::{NewFiles, new_files};
use crate::{Checkpoint, JujutsuRepository};

#[derive(Clone, Debug)]
pub struct JujutsuStatus {
    pub status: RepositoryStatus,
    pub stale: bool,
}

pub(crate) struct SnapshotRules {
    new: NewFiles,
    ignores: Arc<GitIgnoreFile>,
}

pub(crate) struct WorkingFiles {
    pub(crate) before: MergedTree,
    pub(crate) now: MergedTree,
    untracked: Vec<String>,
    stale: bool,
}

impl JujutsuRepository {
    pub fn status(&self, checkpoint: Checkpoint<'_>) -> Result<JujutsuStatus, Error> {
        contained(async {
            let files = self.working_files().await?;
            let mut entries = BTreeMap::new();
            let mut add = |entry: StatusEntry| entries.insert(entry.path.clone(), entry);
            for path in files.untracked {
                add(entry(path, WorkingTreeStatus::Untracked));
            }
            let mut conflicts = files.now.conflicts();
            while let Some((path, _)) = conflicts.next().await {
                checkpoint()?;
                add(entry(path.into_internal_string(), WorkingTreeStatus::Conflicted));
            }
            let comparison = JujutsuComparison::without_renames(files.before, files.now);
            for changed in comparison.changed(checkpoint).await? {
                add(entry(changed.path.clone(), status_of(&changed)));
            }
            Ok(JujutsuStatus {
                status: RepositoryStatus {
                    head: None,
                    head_sha: Some(self.working_copy_commit().await?.id().hex()),
                    detached: false,
                    merge_state: None,
                    jujutsu: true,
                    lore: false,
                    stale: files.stale,
                    entries: entries.into_values().collect(),
                },
                stale: files.stale,
            })
        })
    }

    pub fn is_one_plain_change(&self) -> Result<bool, Error> {
        contained(async {
            let commit = self.working_copy_commit().await?;
            let [parent] = commit.parent_ids() else {
                return Ok(false);
            };
            Ok(!commit.has_conflict() && !self.commit(parent).await?.has_conflict())
        })
    }

    pub(crate) async fn snapshot(
        &self,
        locked: &mut dyn LockedWorkingCopy,
    ) -> Result<(MergedTree, SnapshotStats), Error> {
        self.snapshot_by(locked, &self.snapshot_rules()?).await
    }

    pub(crate) fn snapshot_rules(&self) -> Result<SnapshotRules, Error> {
        Ok(SnapshotRules {
            new: new_files(self.workspace.workspace_root(), self.repo.settings())?,
            ignores: self.ignores()?,
        })
    }

    pub(crate) async fn snapshot_by(
        &self,
        locked: &mut dyn LockedWorkingCopy,
        rules: &SnapshotRules,
    ) -> Result<(MergedTree, SnapshotStats), Error> {
        let SnapshotRules { new, ignores } = rules;
        locked
            .snapshot(&SnapshotOptions {
                base_ignores: ignores.clone(),
                progress: None,
                start_tracking_matcher: new.tracked.as_ref(),
                force_tracking_matcher: &NothingMatcher,
                max_new_file_size: new.largest,
            })
            .await
            .map_err(unreadable)
    }

    pub(crate) async fn working_files(&self) -> Result<WorkingFiles, Error> {
        let commit = self.working_copy_commit().await?;
        let mut locked =
            self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
        let freshness = WorkingCopyFreshness::check_stale(locked.as_ref(), &commit, &self.repo)
            .await
            .map_err(unreadable)?;
        let stale = matches!(
            freshness,
            WorkingCopyFreshness::WorkingCopyStale | WorkingCopyFreshness::SiblingOperation
        );
        let (now, left_out) = self.snapshot(locked.as_mut()).await?;
        let before = match self.unseen_git_head()? {
            _ if stale => locked.old_tree().clone(),
            Some(head) => self.tree_at(&head).await?,
            None => commit.parent_tree(self.repo.index()).await.map_err(unreadable)?,
        };
        let untracked =
            left_out.untracked_paths.into_keys().map(|path| path.into_internal_string()).collect();
        Ok(WorkingFiles { before, now, untracked, stale })
    }
}

fn status_of(changed: &JujutsuChangedFile) -> WorkingTreeStatus {
    if changed.conflicted {
        return WorkingTreeStatus::Conflicted;
    }
    match changed.summary.status {
        DiffFileStatus::Added => WorkingTreeStatus::Added,
        DiffFileStatus::Modified => WorkingTreeStatus::Modified,
        DiffFileStatus::Deleted => WorkingTreeStatus::Deleted,
        DiffFileStatus::Renamed => WorkingTreeStatus::Renamed,
        DiffFileStatus::Copied => WorkingTreeStatus::Copied,
        DiffFileStatus::TypeChanged => WorkingTreeStatus::TypeChanged,
    }
}

fn entry(path: String, worktree_status: WorkingTreeStatus) -> StatusEntry {
    StatusEntry {
        path,
        orig_path: None,
        index_status: WorkingTreeStatus::Unmodified,
        worktree_status,
    }
}
