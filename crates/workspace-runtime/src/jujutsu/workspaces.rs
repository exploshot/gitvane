use std::path::Path;

use engine_git::{GitEnvironmentPolicy, StagedPathOutcome, StagedPathStatus, WorktreePlacement};
use engine_jujutsu::{
    Checkpoint, JujutsuRemovalSteps, JujutsuRepository, JujutsuWorkspace, WORKING_COPY_REVISION,
};
use shared_errors::{Error, JujutsuRefusal, WorktreeAddRefusal};
use shared_types::{
    CheckoutOutcome, RepositoryStatus, Worktree, WorktreeState, WorktreeUnavailableReason,
};

use super::{LOCAL_BRANCHES, path_of};
use crate::lease_gate::repository_str;
use crate::mutations::{MutationOperation, MutationResult};
use crate::repository_scope::RepositoryAdmission;

const GITLINK: &str = ".git";
const NAMED: &str = ", ";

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
        MutationOperation::PruneWorktrees { abandon_cleanup: None } => {
            let repository = target.open()?;
            let leftovers = repository.recover_removals(checkpoint)?;
            let listed = repository.workspaces()?.into_iter().map(|workspace| workspace.path);
            let kept: Vec<_> = listed.collect();
            let main = repository_str(admission)?;
            let mut pruned = engine_git::prune_worktrees_keeping(main, &kept)?;
            for leftover in leftovers {
                let path = path_of(&leftover.path)?.to_owned();
                let status = if leftover.deleted {
                    pruned.recovered_staged_paths.push(path.clone());
                    StagedPathStatus::Completed
                } else {
                    pruned.unrecovered_staged_paths.push(path.clone());
                    StagedPathStatus::RequiresAttention
                };
                let outcome = StagedPathOutcome { path, status, reason: None };
                pruned.staged_path_outcomes.push(outcome);
            }
            MutationResult::PruneWorktrees(pruned)
        }
        MutationOperation::Checkout { request } if request.target == WORKING_COPY_REVISION => {
            let repository = target.open()?;
            let conflicted = !repository.is_one_plain_change()?;
            require_nothing_staged(repository_str(admission)?, conflicted)?;
            let updated = repository.update_stale(checkpoint)?;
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
        let main = repository_str(self.admission)?;
        let repository = self.open()?;
        repository.restore_removals()?;
        let Some(workspace) = repository.removable_workspace(folder)? else {
            let folder = path_of(folder)?;
            return match removal {
                Removal::Folder => take_back(main, folder),
                Removal::Registration => {
                    Err(Error::WorktreeNotAWorkingTree { worktree_path: folder.to_owned() })
                }
            };
        };
        let path = path_of(&workspace.path)?.to_owned();
        let absolute = workspace.path.is_absolute();
        let present = absolute
            && workspace
                .path
                .try_exists()
                .map_err(|error| refusal(JujutsuRefusal::Unreadable, &error.to_string()))?;
        if present && removal == Removal::Folder {
            let require = |conflicted: bool| -> Result<Vec<String>, Error> {
                engine_git::require_removable_registration(main, &path)?;
                if workspace.path.join(GITLINK).is_file() {
                    return require_nothing_staged(&path, conflicted);
                }
                Ok(Vec::new())
            };
            let dropped = || unregister(main, &path);
            let steps = JujutsuRemovalSteps {
                require: &require,
                unregister: &dropped,
                checkpoint: self.checkpoint,
            };
            repository.remove_workspace(self.open_at(&workspace.path)?, &workspace, &steps)?;
        } else if absolute && !present {
            engine_git::require_removable_registration(main, &path)?;
            repository.forget_workspace(&workspace.name, self.checkpoint)?;
            unregister(main, &path)?;
        } else {
            repository.forget_workspace(&workspace.name, self.checkpoint)?;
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

fn require_nothing_staged(folder: &str, conflicted: bool) -> Result<Vec<String>, Error> {
    let staged = engine_git::staged_worktree_paths(folder, conflicted)?;
    if staged.only_staged.is_empty() {
        return Ok(staged.added);
    }
    Err(refusal(JujutsuRefusal::Unrecorded, &staged.only_staged.join(NAMED)))
}

fn unregister(main: &str, folder: &str) -> Result<(), Error> {
    match take_back(main, folder) {
        Ok(_) | Err(Error::WorktreeNotAWorkingTree { .. }) => Ok(()),
        Err(error) => Err(error),
    }
}

fn refusal(refusal: JujutsuRefusal, detail: &str) -> Error {
    Error::Jujutsu { refusal, detail: detail.to_owned() }
}

fn take_back(main: &str, folder: &str) -> Result<WorktreeState, Error> {
    let mut staged = None;
    let state = engine_git::stage_worktree_removal(main, folder, 0, None, &mut staged)?;
    if let Some(removal) = staged {
        removal.delete()?;
    }
    Ok(state)
}

pub(super) fn listed(repository: &JujutsuRepository) -> Result<Vec<Worktree>, Error> {
    repository.workspaces()?.into_iter().map(worktree_of).collect()
}

fn worktree_of(workspace: JujutsuWorkspace) -> Result<Worktree, Error> {
    let found = match workspace.path.is_absolute() {
        true => workspace.path.try_exists(),
        false => Ok(false),
    };
    let unavailable_reason = match found {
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
