use std::collections::BTreeMap;
use std::path::Path;

use engine_lore::{Checkpoint, LoreComparison, LoreStagedFile};
use engine_lore_wire::{LoreAction, LoreCall, LoreEntry, LoreOutcome, LoreWorkingTree, refused};
use shared_errors::{Error, LoreRefusal};
use shared_types::{DiffTarget, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use store::SqlStore;

use crate::lore::LoreRepository;
use crate::lore_write::UNEXPECTED_ANSWER;
use crate::reads::{ReadOperation, ReadResult};

const FOLDER_END: char = '/';

impl LoreRepository {
    pub fn read_working(
        &self,
        operation: &ReadOperation,
        data_dir: &Path,
        checkpoint: Checkpoint<'_>,
    ) -> Result<ReadResult, Error> {
        let unstaged = |tracked_only| {
            let status = self.working_status(data_dir, checkpoint)?;
            Ok::<_, Error>(unstaged_paths(status, tracked_only))
        };
        match operation {
            ReadOperation::Status {} | ReadOperation::RefreshedStatus {} => {
                self.working_status(data_dir, checkpoint).map(ReadResult::Status)
            }
            ReadOperation::Diff { target: DiffTarget::WorkdirToIndex } => self
                .diff(LoreComparison::Working(&unstaged(false)?), checkpoint)
                .map(ReadResult::Diff),
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only } => self
                .summaries(LoreComparison::Working(&unstaged(*tracked_only)?), checkpoint)
                .map(ReadResult::DiffFiles),
            ReadOperation::DiffStats {
                target: DiffTarget::WorkdirToIndex,
                paths,
                tracked_only,
            } if paths.is_empty() => self
                .stats(LoreComparison::Working(&unstaged(*tracked_only)?), &[], checkpoint)
                .map(ReadResult::DiffStats),
            _ => self.read(operation, checkpoint),
        }
    }

    pub fn stored_status(
        &self,
        store: &SqlStore,
        checkpoint: Checkpoint<'_>,
    ) -> Result<RepositoryStatus, Error> {
        match crate::last_status::known(store, self.root())? {
            Some(last) => Ok(last.status),
            None => self.status(checkpoint),
        }
    }

    fn working_status(
        &self,
        data_dir: &Path,
        checkpoint: Checkpoint<'_>,
    ) -> Result<RepositoryStatus, Error> {
        let answer = self.call(LoreCall::Status, data_dir, &|| checkpoint().is_err());
        checkpoint()?;
        let LoreOutcome::Status(LoreWorkingTree { branch, entries, .. }) = answer? else {
            return Err(refused(LoreRefusal::Failed, UNEXPECTED_ANSWER));
        };
        let mut entries = status_entries(entries);
        self.mark_changed_after_staging(&mut entries, checkpoint)?;
        Ok(RepositoryStatus { head: branch, entries, ..self.status(checkpoint)? })
    }

    fn mark_changed_after_staging(
        &self,
        entries: &mut [StatusEntry],
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        let only_staged = |entry: &StatusEntry| {
            entry.index_status != WorkingTreeStatus::Unmodified
                && entry.worktree_status == WorkingTreeStatus::Unmodified
                && !entry.path.ends_with(FOLDER_END)
        };
        let staged: Vec<String> = entries
            .iter()
            .filter(|entry| only_staged(entry))
            .map(|entry| entry.path.clone())
            .collect();
        let found = engine_lore::compare_staged(self.root(), &staged, checkpoint)?;
        for entry in entries.iter_mut().filter(|entry| only_staged(entry)) {
            match found.get(&entry.path) {
                None | Some(LoreStagedFile::AsStaged) => {}
                Some(LoreStagedFile::Gone) if entry.index_status == WorkingTreeStatus::Modified => {
                    entry.index_status = WorkingTreeStatus::Deleted;
                }
                Some(LoreStagedFile::Gone) => entry.worktree_status = WorkingTreeStatus::Deleted,
                Some(LoreStagedFile::Back) => entry.worktree_status = WorkingTreeStatus::Untracked,
            }
        }
        Ok(())
    }
}

fn unstaged_paths(status: RepositoryStatus, tracked_only: bool) -> Vec<String> {
    status
        .entries
        .into_iter()
        .filter(|entry| match entry.worktree_status {
            WorkingTreeStatus::Unmodified => false,
            WorkingTreeStatus::Untracked => !tracked_only,
            _ => true,
        })
        .map(|entry| entry.path)
        .collect()
}

fn status_entries(found: Vec<LoreEntry>) -> Vec<StatusEntry> {
    let (folders, files): (Vec<_>, Vec<_>) = found.into_iter().partition(|entry| entry.folder);
    let mut entries = BTreeMap::new();
    for entry in files {
        note(&mut entries, entry);
    }
    for mut folder in folders {
        folder.path.push(FOLDER_END);
        let holds_entries = entries
            .range(folder.path.clone()..)
            .next()
            .is_some_and(|(path, _)| path.starts_with(&folder.path));
        if !holds_entries && folder.action != LoreAction::Modified {
            note(&mut entries, folder);
        }
    }
    entries.into_values().collect()
}

fn note(entries: &mut BTreeMap<String, StatusEntry>, found: LoreEntry) {
    let LoreEntry { path, moved_from, action, staged, conflicted, .. } = found;
    let entry = entries.entry(path.clone()).or_insert_with(|| StatusEntry {
        path,
        orig_path: None,
        index_status: WorkingTreeStatus::Unmodified,
        worktree_status: WorkingTreeStatus::Unmodified,
    });
    let status = match action {
        LoreAction::Modified => WorkingTreeStatus::Modified,
        LoreAction::Added if staged => WorkingTreeStatus::Added,
        LoreAction::Added => WorkingTreeStatus::Untracked,
        LoreAction::Deleted => WorkingTreeStatus::Deleted,
        LoreAction::Moved => WorkingTreeStatus::Renamed,
    };
    if conflicted {
        entry.index_status = WorkingTreeStatus::Conflicted;
        entry.worktree_status = WorkingTreeStatus::Conflicted;
    } else if staged {
        entry.index_status = status;
    } else {
        entry.worktree_status = status;
    }
    if let Some(from) = moved_from {
        entry.orig_path = Some(from);
    }
}
