use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jj_lib::local_working_copy::LocalWorkingCopy;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::working_copy::{SnapshotStats, WorkingCopy as _};
use shared_errors::{Error, JujutsuRefusal};

use crate::comparison::JujutsuComparison;
use crate::read::{contained, refused, unreadable};
use crate::repository::at_latest_operation;
use crate::working_copy::SnapshotRules;
use crate::workspaces::{CONTROL, VISIBLE_GIT};
use crate::{Checkpoint, JujutsuRepository, JujutsuWorkspace};

const ASIDE_SUFFIX: &str = ".gitvane-removing";
const WORKING_COPY_STATE: &str = "working_copy";
const REMOVE_OPERATION: &str = "remove workspace";
const NAMED: &str = ", ";

pub struct JujutsuRemovalSteps<'a> {
    pub require: &'a dyn Fn(bool) -> Result<(), Error>,
    pub unregister: &'a dyn Fn() -> Result<(), Error>,
    pub checkpoint: Checkpoint<'a>,
}

impl JujutsuRepository {
    pub fn remove_workspace(
        self,
        mut target: JujutsuRepository,
        workspace: &JujutsuWorkspace,
        steps: &JujutsuRemovalSteps<'_>,
    ) -> Result<(), Error> {
        self.require_same(&target, &workspace.name)?;
        let folder = workspace.path.as_path();
        let aside = aside_of(folder)?;
        let (recorded, rules) = contained(target.record_and_move(&aside, steps))?;
        let removed =
            contained(target.require_recorded(&aside, recorded, &rules, steps.checkpoint))
                .and_then(|()| self.forget_workspace(&workspace.name, steps.checkpoint))
                .and_then(|()| (steps.unregister)());
        if let Err(error) = removed {
            return Err(match std::fs::rename(&aside, folder) {
                Ok(()) => error,
                Err(back) => Error::WorktreeRollbackFailed {
                    original: Box::new(error),
                    rollback_detail: format!("{}: {back}", aside.display()),
                },
            });
        }
        std::fs::remove_dir_all(&aside).map_err(|error| Error::Worktree {
            operation: REMOVE_OPERATION,
            detail: format!("{}: {error}", aside.display()),
        })
    }

    pub fn restore_removals(&self) -> Result<(), Error> {
        for workspace in self.workspaces()? {
            if !workspace.path.is_absolute() || present(&workspace.path)? {
                continue;
            }
            let aside = aside_of(&workspace.path)?;
            if present(&aside)? {
                std::fs::rename(&aside, &workspace.path).map_err(unreadable)?;
            }
        }
        Ok(())
    }

    fn require_same(&self, target: &JujutsuRepository, name: &str) -> Result<(), Error> {
        let store = |repository: &JujutsuRepository| {
            repository.workspace.repo_path().canonicalize().map_err(unreadable)
        };
        if store(self)? != store(target)? || target.workspace.workspace_name().as_str() != name {
            return Err(Error::WorktreeNotAWorkingTree {
                worktree_path: target.workspace.workspace_root().display().to_string(),
            });
        }
        Ok(())
    }

    async fn record_and_move(
        &mut self,
        aside: &Path,
        steps: &JujutsuRemovalSteps<'_>,
    ) -> Result<(MergedTree, SnapshotRules), Error> {
        let root = self.workspace.workspace_root().to_owned();
        let mut locked =
            self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
        self.repo = at_latest_operation(&self.workspace).await?;
        self.require_current(locked.as_ref()).await?;
        let git = self.visible_git()?;
        let beside_git = git.is_some();
        match std::fs::symlink_metadata(root.join(VISIBLE_GIT)) {
            Ok(found) if !found.is_file() || !beside_git => {
                return Err(unrecorded(root.join(VISIBLE_GIT).display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(unreadable(error)),
        }
        if let Some(git) = git {
            git.require_idle()?;
            if let Some(head) = self.unseen_git_head()? {
                return Err(unrecorded(format!("HEAD {}", head.hex())));
            }
            self.take_over_git_references(|_, _| true).await?;
        }
        require_no_inner_repository(&root)?;
        let sparse = locked.sparse_patterns().map_err(unreadable)?;
        if sparse != [RepoPathBuf::root()] {
            let kept = sparse.iter().map(|path| path.as_internal_file_string());
            return Err(unrecorded(kept.collect::<Vec<_>>().join(NAMED)));
        }
        if present(aside)? {
            return Err(unrecorded(aside.display()));
        }
        let current = self.working_copy_commit().await?;
        let parents = current.parent_tree(self.repo.index()).await.map_err(unreadable)?;
        (steps.require)(current.has_conflict() || parents.has_conflict())?;
        let rules = self.snapshot_rules()?;
        (steps.checkpoint)()?;
        let (folder, seen) = self.snapshot_by(locked.as_mut(), &rules).await?;
        require_named(unseen(seen))?;
        self.record_folder(folder.clone(), beside_git).await?;
        if let Err(error) = std::fs::rename(&root, aside) {
            locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
            return Err(unreadable(error));
        }
        Ok((folder, rules))
    }

    async fn require_recorded(
        &self,
        aside: &Path,
        recorded: MergedTree,
        rules: &SnapshotRules,
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        checkpoint()?;
        let copy = LocalWorkingCopy::load(
            self.repo.store().clone(),
            aside.to_owned(),
            aside.join(CONTROL).join(WORKING_COPY_STATE),
            self.workspace.settings(),
        )
        .map_err(unreadable)?;
        let mut locked = copy.start_mutation().await.map_err(unreadable)?;
        let (now, seen) = self.snapshot_by(locked.as_mut(), rules).await?;
        locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
        let changed = JujutsuComparison::without_renames(recorded, now).changed(checkpoint).await?;
        let mut names = unseen(seen);
        names.extend(changed.into_iter().map(|file| file.summary.path));
        require_named(names)?;
        require_no_inner_repository(aside)
    }
}

fn aside_of(folder: &Path) -> Result<PathBuf, Error> {
    let mut name = folder
        .file_name()
        .ok_or_else(|| Error::WorktreeNotAWorkingTree {
            worktree_path: folder.display().to_string(),
        })?
        .to_owned();
    name.push(ASIDE_SUFFIX);
    Ok(folder.with_file_name(name))
}

fn present(path: &Path) -> Result<bool, Error> {
    path.try_exists().map_err(unreadable)
}

fn unrecorded(named: impl ToString) -> Error {
    refused(JujutsuRefusal::Unrecorded, named.to_string())
}

fn unseen(seen: SnapshotStats) -> Vec<String> {
    let untracked = seen.untracked_paths.into_keys().map(|path| path.into_internal_string());
    let unnamed = seen.invalid_utf8_paths.into_iter().map(|(folder, name)| {
        Path::new(folder.as_internal_file_string()).join(name).display().to_string()
    });
    untracked.chain(unnamed).collect()
}

fn require_named(names: Vec<String>) -> Result<(), Error> {
    if names.is_empty() { Ok(()) } else { Err(unrecorded(names.join(NAMED))) }
}

fn require_no_inner_repository(root: &Path) -> Result<(), Error> {
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            if entry.file_name() == *CONTROL || entry.file_name() == *VISIBLE_GIT {
                if folder != root {
                    return Err(unrecorded(folder.display()));
                }
            } else if entry.file_type().map_err(unreadable)?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}
