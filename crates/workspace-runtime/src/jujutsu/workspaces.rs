use std::path::Path;

use engine_git::{GitEnvironmentPolicy, WorktreePlacement};
use engine_jujutsu::{Checkpoint, JujutsuRepository, JujutsuWorkspace, WORKING_COPY_REVISION};
use shared_errors::{Error, WorktreeAddRefusal};
use shared_types::{
    CheckoutOutcome, RepositoryStatus, Worktree, WorktreeState, WorktreeUnavailableReason,
};

use super::{LOCAL_BRANCHES, path_of};
use crate::lease_gate::repository_str;
use crate::mutations::{MutationOperation, MutationResult};
use crate::repository_scope::RepositoryAdmission;

struct NewWorkspace<'a> {
    name: &'a str,
    folder: &'a str,
    revision: &'a str,
    bookmark: Option<&'a str>,
    placement: WorktreePlacement,
}

struct Target<'a> {
    admission: &'a RepositoryAdmission,
    environment: GitEnvironmentPolicy,
    checkpoint: Checkpoint<'a>,
}

pub(super) fn write(
    admission: &RepositoryAdmission,
    operation: &MutationOperation,
    environment: GitEnvironmentPolicy,
    checkpoint: Checkpoint<'_>,
) -> Result<Option<MutationResult>, Error> {
    let target = Target { admission, environment, checkpoint };
    Ok(Some(match operation {
        MutationOperation::AddWorktree { name, worktree_path, branch_name, placement } => {
            let revision = format!("{LOCAL_BRANCHES}{branch_name}");
            MutationResult::AddWorktree(target.add(NewWorkspace {
                name,
                folder: worktree_path,
                revision: &revision,
                bookmark: None,
                placement: *placement,
            })?)
        }
        MutationOperation::AddWorktreeFromStart {
            name,
            worktree_path,
            branch_name,
            start_point,
            force_branch: false,
            placement,
        } => MutationResult::AddWorktreeFromStart(target.add(NewWorkspace {
            name,
            folder: worktree_path,
            revision: start_point,
            bookmark: Some(branch_name),
            placement: *placement,
        })?),
        MutationOperation::AddWorktreeAtRevision {
            name,
            worktree_path,
            start_point,
            placement,
        } => MutationResult::AddWorktreeAtRevision(target.add(NewWorkspace {
            name,
            folder: worktree_path,
            revision: start_point,
            bookmark: None,
            placement: *placement,
        })?),
        MutationOperation::AddDetachedWorktree { name, worktree_path, commit_oid, placement } => {
            MutationResult::AddDetachedWorktree(target.add(NewWorkspace {
                name,
                folder: worktree_path,
                revision: commit_oid,
                bookmark: None,
                placement: *placement,
            })?)
        }
        MutationOperation::RemoveWorktreeRegistration { worktree_path } => {
            MutationResult::RemoveWorktree(target.forget(Path::new(worktree_path))?)
        }
        MutationOperation::Checkout { request } if request.target == WORKING_COPY_REVISION => {
            let updated = target.open()?.update_stale(checkpoint)?;
            MutationResult::Checkout(CheckoutOutcome {
                head_oid: Some(updated.working_copy),
                branch_name: None,
                refusal_reason: None,
            })
        }
        _ => return Ok(None),
    }))
}

impl Target<'_> {
    fn open(&self) -> Result<JujutsuRepository, Error> {
        let identity =
            engine_git::get_commit_identity(repository_str(self.admission)?, self.environment)?;
        JujutsuRepository::open_to_write(self.admission.canonical(), identity.as_ref())
    }

    fn add(&self, new: NewWorkspace<'_>) -> Result<WorktreeState, Error> {
        let main = repository_str(self.admission)?;
        let destination = self.admission.canonical().join(new.folder);
        let refused =
            |reason| Error::WorktreeAddRefused { path: destination.display().to_string(), reason };
        if destination
            .try_exists()
            .map_err(|error| refused(WorktreeAddRefusal::Failed(error.to_string())))?
        {
            return Err(refused(WorktreeAddRefusal::FolderInUse));
        }
        let start = engine_git::resolve_revision(main, new.revision)?;
        let state = engine_git::add_detached_worktree(
            main,
            new.name,
            new.folder,
            &start,
            new.placement,
            self.environment,
        )?;
        let folder = &state.worktree.path;
        let added = self.open().and_then(|repository| {
            repository.add_workspace(
                new.name,
                Path::new(folder),
                &start,
                new.bookmark,
                self.checkpoint,
            )
        });
        match added {
            Ok(()) => Ok(state),
            Err(error) => {
                take_back(main, folder)?;
                Err(error)
            }
        }
    }

    fn forget(&self, folder: &Path) -> Result<WorktreeState, Error> {
        let forgotten = self.open()?.forget_workspace(folder, self.checkpoint)?;
        let worktree = worktree_of(forgotten)?;
        Ok(WorktreeState {
            cleanup_recovery: Vec::new(),
            status: RepositoryStatus {
                head: None,
                head_sha: worktree.head_oid.clone(),
                detached: false,
                merge_state: None,
                jujutsu: true,
                lore: false,
                stale: false,
                entries: Vec::new(),
            },
            worktree,
        })
    }
}

fn take_back(main: &str, folder: &str) -> Result<(), Error> {
    let mut staged = None;
    engine_git::stage_worktree_removal(main, folder, 0, None, &mut staged)?;
    match staged {
        Some(removal) => removal.delete(),
        None => Ok(()),
    }
}

pub(super) fn listed(repository: &JujutsuRepository) -> Result<Vec<Worktree>, Error> {
    repository.workspaces()?.into_iter().map(worktree_of).collect()
}

fn worktree_of(workspace: JujutsuWorkspace) -> Result<Worktree, Error> {
    let unavailable_reason = match workspace.path.try_exists() {
        Ok(true) => None,
        Ok(false) => Some(WorktreeUnavailableReason::Missing),
        Err(_) => Some(WorktreeUnavailableReason::PermissionDenied),
    };
    Ok(Worktree {
        path: path_of(&workspace.path)?.to_owned(),
        branch_name: None,
        head_oid: Some(workspace.commit),
        locked: false,
        lock_reason: None,
        prunable: unavailable_reason.is_some(),
        is_current: workspace.current,
        unavailable_reason,
    })
}
