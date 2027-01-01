use std::io::{ErrorKind, Read as _};
use std::path::Path;

use jj_lib::commit::Commit;
use jj_lib::default_backend_factories::default_backend_factories;
use jj_lib::git::{self, GitRefKind};
use jj_lib::git_backend::GitBackend;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store::RefTarget;
use jj_lib::ref_name::{
    REMOTE_NAME_FOR_LOCAL_GIT_REPO, RefName, RemoteName, RemoteRefSymbol, WorkspaceNameBuf,
};
use jj_lib::repo::{MutableRepo, Repo as _};
use jj_lib::working_copy::{LockedWorkingCopy, SnapshotStats, UntrackedReason};
use jj_lib::workspace::WorkingCopyFreshness;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

use crate::beside_git::unreadable_git;
use crate::bookmarks::{JujutsuBookmarkChange, export_references, import_references};
use crate::history::HEAD_REVISION;
use crate::operations::{IMPORTED_HEAD, IMPORTED_REFERENCES, NEW_COMMIT, restore};
use crate::read::{contained, refused, unreadable};
use crate::references::REMOTE_BOOKMARKS;
use crate::repository::{at_latest_operation, loaded};
use crate::rewrite::{Arranged, JujutsuRewrite, conflicts_written};
use crate::settings::store_directory;
use crate::{Checkpoint, JujutsuRepository};

const INDEX_SEGMENTS: &str = "index/segments";
const INDEX_VERSION: u32 = 6;
const INDEX_OF_ANOTHER_VERSION: &str = "the commit index has another version";
const BEHIND: &str = "the working copy is behind the operation log";
pub(crate) const TRUNKS: [&str; 3] = ["main", "master", "trunk"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JujutsuChange {
    Describe { message: String },
    Commit { message: String, author: CommitIdentity },
    New { revision: String, bookmark: Option<String> },
    Edit { revision: String },
    Bookmark(JujutsuBookmarkChange),
    Undo { seen: String },
    Redo { seen: String },
    Rewrite(JujutsuRewrite),
    ForgetWorkspace { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuChanged {
    pub operation: String,
    pub commit: String,
    pub working_copy: String,
    pub left_out: Vec<String>,
    pub unexported: Vec<String>,
    pub parts: Vec<String>,
    pub conflicted: usize,
}

pub(crate) struct Applied {
    pub(crate) commit: Commit,
    pub(crate) description: String,
    pub(crate) parts: Vec<String>,
}

struct Written {
    commit: Commit,
    left_out: Vec<String>,
    unexported: Vec<String>,
    parts: Vec<String>,
    conflicted: usize,
}

impl Written {
    fn unchanged(commit: Commit, left_out: Vec<String>) -> Self {
        Self { commit, left_out, unexported: Vec::new(), parts: Vec::new(), conflicted: 0 }
    }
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
            let written = match outcome {
                Ok(written) => written,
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
                commit: written.commit.id().hex(),
                working_copy: working_copy.id().hex(),
                left_out: written.left_out,
                unexported: written.unexported,
                parts: written.parts,
                conflicted: written.conflicted,
            })
        })
    }

    pub(crate) async fn require_current(
        &self,
        locked: &dyn LockedWorkingCopy,
    ) -> Result<(), Error> {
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
    ) -> Result<Written, Error> {
        let git = self.visible_git()?;
        let beside_git = git.is_some();
        if let Some(git) = git {
            git.require_idle()?;
            self.take_over_git_head(locked).await?;
            self.take_over_git_references(|_, _| true).await?;
        }
        let (folder, seen) = self.snapshot(locked).await?;
        let left_out = too_large(seen);
        if let JujutsuChange::New { revision, .. } | JujutsuChange::Edit { revision } = change
            && let Err(refusal) = self.require_reachable(change, revision, &folder).await
        {
            let unrecorded = self.working_copy_commit().await?;
            locked.reset(&unrecorded).await.map_err(unreadable)?;
            return Err(refusal);
        }
        self.record_folder(folder, beside_git).await?;
        checkpoint()?;
        let current = self.working_copy_commit().await?;
        let name = self.workspace.workspace_name().to_owned();
        let target = match change {
            JujutsuChange::New { revision, .. } | JujutsuChange::Edit { revision } => {
                self.resolve(revision).await?
            }
            JujutsuChange::Bookmark(bookmark) => match bookmark.revision() {
                Some(revision) => self.resolve(revision).await?,
                None => current.clone(),
            },
            JujutsuChange::Describe { .. }
            | JujutsuChange::Commit { .. }
            | JujutsuChange::Rewrite(_)
            | JujutsuChange::Undo { .. }
            | JujutsuChange::Redo { .. }
            | JujutsuChange::ForgetWorkspace { .. } => current.clone(),
        };
        let restores = matches!(change, JujutsuChange::Undo { .. } | JujutsuChange::Redo { .. });
        let arranged = match change {
            JujutsuChange::Rewrite(rewrite) => self.arranged(rewrite).await?,
            JujutsuChange::New { .. }
            | JujutsuChange::Bookmark(_)
            | JujutsuChange::Undo { .. }
            | JujutsuChange::Redo { .. }
            | JujutsuChange::ForgetWorkspace { .. } => Arranged::default(),
            _ => {
                self.require_unpublished(&target).await?;
                Arranged::default()
            }
        };
        if matches!(change, JujutsuChange::Edit { .. }) && target.id() == current.id() {
            return Ok(Written::unchanged(current, left_out));
        }
        if matches!(change, JujutsuChange::New { .. } | JujutsuChange::Edit { .. }) {
            self.require_free_places(&current.tree(), &target.tree()).await?;
        }
        let mut transaction = self.repo.start_transaction();
        transaction.set_workspace_name(&name);
        let changed = transaction.repo_mut();
        let Applied { commit, description, parts } =
            apply(changed, change, &name, &target, &arranged, beside_git).await?;
        if restores {
            self.require_free_places(&current.tree(), &commit.tree()).await?;
        } else if !transaction.repo().has_changes() {
            return Ok(Written::unchanged(commit, left_out));
        }
        transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
        let mut conflicted = 0;
        if matches!(change, JujutsuChange::Rewrite(_)) {
            if let Some(id) = transaction.repo().view().get_wc_commit_id(&name) {
                let next = self.commit(id).await?;
                self.require_free_places(&current.tree(), &next.tree()).await?;
            }
            conflicted = conflicts_written(transaction.repo(), self.repo.view()).await?;
        }
        let unexported = if beside_git {
            self.hand_to_git(transaction.repo_mut(), &name, &current).await?
        } else {
            Vec::new()
        };
        self.repo = transaction.commit(description).await.map_err(unreadable)?;
        Ok(Written { commit, left_out, unexported, parts, conflicted })
    }

    pub(crate) async fn take_over_git_head(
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
        self.repo = transaction.commit(IMPORTED_HEAD).await.map_err(unreadable)?;
        Ok(())
    }

    async fn require_reachable(
        &self,
        change: &JujutsuChange,
        revision: &str,
        folder: &MergedTree,
    ) -> Result<(), Error> {
        let current = self.working_copy_commit().await?;
        let target = self.resolve(revision).await?;
        let index = self.repo.index();
        if index.is_ancestor(current.id(), target.id()).await.map_err(unreadable)? {
            return Ok(());
        }
        if matches!(change, JujutsuChange::Edit { .. }) {
            self.require_unpublished(&target).await?;
        }
        self.require_free_places(folder, &target.tree()).await
    }

    pub(crate) async fn record_folder(
        &mut self,
        tree: MergedTree,
        beside_git: bool,
    ) -> Result<(), Error> {
        let before = self.working_copy_commit().await?;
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

    pub(crate) async fn take_over_git_references(
        &mut self,
        wanted: impl Fn(GitRefKind, RemoteRefSymbol<'_>) -> bool,
    ) -> Result<(), Error> {
        let mut transaction = self.repo.start_transaction();
        import_references(transaction.repo_mut(), wanted).await?;
        if transaction.repo().has_changes() {
            transaction.repo_mut().rebase_descendants().await.map_err(unreadable)?;
            self.repo = transaction.commit(IMPORTED_REFERENCES).await.map_err(unreadable)?;
        }
        Ok(())
    }

    async fn hand_to_git(
        &self,
        changed: &mut MutableRepo,
        name: &WorkspaceNameBuf,
        before: &Commit,
    ) -> Result<Vec<String>, Error> {
        let now = match changed.view().get_wc_commit_id(name).cloned() {
            Some(id) => self.commit(&id).await?,
            None => return Ok(Vec::new()),
        };
        git::reset_head(changed, name, self.workspace.workspace_root(), (Some(before), &now))
            .await
            .map_err(unreadable)?;
        export_references(changed)
    }

    pub(crate) async fn require_unpublished(&self, commit: &Commit) -> Result<(), Error> {
        if self.is_published(commit).await? {
            return Err(refused(JujutsuRefusal::Published, commit.id().hex()));
        }
        Ok(())
    }

    pub(crate) async fn is_published(&self, commit: &Commit) -> Result<bool, Error> {
        let view = self.repo.view();
        let mut fixed = view.local_tags().map(|(_, target)| target).collect::<Vec<_>>();
        for (symbol, remote) in view.all_remote_bookmarks() {
            if symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO
                && (!remote.is_tracked()
                    || TRUNKS.contains(&symbol.name.as_str())
                    || self.is_default_branch(symbol)?)
            {
                fixed.push(&remote.target);
            }
        }
        for target in fixed {
            for id in target.present_adds() {
                let index = self.repo.index();
                if index.is_ancestor(commit.id(), id).await.map_err(unreadable)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn is_default_branch(&self, symbol: RemoteRefSymbol<'_>) -> Result<bool, Error> {
        let default = self.default_branch(symbol.remote)?;
        Ok(default.is_some_and(|default| default == symbol.name.as_str()))
    }

    pub(crate) fn default_branch(&self, remote: &RemoteName) -> Result<Option<String>, Error> {
        let Some(backend) = self.repo.store().backend_impl::<GitBackend>() else {
            return Ok(None);
        };
        let remote = format!("{REMOTE_BOOKMARKS}{}/", remote.as_str());
        let git = backend.git_repo();
        let head = git
            .try_find_reference(format!("{remote}{HEAD_REVISION}").as_str())
            .map_err(unreadable_git)?;
        Ok(head.and_then(|head| {
            let target = head.target();
            let name = std::str::from_utf8(target.try_name()?.as_bstr()).ok()?;
            name.strip_prefix(&remote).map(str::to_owned)
        }))
    }
}

async fn apply(
    changed: &mut MutableRepo,
    change: &JujutsuChange,
    name: &WorkspaceNameBuf,
    target: &Commit,
    arranged: &Arranged,
    beside_git: bool,
) -> Result<Applied, Error> {
    let short = target.id().hex();
    let (commit, description) = match change {
        JujutsuChange::Describe { message } => {
            let builder =
                changed.rewrite_commit(target).await.set_description(described(message, target));
            let commit = builder.write().await.map_err(unreadable)?;
            (commit, format!("describe commit {short}"))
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
            (commit, format!("commit {short}"))
        }
        JujutsuChange::New { bookmark, .. } => {
            if let Some(bookmark) = bookmark {
                let target = RefTarget::normal(target.id().clone());
                changed.set_local_bookmark_target(RefName::new(bookmark), target);
            }
            let commit = changed.check_out(name.clone(), target).await.map_err(unreadable)?;
            (commit, NEW_COMMIT.to_owned())
        }
        JujutsuChange::Edit { .. } => {
            changed.edit(name.clone(), target).await.map_err(unreadable)?;
            (target.clone(), format!("edit commit {short}"))
        }
        JujutsuChange::ForgetWorkspace { name } => {
            let forgotten = WorkspaceNameBuf::from(name.as_str());
            changed.remove_workspace(&forgotten).await.map_err(unreadable)?;
            (target.clone(), format!("forget workspace {name}"))
        }
        JujutsuChange::Bookmark(bookmark) => {
            (target.clone(), bookmark.apply(changed, target, beside_git).await?)
        }
        JujutsuChange::Rewrite(rewrite) => {
            return rewrite.apply(changed, arranged, name, target).await;
        }
        JujutsuChange::Undo { seen } | JujutsuChange::Redo { seen } => {
            let redo = matches!(change, JujutsuChange::Redo { .. });
            restore(changed, name, seen, redo).await?
        }
    };
    Ok(Applied { commit, description, parts: Vec::new() })
}

pub(crate) fn too_large(seen: SnapshotStats) -> Vec<String> {
    seen.untracked_paths
        .into_iter()
        .filter(|(_, reason)| matches!(reason, UntrackedReason::FileTooLarge { .. }))
        .map(|(path, _)| path.into_internal_string())
        .collect()
}

pub(crate) fn described(message: &str, before: &Commit) -> String {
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
        let path = segment.map_err(unreadable)?.path();
        if !path.is_file() {
            return Err(refused(JujutsuRefusal::Unreadable, path.display().to_string()));
        }
        std::fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut version))
            .map_err(unreadable)?;
        if u32::from_le_bytes(version) != INDEX_VERSION {
            return Err(refused(JujutsuRefusal::OtherIndex, INDEX_OF_ANOTHER_VERSION));
        }
    }
    Ok(())
}
