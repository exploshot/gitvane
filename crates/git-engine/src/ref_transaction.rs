use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use git2::{Error, ErrorCode, Oid, Reflog, Repository, Signature, Transaction};

use crate::{
    GitEnvironmentPolicy, pre_push_hook::run_hook, repository::git_err,
    validation::repository_zero_oid,
};
use shared_errors::Error as SharedError;
use shared_types::{PushWarning, RefTransactionWarning};

const HOOK: &str = "reference-transaction";
const PREPARING: &str = "preparing";
const PREPARED: &str = "prepared";
const COMMITTED: &str = "committed";
const ABORTED: &str = "aborted";
const CHANGED: &str = "reference changed while preparing transaction";
const SYMBOLIC_UPDATE: &str = "expected a direct reference or an absent reference";
const WORKTREES: &str = "worktrees";
const HEAD_FILE: &str = "HEAD";
const GITDIR_FILE: &str = "gitdir";
const CHECKED_OUT: &str = "find checked out branches";
const SYMBOLIC_PREFIX: &str = "ref: ";
const UNLOCKED: &str = "reference must be locked before staging an update";

pub(crate) struct RefTransaction<'repo> {
    repo: &'repo Repository,
    operation: &'static str,
    zero: Oid,
    inner: Transaction<'repo>,
    environment: GitEnvironmentPolicy,
    changes: BTreeMap<String, (Oid, Option<Oid>)>,
    reflogs: BTreeSet<String>,
    head_branch: Option<String>,
    prepared: bool,
    warnings: Vec<RefTransactionWarning>,
}

impl<'repo> RefTransaction<'repo> {
    pub(crate) fn lock_ref(&mut self, name: &str) -> Result<(), SharedError> {
        self.inner.lock_ref(name).map_err(|error| git_err(self.operation, error))?;
        let old = match self.repo.refname_to_id(name) {
            Ok(oid) => oid,
            Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
                self.zero
            }
            Err(error) => return Err(git_err(self.operation, error)),
        };
        self.changes.insert(name.to_owned(), (old, None));
        Ok(())
    }

    pub(crate) fn set_target(
        &mut self,
        name: &str,
        target: Oid,
        signature: Option<&Signature<'_>>,
        message: impl AsRef<[u8]>,
    ) -> Result<(), SharedError> {
        self.inner
            .set_target(name, target, signature, message)
            .map_err(|error| git_err(self.operation, error))?;
        self.stage(name, target)
    }

    pub(crate) fn locked_target(&self, name: &str) -> Result<Option<Oid>, SharedError> {
        let locked = self
            .changes
            .get(name)
            .ok_or_else(|| git_err(self.operation, Error::from_str(UNLOCKED)))?
            .0;
        Ok((!locked.is_zero()).then_some(locked))
    }

    pub(crate) fn set_symbolic_target(
        &mut self,
        name: &str,
        target: &str,
        signature: Option<&Signature<'_>>,
        message: impl AsRef<[u8]>,
    ) -> Result<(), SharedError> {
        self.inner
            .set_symbolic_target(name, target, signature, message)
            .map_err(|error| git_err(self.operation, error))?;
        let oid = match self.changes.get(target).and_then(|(_, new)| *new) {
            Some(oid) => {
                if name == HEAD_FILE {
                    self.head_branch = Some(target.to_owned());
                }
                oid
            }
            None => match self.repo.refname_to_id(target) {
                Ok(oid) => oid,
                Err(error)
                    if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) =>
                {
                    self.zero
                }
                Err(error) => return Err(git_err(self.operation, error)),
            },
        };
        self.stage(name, oid)
    }

    pub(crate) fn remove(&mut self, name: &str) -> Result<(), SharedError> {
        self.inner.remove(name).map_err(|error| git_err(self.operation, error))?;
        self.stage(name, self.zero)
    }

    fn stage(&mut self, name: &str, target: Oid) -> Result<(), SharedError> {
        self.changes
            .get_mut(name)
            .ok_or_else(|| git_err(self.operation, Error::from_str(UNLOCKED)))?
            .1 = Some(target);
        Ok(())
    }

    pub(crate) fn set_reflog(&mut self, name: &str, reflog: Reflog<'_>) -> Result<(), SharedError> {
        self.inner.set_reflog(name, reflog).map_err(|error| git_err(self.operation, error))?;
        self.reflogs.insert(name.to_owned());
        Ok(())
    }

    // see NGG-4248
    fn hook(
        &self,
        preparing: bool,
    ) -> impl Fn(&'static str) -> Result<Option<PushWarning>, SharedError> + use<'repo> {
        let (repo, environment) = (self.repo, self.environment);
        let input: String = self
            .changes
            .iter()
            .filter(|(name, _)| match self.head_branch.as_deref() {
                Some(branch) => name.as_str() != if preparing { branch } else { HEAD_FILE },
                None => true,
            })
            .filter_map(|(name, (old, new))| new.map(|new| format!("{old} {new} {name}\n")))
            .collect();
        move |state| {
            if input.is_empty() {
                return Ok(None);
            }
            run_hook(repo, environment, HOOK, &[state], &input, false, |stderr| {
                SharedError::ReferenceTransactionHookRejected { stderr }
            })
        }
    }

    pub(crate) fn prepare(mut self) -> Result<Self, SharedError> {
        if self.prepared {
            return Ok(self);
        }
        let preparing = self.hook(true);
        if let Err(error) = preparing(PREPARING) {
            drop(self.inner);
            return Err(aborted(error, preparing));
        }
        self.prepared = true;
        match self.hook(false)(PREPARED) {
            Ok(ignored) => {
                self.warnings
                    .extend(ignored.map(|warning| RefTransactionWarning::IgnoredHook { warning }));
                Ok(self)
            }
            Err(error) => Err(self.abort(error)),
        }
    }

    pub(crate) fn abort(self, error: SharedError) -> SharedError {
        if !self.prepared {
            return error;
        }
        let run = self.hook(false);
        drop(self.inner);
        aborted(error, run)
    }

    pub(crate) fn commit(self) -> Result<Vec<RefTransactionWarning>, SharedError> {
        let this = self.prepare()?;
        let run = this.hook(false);
        if let Err(error) = this.inner.commit() {
            return Err(aborted(git_err(this.operation, error), run));
        }
        let mut warnings = this.warnings;
        let cleanup = (|| {
            for (name, (_, new)) in &this.changes {
                if new.is_some_and(|oid| oid.is_zero()) && !this.reflogs.contains(name) {
                    let mut guard = transaction(this.repo, this.environment, this.operation)?;
                    guard.lock_ref(name)?;
                    match this.repo.find_reference(name) {
                        Ok(_) => continue,
                        Err(error) if error.code() == ErrorCode::NotFound => {}
                        Err(error) => return Err(git_err(HOOK, error)),
                    }
                    match this.repo.reflog_delete(name) {
                        Ok(()) => {}
                        Err(error) if error.code() == ErrorCode::NotFound => {}
                        Err(error) => return Err(git_err(HOOK, error)),
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = cleanup {
            warnings.push(RefTransactionWarning::ReflogCleanup { detail: error.to_string() });
        }
        match crate::git_environment::with_process_stop(None, || run(COMMITTED)) {
            Err(error) => {
                warnings.push(RefTransactionWarning::CommittedHook { detail: error.to_string() })
            }
            Ok(Some(warning)) => warnings.push(RefTransactionWarning::IgnoredHook { warning }),
            Ok(None) => {}
        }
        Ok(warnings)
    }

    pub(crate) fn finish(self) -> Result<(), SharedError> {
        for warning in self.commit()? {
            tracing::warn!(?warning);
        }
        Ok(())
    }
}

fn aborted(
    error: SharedError,
    run: impl Fn(&'static str) -> Result<Option<PushWarning>, SharedError>,
) -> SharedError {
    let notified = match crate::git_environment::with_process_stop(None, || run(ABORTED)) {
        Ok(_) | Err(SharedError::ReferenceTransactionHookRejected { .. }) => Ok(()),
        Err(error) => Err(error),
    };
    crate::worktrees::with_rollback(error, notified)
}

fn prepare_reference_deletion<'repo>(
    repo: &'repo Repository,
    reference: &git2::Reference<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(RefTransaction<'repo>, String), SharedError> {
    let name = reference.name().map_err(|error| git_err(HOOK, error))?.to_owned();
    let mut transaction = transaction(repo, environment, HOOK)?;
    transaction.lock_ref(&name)?;
    let current = repo.find_reference(&name).map_err(|error| git_err(HOOK, error))?;
    if current.target() != reference.target()
        || current.symbolic_target() != reference.symbolic_target()
    {
        return Err(git_err(
            HOOK,
            Error::new(ErrorCode::Modified, git2::ErrorClass::Reference, CHANGED),
        ));
    }
    transaction.remove(&name)?;
    Ok((transaction, name))
}

pub(crate) fn delete_reference(
    repo: &Repository,
    reference: &git2::Reference<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    let (transaction, _) = prepare_reference_deletion(repo, reference, environment)?;
    transaction.finish()
}

pub(crate) fn delete_reference_no_hook(
    repo: &Repository,
    reference: &git2::Reference<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    let (transaction, name) = prepare_reference_deletion(repo, reference, environment)?;
    transaction.inner.commit().map_err(|error| git_err(HOOK, error))?;
    match repo.reflog_delete(&name) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(HOOK, error)),
    }
}

#[cfg(unix)]
pub(crate) fn discard_local_check_reference(
    repo: &Repository,
    name: &str,
    expected: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    if !name.starts_with(crate::local_check_worktree::TEMP_REF_PREFIX) {
        return Err(SharedError::Validation { reason: CHANGED.to_owned() });
    }
    let discard = |run_hook| {
        let mut transaction = transaction(repo, environment, HOOK)?;
        transaction.lock_ref(name)?;
        match repo.find_reference(name) {
            Ok(reference) if reference.target() == Some(expected) => {}
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
            Ok(_) => return Err(git_err(HOOK, Error::from_str(CHANGED))),
            Err(error) => return Err(git_err(HOOK, error)),
        }
        transaction.remove(name)?;
        if run_hook {
            return transaction.finish();
        }
        transaction.inner.commit().map_err(|error| git_err(HOOK, error))?;
        match repo.reflog_delete(name) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(git_err(HOOK, error)),
        }
    };
    match discard(true) {
        Ok(()) => Ok(()),
        Err(error) => {
            discard(false).map_err(|cleanup| crate::worktrees::with_rollback(error, Err(cleanup)))
        }
    }
}

pub(crate) fn refuse_checked_out_branch(
    repo: &Repository,
    branch: &str,
) -> Result<(), SharedError> {
    refuse_branch_use(repo, branch, |_| false)
}

pub(crate) fn refuse_branch_deletion(
    repo: &Repository,
    branch: &str,
    allow_checkout: impl Fn(&Path) -> bool,
) -> Result<(), SharedError> {
    refuse_branch(repo, branch, true, allow_checkout)
}

pub(crate) fn refuse_branch_use(
    repo: &Repository,
    branch: &str,
    allow_checkout: impl Fn(&Path) -> bool,
) -> Result<(), SharedError> {
    refuse_branch(repo, branch, false, allow_checkout)
}

fn refuse_branch(
    repo: &Repository,
    branch: &str,
    deletion: bool,
    allow_checkout: impl Fn(&Path) -> bool,
) -> Result<(), SharedError> {
    let common = repo.commondir();
    let main = crate::repository::open_repository_directory(common, CHECKED_OUT)?;
    let main_checkout = main.workdir().map_or_else(|| common.to_path_buf(), Path::to_path_buf);
    let allow_main = if main.is_bare() { !deletion } else { allow_checkout(common) };
    refuse_checkout_of(common, branch, allow_main, move || Ok(main_checkout))?;
    let worktrees = common.join(WORKTREES);
    let entries = match std::fs::read_dir(&worktrees) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(head_error(&worktrees, error)),
    };
    for entry in entries {
        let admin = entry.map_err(|error| head_error(&worktrees, error))?.path();
        refuse_checkout_of(&admin, branch, allow_checkout(&admin), || linked_checkout(&admin))?;
    }
    Ok(())
}

fn refuse_checkout_of(
    admin: &Path,
    branch: &str,
    allow_checkout: bool,
    checkout: impl FnOnce() -> Result<PathBuf, SharedError>,
) -> Result<(), SharedError> {
    let head = admin.join(HEAD_FILE);
    let branch_ref = format!("{}{branch}", crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX);
    let checked_out = match std::fs::read_link(&head) {
        Ok(target) => target == Path::new(&branch_ref),
        Err(error) if error.kind() == ErrorKind::InvalidInput => match std::fs::read(&head) {
            Ok(content) => {
                content.trim_ascii_end() == format!("{SYMBOLIC_PREFIX}{branch_ref}").as_bytes()
            }
            Err(error) => return Err(head_error(&head, error)),
        },
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            false
        }
        Err(error) => return Err(head_error(&head, error)),
    };
    if (!allow_checkout && checked_out)
        || crate::merge_cleanup::operation_claims_branch(admin, branch)?
    {
        return Err(SharedError::WorktreeBranchCheckedOut {
            branch_name: branch.to_owned(),
            worktree_path: checkout()?.display().to_string(),
        });
    }
    Ok(())
}

fn linked_checkout(admin: &Path) -> Result<PathBuf, SharedError> {
    let link = admin.join(GITDIR_FILE);
    let content = std::fs::read_to_string(&link).map_err(|error| head_error(&link, error))?;
    let mut checkout = admin.join(content.trim_end_matches(['\r', '\n']));
    checkout.pop();
    Ok(checkout)
}

fn head_error(path: &Path, error: std::io::Error) -> SharedError {
    SharedError::Git { operation: CHECKED_OUT, detail: format!("{}: {error}", path.display()) }
}

pub(crate) fn delete_branch(
    repo: &Repository,
    branch: &git2::Branch<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    let name = branch.name().map_err(|error| git_err(HOOK, error))?;
    if !branch.get().is_remote() {
        refuse_branch_deletion(repo, name, |_| false)?;
    }
    delete_reference(repo, branch.get(), environment)?;
    crate::checkout::remove_branch_config(repo, name)
}

pub(crate) fn transaction<'repo>(
    repo: &'repo Repository,
    environment: GitEnvironmentPolicy,
    operation: &'static str,
) -> Result<RefTransaction<'repo>, SharedError> {
    let config = crate::caller_config::load(Some(repo), environment)?;
    repo.set_config(&config).map_err(|error| git_err(operation, error))?;
    Ok(RefTransaction {
        repo,
        inner: repo.transaction().map_err(|error| git_err(operation, error))?,
        operation,
        zero: repository_zero_oid(repo).map_err(|error| git_err(operation, error))?,
        environment,
        changes: BTreeMap::new(),
        reflogs: BTreeSet::new(),
        head_branch: None,
        prepared: false,
        warnings: Vec::new(),
    })
}

pub(crate) fn create_branch<'repo>(
    repo: &'repo Repository,
    name: &str,
    oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<git2::Branch<'repo>, SharedError> {
    let reference = format!("{}{name}", crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX);
    let mut transaction = transaction(repo, environment, HOOK)?;
    transaction.lock_ref(&reference)?;
    match repo.find_reference(&reference) {
        Ok(_) => {
            return Err(SharedError::BranchMutationRefused {
                branch_name: name.to_owned(),
                detail: crate::checkout::BRANCH_EXISTS.to_owned(),
            });
        }
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_err(HOOK, error)),
    }
    transaction.set_target(&reference, oid, None, format!("branch: Created from {oid}"))?;
    transaction.finish()?;
    repo.find_branch(name, git2::BranchType::Local).map_err(|error| git_err(HOOK, error))
}

pub(crate) fn update(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    name: &str,
    new: Option<Oid>,
    expected: Oid,
    message: impl AsRef<[u8]>,
) -> Result<(), SharedError> {
    let mut transaction = transaction(repo, environment, HOOK)?;
    transaction.lock_ref(name)?;
    let current = match repo.find_reference(name) {
        Ok(reference) if reference.kind() == Some(git2::ReferenceType::Direct) => {
            reference.target()
        }
        Ok(_) => return Err(SharedError::Validation { reason: SYMBOLIC_UPDATE.to_owned() }),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(HOOK, error)),
    };
    if current != (!expected.is_zero()).then_some(expected) {
        return Err(SharedError::RefOldValueMismatch {
            ref_name: name.to_owned(),
            expected: expected.to_string(),
            actual: current.map(|oid| oid.to_string()),
        });
    }
    match new {
        Some(oid) => {
            let signature = crate::operation_state::reflog_identity(repo, environment)?;
            transaction.set_target(name, oid, Some(&signature), message)
        }
        None => transaction.remove(name),
    }?;
    transaction.finish()
}

#[cfg(test)]
#[path = "../tests/unit/ref_transaction.rs"]
mod tests;
