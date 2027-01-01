use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jj_lib::commit::Commit;
use jj_lib::git;
use jj_lib::local_working_copy::{LocalWorkingCopy, LocalWorkingCopyFactory};
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::WorkspaceNameBuf;
use jj_lib::repo::Repo as _;
use jj_lib::working_copy::{LockedWorkingCopy, SnapshotStats, WorkingCopy as _};
use jj_lib::workspace::{WorkingCopyFreshness, Workspace};
use jj_lib::workspace_store::WorkspaceStore as _;
use shared_errors::{Error, JujutsuRefusal, WorktreeAddRefusal};

use crate::bookmarks::{JujutsuBookmarkChange, export_references};
use crate::change::too_large;
use crate::read::{contained, refused, unreadable};
use crate::repository::at_latest_operation;
use crate::{Checkpoint, JujutsuChange, JujutsuChanged, JujutsuRepository};

pub(crate) const CONTROL: &str = ".jj";
const REPOSITORY: &str = "repo";
pub(crate) const WORKING_COPY_STATE: &str = "working_copy";
pub(crate) const VISIBLE_GIT: &str = ".git";
const CONTROL_IGNORE: &str = ".gitignore";
const IGNORE_EVERYTHING: &str = "/*\n";
const ADD_OPERATION: &str = "add workspace";
const RECOVERED: &str = "recovered changes of a folder that was behind\n";
const UPDATE_OPERATION: &str = "update stale working copy";
const NO_SEEN_COMMIT: &str = "the folder belongs to no known workspace";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuWorkspace {
    pub name: String,
    pub path: PathBuf,
    pub commit: String,
    pub current: bool,
}

impl JujutsuRepository {
    pub fn workspaces(&self) -> Result<Vec<JujutsuWorkspace>, Error> {
        contained(async {
            let store = self.workspace.repo_loader().workspace_store();
            let mut workspaces = Vec::new();
            for (name, commit) in self.repo.view().wc_commit_ids() {
                let current = **name == *self.workspace.workspace_name();
                let kept = if current {
                    Some(self.workspace.workspace_root().to_owned())
                } else {
                    store.get_workspace_path(name).map_err(unreadable)?
                };
                let path = match kept {
                    Some(path) if path.try_exists().map_err(unreadable)? => {
                        path.canonicalize().map_err(unreadable)?
                    }
                    Some(path) => path,
                    None => PathBuf::from(name.as_str()),
                };
                workspaces.push(JujutsuWorkspace {
                    name: name.as_str().to_owned(),
                    path,
                    commit: commit.hex(),
                    current,
                });
            }
            Ok(workspaces)
        })
    }

    pub fn removable_workspace(&self, folder: &Path) -> Result<Option<JujutsuWorkspace>, Error> {
        let folder = match folder.is_absolute().then(|| folder.canonicalize()) {
            Some(Ok(folder)) => folder,
            Some(Err(error)) if error.kind() != ErrorKind::NotFound => {
                return Err(unreadable(error));
            }
            Some(Err(_)) | None => folder.to_owned(),
        };
        let kept = match folder.join(CONTROL).join(WORKING_COPY_STATE).is_dir() {
            true => Some(self.folder_copy(&folder)?.workspace_name().as_str().to_owned()),
            false => None,
        };
        let mut at = self.workspaces()?;
        at.retain(|workspace| workspace.path == folder);
        let named = at.iter().position(|workspace| Some(&workspace.name) == kept.as_ref());
        let found = named.and_then(|index| at.get(index)).or(at.first()).cloned();
        if let Some(workspace) = &found
            && (workspace.current || workspace.path.join(CONTROL).join(REPOSITORY).is_dir())
        {
            return Err(refused(JujutsuRefusal::WorkspaceInUse, workspace.name.as_str()));
        }
        Ok(found)
    }

    pub(crate) fn folder_copy(&self, folder: &Path) -> Result<LocalWorkingCopy, Error> {
        LocalWorkingCopy::load(
            self.repo.store().clone(),
            folder.to_owned(),
            folder.join(CONTROL).join(WORKING_COPY_STATE),
            self.workspace.settings(),
        )
        .map_err(unreadable)
    }

    pub fn forget_workspace(self, name: &str, checkpoint: Checkpoint<'_>) -> Result<(), Error> {
        let store = self.workspace.repo_loader().workspace_store().clone();
        let forget = JujutsuChange::ForgetWorkspace { name: name.to_owned() };
        self.change(&forget, checkpoint)?;
        store.forget(&[&WorkspaceNameBuf::from(name)]).map_err(unreadable)
    }

    pub fn add_workspace(
        mut self,
        name: &str,
        root: &Path,
        revision: &str,
        bookmark: Option<&str>,
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        contained(async {
            let name = WorkspaceNameBuf::from(name);
            if self.repo.view().get_wc_commit_id(&name).is_some() {
                return Err(refused(JujutsuRefusal::WorkspaceTaken, name.as_str()));
            }
            require_free_folder(root)?;
            checkpoint()?;
            self.take_over_git_references(|_, _| true).await?;
            let target = self.resolve(revision).await?;
            if target.has_conflict() {
                return Err(refused(JujutsuRefusal::StartConflicted, target.id().hex()));
            }
            std::fs::create_dir_all(root).map_err(unreadable)?;
            let control = root.join(CONTROL);
            let control_existed = control.try_exists().map_err(unreadable)?;
            let created = Workspace::init_workspace_with_existing_repo(
                root,
                self.workspace.repo_path(),
                &self.repo,
                &LocalWorkingCopyFactory {},
                name.clone(),
                Some(self.workspace.workspace_name()),
            )
            .await;
            let (workspace, repo) = match created {
                Ok(created) => created,
                Err(error) => {
                    if !control_existed && control.try_exists().map_err(unreadable)? {
                        std::fs::remove_dir_all(&control).map_err(unreadable)?;
                    }
                    return Err(unreadable(error));
                }
            };
            let mut added = Self { workspace, repo };
            if let Err(error) = added.place(&target, bookmark).await {
                added.unrecord(&name).await?;
                std::fs::remove_dir_all(&control).map_err(unreadable)?;
                return Err(error);
            }
            Ok(())
        })
    }

    async fn place(&mut self, target: &Commit, bookmark: Option<&str>) -> Result<(), Error> {
        let root = self.workspace.workspace_root().to_owned();
        let name = self.workspace.workspace_name().to_owned();
        let beside_git = self.visible_git()?.is_some();
        if beside_git {
            std::fs::write(root.join(CONTROL).join(CONTROL_IGNORE), IGNORE_EVERYTHING)
                .map_err(unreadable)?;
        }
        let mut locked =
            self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
        let mut transaction = self.repo.start_transaction();
        transaction.set_workspace_name(&name);
        let changed = transaction.repo_mut();
        let commit = changed.check_out(name.clone(), target).await.map_err(unreadable)?;
        if let Some(bookmark) = bookmark {
            let create = JujutsuBookmarkChange::Create {
                name: bookmark.to_owned(),
                revision: target.id().hex(),
            };
            create.apply(changed, target, beside_git).await?;
        }
        changed.rebase_descendants().await.map_err(unreadable)?;
        if beside_git {
            git::reset_head(changed, &name, &root, (None, &commit)).await.map_err(unreadable)?;
            export_references(changed)?;
        }
        self.repo = transaction.commit(ADD_OPERATION).await.map_err(unreadable)?;
        if beside_git {
            locked.reset(&commit).await.map_err(unreadable)?;
        } else {
            locked.check_out(&commit).await.map_err(unreadable)?;
        }
        locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
        Ok(())
    }

    async fn unrecord(&mut self, name: &WorkspaceNameBuf) -> Result<(), Error> {
        let mut transaction = self.repo.start_transaction();
        transaction.repo_mut().remove_workspace(name).await.map_err(unreadable)?;
        transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
        self.repo = transaction.commit(ADD_OPERATION).await.map_err(unreadable)?;
        self.workspace.repo_loader().workspace_store().forget(&[name]).map_err(unreadable)
    }

    pub fn update_stale(mut self, checkpoint: Checkpoint<'_>) -> Result<JujutsuChanged, Error> {
        contained(async {
            let mut locked =
                self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
            self.repo = at_latest_operation(&self.workspace).await?;
            let current = self.working_copy_commit().await?;
            let freshness =
                WorkingCopyFreshness::check_stale(locked.as_ref(), &current, &self.repo)
                    .await
                    .map_err(unreadable)?;
            let mut left_out = Vec::new();
            let mut unexported = Vec::new();
            if matches!(
                freshness,
                WorkingCopyFreshness::WorkingCopyStale | WorkingCopyFreshness::SiblingOperation
            ) {
                checkpoint()?;
                let (seen, unnamed) = self.keep_folder(locked.as_mut(), &current).await?;
                left_out = too_large(seen);
                unexported = unnamed;
                locked.check_out(&current).await.map_err(unreadable)?;
                locked.finish(self.repo.op_id().clone()).await.map_err(unreadable)?;
            }
            Ok(JujutsuChanged {
                operation: self.operation(),
                commit: current.id().hex(),
                working_copy: current.id().hex(),
                left_out,
                unexported,
                parts: Vec::new(),
                conflicted: 0,
            })
        })
    }

    async fn keep_folder(
        &mut self,
        locked: &mut dyn LockedWorkingCopy,
        current: &Commit,
    ) -> Result<(SnapshotStats, Vec<String>), Error> {
        let git = self.visible_git()?;
        if let Some(git) = &git {
            git.require_idle()?;
        }
        let name = self.workspace.workspace_name().to_owned();
        let loader = self.workspace.repo_loader();
        let operation =
            loader.load_operation(locked.old_operation_id()).await.map_err(unreadable)?;
        let before = loader.load_at(&operation).await.map_err(unreadable)?;
        let seen = before
            .view()
            .get_wc_commit_id(&name)
            .ok_or_else(|| refused(JujutsuRefusal::Unreadable, NO_SEEN_COMMIT))?;
        let seen = self.commit(seen).await?;
        let (folder, stats) = self.snapshot(locked).await?;
        let mut transaction = self.repo.start_transaction();
        transaction.set_workspace_name(&name);
        let changed = transaction.repo_mut();
        if folder.tree_ids_and_labels() != seen.tree().tree_ids_and_labels() {
            changed
                .new_commit(seen.parent_ids().to_vec(), folder)
                .set_description(RECOVERED)
                .write()
                .await
                .map_err(unreadable)?;
        }
        let mut unexported = Vec::new();
        if git.is_some() {
            let root = self.workspace.workspace_root();
            git::reset_head(changed, &name, root, (Some(&seen), current))
                .await
                .map_err(unreadable)?;
            unexported = export_references(changed)?;
        }
        if transaction.repo().has_changes() {
            self.repo = transaction.commit(UPDATE_OPERATION).await.map_err(unreadable)?;
        }
        Ok((stats, unexported))
    }
}

fn require_free_folder(root: &Path) -> Result<(), Error> {
    if root.join(VISIBLE_GIT).is_file() {
        return Ok(());
    }
    let refusal = match std::fs::read_dir(root) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unreadable(error)),
        Ok(mut entries) => match entries.next() {
            None => return Ok(()),
            Some(_) => WorktreeAddRefusal::FolderInUse,
        },
    };
    Err(Error::WorktreeAddRefused { path: root.display().to_string(), reason: refusal })
}
