use std::path::PathBuf;

use jj_lib::backend::{CommitId, TreeId};
use jj_lib::git_backend::{GitBackend, GitRepoAtWorkdirError};
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::GitRefName;
use jj_lib::repo::Repo as _;
use shared_errors::{Error, JujutsuRefusal};

use crate::JujutsuRepository;
use crate::read::{refused, unreadable};

const VISIBLE_GIT: &str = ".git";
const NO_GIT_STORE: &str = "the commits are not kept in Git";
const PAUSED: [(&str, &str); 7] = [
    ("rebase-merge", "rebase"),
    ("rebase-apply", "rebase"),
    ("MERGE_HEAD", "merge"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer/todo", "cherry-pick or revert"),
    ("BISECT_LOG", "bisect"),
];

pub(crate) struct VisibleGit {
    directory: PathBuf,
    head: Option<CommitId>,
}

impl VisibleGit {
    pub(crate) fn require_idle(&self) -> Result<(), Error> {
        for (mark, action) in PAUSED {
            if self.directory.join(mark).try_exists().map_err(unreadable)? {
                return Err(refused(JujutsuRefusal::GitPaused, action));
            }
        }
        Ok(())
    }
}

impl JujutsuRepository {
    pub(crate) fn visible_git(&self) -> Result<Option<VisibleGit>, Error> {
        let root = self.workspace.workspace_root();
        let Some(backend) = self.repo.store().backend_impl::<GitBackend>() else {
            return Ok(None);
        };
        if !root.join(VISIBLE_GIT).exists() {
            return Ok(None);
        }
        let git = match backend.open_git_repo_at_workdir(root) {
            Ok(git) => git,
            Err(GitRepoAtWorkdirError::Unrelated { .. }) => return Ok(None),
            Err(error) => return Err(unreadable(error)),
        };
        let head = git
            .head()
            .and_then(|head| head.try_into_peeled_id())
            .map_err(unreadable_git)?
            .map(|id| CommitId::from_bytes(id.as_bytes()));
        Ok(Some(VisibleGit { directory: git.path().to_owned(), head }))
    }

    pub fn moved_git_head(&self) -> Result<Option<String>, Error> {
        Ok(self.unseen_git_head()?.map(|id| id.hex()))
    }

    pub(crate) fn unseen_git_head(&self) -> Result<Option<CommitId>, Error> {
        let Some(head) = self.visible_git()?.and_then(|git| git.head) else {
            return Ok(None);
        };
        let seen = self.repo.view().git_head(self.workspace.workspace_name()).as_normal();
        Ok((seen != Some(&head)).then_some(head))
    }

    pub(crate) fn moved_in_git(&self, reference: &str) -> Result<bool, Error> {
        let Some(seen) = self.repo.view().get_git_ref(GitRefName::new(reference)).as_normal()
        else {
            return Ok(false);
        };
        let Some(backend) = self.repo.store().backend_impl::<GitBackend>() else {
            return Ok(false);
        };
        let git = backend.git_repo();
        let found = git.try_find_reference(reference).map_err(unreadable_git)?;
        let now = found.as_ref().and_then(|found| {
            found.target().try_id().map(|id| CommitId::from_bytes(id.as_bytes()))
        });
        Ok(now.as_ref() != Some(seen))
    }

    pub(crate) async fn tree_at(&self, commit: &CommitId) -> Result<MergedTree, Error> {
        if self.repo.index().has_id(commit).await.map_err(unreadable)? {
            return Ok(self.commit(commit).await?.tree());
        }
        let store = self.repo.store();
        let backend = store
            .backend_impl::<GitBackend>()
            .ok_or_else(|| refused(JujutsuRefusal::Unreadable, NO_GIT_STORE))?;
        let git = backend.git_repo();
        let mut id = git.object_hash().null();
        id.as_mut_slice().copy_from_slice(commit.as_bytes());
        let found = git.find_commit(id).map_err(unreadable_git)?;
        let tree = found.tree_id().map_err(unreadable_git)?;
        Ok(MergedTree::resolved(store.clone(), TreeId::from_bytes(tree.as_bytes())))
    }
}

pub(crate) fn unreadable_git(error: impl std::fmt::Display) -> Error {
    refused(JujutsuRefusal::Unreadable, error.to_string())
}
