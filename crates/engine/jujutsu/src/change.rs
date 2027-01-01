use std::collections::HashMap;
use std::io::{ErrorKind, Read as _};
use std::path::Path;

use jj_lib::commit::Commit;
use jj_lib::default_backend_factories::default_backend_factories;
use jj_lib::git::{self, GitImportOptions};
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, WorkspaceNameBuf};
use jj_lib::repo::{MutableRepo, Repo as _};
use jj_lib::working_copy::LockedWorkingCopy;
use jj_lib::workspace::WorkingCopyFreshness;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

use crate::read::{contained, refused, unreadable};
use crate::repository::{at_latest_operation, loaded};
use crate::settings::store_directory;
use crate::{Checkpoint, JujutsuRepository};

const INDEX_SEGMENTS: &str = "index/segments";
const INDEX_VERSION: u32 = 6;
const INDEX_OF_ANOTHER_VERSION: &str = "the commit index has another version";
const BEHIND: &str = "the working copy is behind the operation log";
const TRUNKS: [&str; 3] = ["main", "master", "trunk"];
const VISIBLE_GIT: &str = ".git";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JujutsuChange {
    Describe { message: String },
    Commit { message: String, author: CommitIdentity },
    New { revision: String },
    Edit { revision: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuChanged {
    pub operation: String,
    pub commit: String,
    pub working_copy: String,
}

struct Applied {
    commit: Commit,
    description: String,
}

impl JujutsuRepository {
    pub fn open_to_write(root: &Path, otherwise: Option<&CommitIdentity>) -> Result<Self, Error> {
        require_known_index(root)?;
        let factories = default_backend_factories();
        contained(async {
            let workspace = loaded(root, otherwise, &factories)?;
            let repo = at_latest_operation(&workspace).await?;
            Ok(Self { workspace, repo })
        })
    }

    pub fn change(
        mut self,
        change: &JujutsuChange,
        checkpoint: Checkpoint<'_>,
    ) -> Result<JujutsuChanged, Error> {
        contained(async {
            let mut locked =
                self.workspace.working_copy().start_mutation().await.map_err(unreadable)?;
            self.repo = at_latest_operation(&self.workspace).await?;
            self.require_current(locked.as_ref()).await?;
            checkpoint()?;
            let outcome = self.changed(locked.as_mut(), change, checkpoint).await;
            let operation = self.repo.op_id().clone();
            let commit = match outcome {
                Ok(commit) => commit,
                Err(error) => {
                    locked.finish(operation).await.map_err(unreadable)?;
                    return Err(error);
                }
            };
            let working_copy = self.working_copy_commit().await?;
            locked.check_out(&working_copy).await.map_err(unreadable)?;
            locked.finish(operation).await.map_err(unreadable)?;
            Ok(JujutsuChanged {
                operation: self.operation(),
                commit: commit.id().hex(),
                working_copy: working_copy.id().hex(),
            })
        })
    }

    async fn require_current(&self, locked: &dyn LockedWorkingCopy) -> Result<(), Error> {
        let commit = self.working_copy_commit().await?;
        match WorkingCopyFreshness::check_stale(locked, &commit, &self.repo)
            .await
            .map_err(unreadable)?
        {
            WorkingCopyFreshness::Fresh => Ok(()),
            WorkingCopyFreshness::Updated(_)
            | WorkingCopyFreshness::WorkingCopyStale
            | WorkingCopyFreshness::SiblingOperation => {
                Err(refused(JujutsuRefusal::StaleWorkingCopy, BEHIND))
            }
        }
    }

    async fn changed(
        &mut self,
        locked: &mut dyn LockedWorkingCopy,
        change: &JujutsuChange,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Commit, Error> {
        let beside_git = self.is_beside_git()?;
        if beside_git {
            self.take_over_git_head(locked).await?;
        }
        self.record_folder(locked, beside_git).await?;
        if beside_git {
            self.take_over_git_references().await?;
        }
        checkpoint()?;
        let current = self.working_copy_commit().await?;
        let name = self.workspace.workspace_name().to_owned();
        let target = match change {
            JujutsuChange::New { revision } | JujutsuChange::Edit { revision } => {
                self.resolve(revision).await?
            }
            JujutsuChange::Describe { .. } | JujutsuChange::Commit { .. } => current.clone(),
        };
        if !matches!(change, JujutsuChange::New { .. }) {
            self.require_unpublished(&target).await?;
        }
        if matches!(change, JujutsuChange::Edit { .. }) && target.id() == current.id() {
            return Ok(current);
        }
        let mut transaction = self.repo.start_transaction();
        transaction.set_workspace_name(&name);
        let applied = apply(transaction.repo_mut(), change, &name, &target).await?;
        transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
        if beside_git {
            self.hand_to_git(transaction.repo_mut(), &name, &current).await?;
        }
        self.repo = transaction.commit(applied.description).await.map_err(unreadable)?;
        Ok(applied.commit)
    }

    fn is_beside_git(&self) -> Result<bool, Error> {
        let git = self.workspace.workspace_root().join(VISIBLE_GIT);
        if !git.exists() {
            return Ok(false);
        }
        self.keeps_commits_in(&git.canonicalize().map_err(unreadable)?)
    }

    async fn take_over_git_head(
        &mut self,
        locked: &mut dyn LockedWorkingCopy,
    ) -> Result<(), Error> {
        let name = self.workspace.workspace_name().to_owned();
        let mut transaction = self.repo.start_transaction();
        git::import_head(transaction.repo_mut(), &name, self.workspace.workspace_root())
            .await
            .map_err(unreadable)?;
        if !transaction.repo().has_changes() {
            return Ok(());
        }
        let head = transaction.repo().view().git_head(&name).as_normal().cloned();
        if let Some(head) = head {
            let commit = self.commit(&head).await?;
            let working_copy =
                transaction.repo_mut().check_out(name, &commit).await.map_err(unreadable)?;
            transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
            locked.reset(&working_copy).await.map_err(unreadable)?;
        }
        self.repo = transaction.commit("import git head").await.map_err(unreadable)?;
        Ok(())
    }

    async fn record_folder(
        &mut self,
        locked: &mut dyn LockedWorkingCopy,
        beside_git: bool,
    ) -> Result<(), Error> {
        let before = self.working_copy_commit().await?;
        let (tree, _) = self.snapshot(locked).await?;
        if tree.tree_ids_and_labels() == before.tree().tree_ids_and_labels() {
            return Ok(());
        }
        let name = self.workspace.workspace_name().to_owned();
        let published = self.is_published(&before).await?;
        let mut transaction = self.repo.start_transaction();
        transaction.set_is_snapshot(true);
        transaction.set_workspace_name(&name);
        let changed = transaction.repo_mut();
        let commit = if published {
            changed.new_commit(vec![before.id().clone()], tree).write().await
        } else {
            changed.rewrite_commit(&before).await.set_tree(tree).write().await
        }
        .map_err(unreadable)?;
        changed.set_wc_commit(name, commit.id().clone()).map_err(unreadable)?;
        changed.rebase_descendants().await.map_err(unreadable)?;
        if beside_git {
            git::export_refs(changed).map_err(unreadable)?;
        }
        self.repo = transaction.commit("snapshot working copy").await.map_err(unreadable)?;
        Ok(())
    }

    async fn take_over_git_references(&mut self) -> Result<(), Error> {
        let options = GitImportOptions {
            abandon_unreachable_commits: false,
            record_synthetic_predecessors: false,
            remote_auto_track_bookmarks: HashMap::new(),
        };
        let mut transaction = self.repo.start_transaction();
        git::import_refs(transaction.repo_mut(), &options).await.map_err(unreadable)?;
        if transaction.repo().has_changes() {
            transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
            self.repo = transaction.commit("import git refs").await.map_err(unreadable)?;
        }
        Ok(())
    }

    async fn hand_to_git(
        &self,
        changed: &mut MutableRepo,
        name: &WorkspaceNameBuf,
        before: &Commit,
    ) -> Result<(), Error> {
        let now = match changed.view().get_wc_commit_id(name).cloned() {
            Some(id) => self.commit(&id).await?,
            None => return Ok(()),
        };
        git::reset_head(changed, name, self.workspace.workspace_root(), (Some(before), &now))
            .await
            .map_err(unreadable)?;
        git::export_refs(changed).map_err(unreadable)?;
        Ok(())
    }

    async fn require_unpublished(&self, commit: &Commit) -> Result<(), Error> {
        if self.is_published(commit).await? {
            return Err(refused(JujutsuRefusal::Published, commit.id().hex()));
        }
        Ok(())
    }

    async fn is_published(&self, commit: &Commit) -> Result<bool, Error> {
        let view = self.repo.view();
        let tags = view.local_tags().map(|(_, target)| target);
        let others = view.all_remote_bookmarks().filter(|(symbol, remote)| {
            symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO
                && (!remote.is_tracked() || TRUNKS.contains(&symbol.name.as_str()))
        });
        for target in tags.chain(others.map(|(_, remote)| &remote.target)) {
            for id in target.present_adds() {
                let index = self.repo.index();
                if index.is_ancestor(commit.id(), id).await.map_err(unreadable)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

async fn apply(
    changed: &mut MutableRepo,
    change: &JujutsuChange,
    name: &WorkspaceNameBuf,
    target: &Commit,
) -> Result<Applied, Error> {
    let short = target.id().hex();
    Ok(match change {
        JujutsuChange::Describe { message } => {
            let builder =
                changed.rewrite_commit(target).await.set_description(described(message, target));
            let commit = builder.write().await.map_err(unreadable)?;
            Applied { commit, description: format!("describe commit {short}") }
        }
        JujutsuChange::Commit { message, author } => {
            let mut signature = target.author().clone();
            signature.name.clone_from(&author.name);
            signature.email.clone_from(&author.email);
            let builder = changed
                .rewrite_commit(target)
                .await
                .set_description(described(message, target))
                .set_author(signature);
            let commit = builder.write().await.map_err(unreadable)?;
            changed.rebase_descendants().await.map_err(unreadable)?;
            changed.check_out(name.clone(), &commit).await.map_err(unreadable)?;
            Applied { commit, description: format!("commit {short}") }
        }
        JujutsuChange::New { .. } => Applied {
            commit: changed.check_out(name.clone(), target).await.map_err(unreadable)?,
            description: "new empty commit".to_owned(),
        },
        JujutsuChange::Edit { .. } => {
            changed.edit(name.clone(), target).await.map_err(unreadable)?;
            Applied { commit: target.clone(), description: format!("edit commit {short}") }
        }
    })
}

fn described(message: &str, before: &Commit) -> String {
    let message = message.trim_end();
    if message.is_empty() {
        return before.description().to_owned();
    }
    format!("{message}\n")
}

fn require_known_index(root: &Path) -> Result<(), Error> {
    let segments = match std::fs::read_dir(store_directory(root)?.join(INDEX_SEGMENTS)) {
        Ok(segments) => segments,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unreadable(error)),
    };
    for segment in segments {
        let mut version = [0; size_of::<u32>()];
        std::fs::File::open(segment.map_err(unreadable)?.path())
            .and_then(|mut file| file.read_exact(&mut version))
            .map_err(unreadable)?;
        if u32::from_le_bytes(version) != INDEX_VERSION {
            return Err(refused(JujutsuRefusal::OtherIndex, INDEX_OF_ANOTHER_VERSION));
        }
    }
    Ok(())
}
