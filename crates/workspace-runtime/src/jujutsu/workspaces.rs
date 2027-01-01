use std::path::Path;

use engine_git::{GitEnvironmentPolicy, WorktreePlacement};
use engine_jujutsu::{Checkpoint, JujutsuRepository, JujutsuWorkspace, WORKING_COPY_REVISION};
use shared_errors::{Error, JujutsuRefusal, WorktreeAddRefusal};
use shared_types::{
    CheckoutOutcome, RepositoryStatus, Worktree, WorktreeState, WorktreeUnavailableReason,
};

use super::{LOCAL_BRANCHES, path_of};
use crate::lease_gate::repository_str;
use crate::mutations::{MutationOperation, MutationResult};
use crate::repository_scope::RepositoryAdmission;

const GITLINK: &str = ".git";
const REMOVE_OPERATION: &str = "remove workspace";

struct NewWorkspace<'a> {
    name: &'a str,
    folder: &'a str,
    revision: &'a str,
    bookmark: Option<&'a str>,
    placement: WorktreePlacement,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Removal {
    Folder,
    Registration,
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
        MutationOperation::RemoveWorktree { worktree_path, .. } => {
            let folder = Path::new(worktree_path);
            MutationResult::RemoveWorktree(target.remove(folder, Removal::Folder)?)
        }
        MutationOperation::RemoveWorktreeRegistration { worktree_path } => {
            let folder = Path::new(worktree_path);
            MutationResult::RemoveWorktree(target.remove(folder, Removal::Registration)?)
        }
        MutationOperation::AddWorktreeFromStart { force_branch: true, branch_name, .. } => {
            return Err(refusal(JujutsuRefusal::ForcedBranch, branch_name));
        }
        MutationOperation::PruneWorktrees { .. } => {
            return Err(refusal(JujutsuRefusal::PruneWorkspaces, WORKING_COPY_REVISION));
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
        self.open_at(self.admission.canonical())
    }

    fn open_at(&self, root: &Path) -> Result<JujutsuRepository, Error> {
        let identity =
            engine_git::get_commit_identity(repository_str(self.admission)?, self.environment)?;
        JujutsuRepository::open_to_write(root, identity.as_ref())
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

    fn remove(&self, folder: &Path, removal: Removal) -> Result<WorktreeState, Error> {
        let workspace = self.open()?.removable_workspace(folder)?;
        let path = path_of(&workspace.path)?.to_owned();
        let present = workspace
            .path
            .try_exists()
            .map_err(|error| refusal(JujutsuRefusal::Unreadable, &error.to_string()))?;
        let delete = present && removal == Removal::Folder;
        let mut staged = None;
        if delete {
            self.open_at(&workspace.path)?.record_changes(self.checkpoint)?;
        }
        if delete && workspace.path.join(GITLINK).is_file() || !present {
            let main = repository_str(self.admission)?;
            match engine_git::stage_recorded_worktree_removal(main, &path, &mut staged) {
                Ok(_) => {}
                Err(Error::WorktreeNotAWorkingTree { .. }) if !present => {}
                Err(error) => return Err(error),
            }
        } else if delete {
            engine_jujutsu::require_no_inner_repository(&workspace.path)?;
        }
        self.open()?.forget_workspace(&workspace.name, self.checkpoint)?;
        match staged {
            Some(staged) => staged.delete()?,
            None if delete => std::fs::remove_dir_all(&workspace.path).map_err(|error| {
                let detail = format!("{path}: {error}");
                Error::Worktree { operation: REMOVE_OPERATION, detail }
            })?,
            None => {}
        }
        let worktree = worktree_of(workspace)?;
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

fn refusal(refusal: JujutsuRefusal, detail: &str) -> Error {
    Error::Jujutsu { refusal, detail: detail.to_owned() }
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
