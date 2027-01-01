use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::{RepoPath, RepoPathBuf};
use jj_lib::working_copy::{LockedWorkingCopy, SnapshotStats, WorkingCopy as _};
use shared_errors::{Error, JujutsuRefusal};

use crate::comparison::JujutsuComparison;
use crate::read::{contained, refused, unreadable};
use crate::repository::at_latest_operation;
use crate::working_copy::SnapshotRules;
use crate::workspaces::{CONTROL, VISIBLE_GIT, WORKING_COPY_STATE};
use crate::{Checkpoint, JujutsuRepository, JujutsuWorkspace};

const ASIDE_SUFFIX: &str = ".gitvane-removing";
const REMOVALS: &str = "gitvane-removals";
const REMOVE_OPERATION: &str = "remove workspace";
const NAMED: &str = ", ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuLeftover {
    pub path: PathBuf,
    pub deleted: bool,
}

struct Moved {
    recorded: MergedTree,
    rules: SnapshotRules,
    marker: PathBuf,
}

pub struct JujutsuRemovalSteps<'a> {
    pub require: &'a dyn Fn(bool) -> Result<Vec<String>, Error>,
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
        let Moved { recorded, rules, marker } = contained(target.record_and_move(&aside, steps))?;
        let forgotten =
            contained(target.require_recorded(&aside, recorded.clone(), &rules, steps.checkpoint))
                .and_then(|()| self.forget_workspace(&workspace.name, steps.checkpoint));
        if let Err(error) = forgotten {
            return Err(put_back(&aside, folder, &marker, error));
        }
        if let Err(error) = (steps.unregister)() {
            return Err(put_back(&aside, folder, &marker, already_forgotten(folder, error)));
        }
        contained(target.require_recorded(&aside, recorded, &rules, steps.checkpoint))
            .map_err(|error| already_forgotten(&aside, error))?;
        delete(&aside)?;
        std::fs::remove_file(&marker).map_err(unreadable)
    }

    pub fn recover_removals(
        &self,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<JujutsuLeftover>, Error> {
        self.restore_removals()?;
        let markers = match std::fs::read_dir(self.removals()) {
            Ok(markers) => markers,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(unreadable(error)),
        };
        let mut leftovers = Vec::new();
        for marker in markers {
            checkpoint()?;
            let marker = marker.map_err(unreadable)?.path();
            let folder = PathBuf::from(std::fs::read_to_string(&marker).map_err(unreadable)?);
            if !folder.is_absolute() {
                return Err(unrecorded(marker.display()));
            }
            let aside = aside_of(&folder)?;
            if present(&aside)? {
                if present(&folder)? {
                    leftovers.push(JujutsuLeftover { path: aside, deleted: false });
                    continue;
                }
                if contained(self.equals_recorded(&aside, checkpoint))? {
                    delete(&aside)?;
                    leftovers.push(JujutsuLeftover { path: aside, deleted: true });
                } else {
                    std::fs::rename(&aside, &folder).map_err(unreadable)?;
                    leftovers.push(JujutsuLeftover { path: folder, deleted: false });
                }
            }
            std::fs::remove_file(&marker).map_err(unreadable)?;
        }
        Ok(leftovers)
    }

    fn removals(&self) -> PathBuf {
        self.workspace.repo_path().join(REMOVALS)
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
    ) -> Result<Moved, Error> {
        let root = self.workspace.workspace_root().to_owned();
        let mut locked =
            self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
        self.repo = at_latest_operation(&self.workspace).await?;
        self.require_current(locked.as_ref()).await?;
        let gitlink = match std::fs::symlink_metadata(root.join(VISIBLE_GIT)) {
            Ok(found) if found.is_file() => true,
            Ok(_) => return Err(unrecorded(root.join(VISIBLE_GIT).display())),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(unreadable(error)),
        };
        let git = self.visible_git()?;
        let beside_git = git.is_some();
        if gitlink && !beside_git {
            return Err(unrecorded(root.join(VISIBLE_GIT).display()));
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
        let added = (steps.require)(current.has_conflict() || parents.has_conflict())?;
        let rules = self.snapshot_rules()?;
        (steps.checkpoint)()?;
        let (folder, seen) = self.snapshot_by(locked.as_mut(), &rules).await?;
        let mut names = unseen(seen);
        for path in added {
            let inside = RepoPath::from_internal_string(&path).map_err(unreadable)?;
            if folder.path_value(inside).await.map_err(unreadable)?.is_absent() {
                names.push(path);
            }
        }
        require_named(names)?;
        self.record_folder(folder.clone(), beside_git).await?;
        locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
        let named = root.to_str().ok_or_else(|| unrecorded(root.display()))?;
        let marker = self.removals().join(self.repo.op_id().hex());
        std::fs::create_dir_all(self.removals()).map_err(unreadable)?;
        std::fs::write(&marker, named).map_err(unreadable)?;
        if let Err(error) = std::fs::rename(&root, aside) {
            std::fs::remove_file(&marker).map_err(unreadable)?;
            return Err(unreadable(error));
        }
        Ok(Moved { recorded: folder, rules, marker })
    }

    async fn require_recorded(
        &self,
        aside: &Path,
        recorded: MergedTree,
        rules: &SnapshotRules,
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        checkpoint()?;
        let copy = self.folder_copy(aside)?;
        let mut locked = copy.start_mutation().await.map_err(unreadable)?;
        let names = self.unlike(locked.as_mut(), recorded, rules, checkpoint).await?;
        let current = self.working_copy_commit().await?;
        locked.reset(&current).await.map_err(unreadable)?;
        locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
        require_named(names)?;
        require_no_inner_repository(aside)
    }

    async fn equals_recorded(
        &self,
        aside: &Path,
        checkpoint: Checkpoint<'_>,
    ) -> Result<bool, Error> {
        if !present(&aside.join(CONTROL).join(WORKING_COPY_STATE))? {
            return Ok(false);
        }
        let rules = self.snapshot_rules()?;
        let copy = self.folder_copy(aside)?;
        let mut locked = copy.start_mutation().await.map_err(unreadable)?;
        let recorded = locked.old_tree().clone();
        if !self.unlike(locked.as_mut(), recorded, &rules, checkpoint).await?.is_empty() {
            return Ok(false);
        }
        match require_no_inner_repository(aside) {
            Ok(()) => Ok(true),
            Err(Error::Jujutsu { refusal: JujutsuRefusal::Unrecorded, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn unlike(
        &self,
        locked: &mut dyn LockedWorkingCopy,
        recorded: MergedTree,
        rules: &SnapshotRules,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<String>, Error> {
        let (now, seen) = self.snapshot_by(locked, rules).await?;
        let changed = JujutsuComparison::without_renames(recorded, now).changed(checkpoint).await?;
        let mut names = unseen(seen);
        let paths = changed.into_iter().map(|file| file.summary);
        names.extend(paths.filter_map(|path| path.new_path.or(path.old_path)));
        Ok(names)
    }
}

fn put_back(aside: &Path, folder: &Path, marker: &Path, error: Error) -> Error {
    if let Err(back) = std::fs::rename(aside, folder) {
        return Error::WorktreeRollbackFailed {
            original: Box::new(error),
            rollback_detail: format!("{}: {back}", aside.display()),
        };
    }
    match std::fs::remove_file(marker) {
        Ok(()) => error,
        Err(failed) => unreadable(failed),
    }
}

fn already_forgotten(folder: &Path, error: Error) -> Error {
    refused(JujutsuRefusal::Forgotten, format!("{}: {error}", folder.display()))
}

fn delete(aside: &Path) -> Result<(), Error> {
    std::fs::remove_dir_all(aside).map_err(|error| Error::Worktree {
        operation: REMOVE_OPERATION,
        detail: format!("{}: {error}", aside.display()),
    })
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
