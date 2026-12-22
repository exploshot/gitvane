use std::collections::{BTreeMap, BTreeSet};

use git2::{Error, ErrorCode, Oid, Reflog, Repository, Signature, Transaction};

use crate::{
    GitEnvironmentPolicy, pre_push_hook::run_hook, repository::git_err,
    validation::repository_zero_oid,
};
use shared_errors::Error as SharedError;

const HOOK: &str = "reference-transaction";
const PREPARED: &str = "prepared";
const COMMITTED: &str = "committed";
const ABORTED: &str = "aborted";
const CHANGED: &str = "reference changed while preparing transaction";
const SYMBOLIC_UPDATE: &str = "expected a direct reference or an absent reference";
const NON_UTF8_PATH: &str = "repository path is not UTF-8";
const UNLOCKED: &str = "reference must be locked before staging an update";

pub(crate) struct RefTransaction<'repo> {
    repo: &'repo Repository,
    inner: Transaction<'repo>,
    environment: GitEnvironmentPolicy,
    changes: BTreeMap<String, (Oid, Option<Oid>)>,
    reflogs: BTreeSet<String>,
}

impl<'repo> RefTransaction<'repo> {
    pub(crate) fn new(
        repo: &'repo Repository,
        environment: GitEnvironmentPolicy,
    ) -> Result<Self, Error> {
        Ok(Self {
            repo,
            inner: repo.transaction()?,
            environment,
            changes: BTreeMap::new(),
            reflogs: BTreeSet::new(),
        })
    }

    pub(crate) fn lock_ref(&mut self, name: &str) -> Result<(), Error> {
        self.inner.lock_ref(name)?;
        let old = match self.repo.refname_to_id(name) {
            Ok(oid) => oid,
            Err(error) if error.code() == ErrorCode::NotFound => repository_zero_oid(self.repo)?,
            Err(error) => return Err(error),
        };
        self.changes.insert(name.to_owned(), (old, None));
        Ok(())
    }

    pub(crate) fn set_target(
        &mut self,
        name: &str,
        target: Oid,
        signature: Option<&Signature<'_>>,
        message: &str,
    ) -> Result<(), Error> {
        self.inner.set_target(name, target, signature, message)?;
        self.changes.get_mut(name).ok_or_else(|| Error::from_str(UNLOCKED))?.1 = Some(target);
        Ok(())
    }

    pub(crate) fn remove(&mut self, name: &str) -> Result<(), Error> {
        self.inner.remove(name)?;
        self.changes.get_mut(name).ok_or_else(|| Error::from_str(UNLOCKED))?.1 =
            Some(repository_zero_oid(self.repo)?);
        Ok(())
    }

    pub(crate) fn set_reflog(&mut self, name: &str, reflog: Reflog<'_>) -> Result<(), Error> {
        self.inner.set_reflog(name, reflog)?;
        self.reflogs.insert(name.to_owned());
        Ok(())
    }

    pub(crate) fn commit(self) -> Result<(), SharedError> {
        let input: String = self
            .changes
            .iter()
            .filter_map(|(name, (old, new))| new.map(|new| format!("{old} {new} {name}\n")))
            .collect();
        let run = |state| {
            run_hook(self.repo, self.environment, HOOK, &[state], &input, |stderr| {
                SharedError::ReferenceTransactionHookRejected { stderr }
            })
            .map(drop)
        };
        let notify = |state| match run(state) {
            Err(SharedError::ReferenceTransactionHookRejected { .. }) | Ok(()) => Ok(()),
            Err(error) => Err(error),
        };
        if input.is_empty() {
            return self.inner.commit().map_err(|error| git_err(HOOK, error));
        }
        if let Err(error) = run(PREPARED) {
            drop(self.inner);
            return Err(crate::worktrees::with_rollback(error, notify(ABORTED)));
        }
        if let Err(error) = self.inner.commit() {
            return Err(crate::worktrees::with_rollback(git_err(HOOK, error), notify(ABORTED)));
        }
        let cleanup = (|| {
            for (name, (_, new)) in &self.changes {
                if new.is_some_and(|oid| oid.is_zero()) && !self.reflogs.contains(name) {
                    let mut guard = Self::new(self.repo, self.environment)
                        .map_err(|error| git_err(HOOK, error))?;
                    guard.lock_ref(name).map_err(|error| git_err(HOOK, error))?;
                    match self.repo.find_reference(name) {
                        Ok(_) => continue,
                        Err(error) if error.code() == ErrorCode::NotFound => {}
                        Err(error) => return Err(git_err(HOOK, error)),
                    }
                    match self.repo.reflog_delete(name) {
                        Ok(()) => {}
                        Err(error) if error.code() == ErrorCode::NotFound => {}
                        Err(error) => return Err(git_err(HOOK, error)),
                    }
                }
            }
            Ok(())
        })();
        match cleanup {
            Ok(()) => notify(COMMITTED),
            Err(error) => Err(crate::worktrees::with_rollback(error, notify(COMMITTED))),
        }
    }
}

pub(crate) fn delete_reference(
    repo: &Repository,
    reference: &git2::Reference<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    let name = reference.name().map_err(|error| git_err(HOOK, error))?;
    let mut transaction = transaction(repo, environment).map_err(|error| git_err(HOOK, error))?;
    transaction.lock_ref(name).map_err(|error| git_err(HOOK, error))?;
    let current = repo.find_reference(name).map_err(|error| git_err(HOOK, error))?;
    if current.target() != reference.target()
        || current.symbolic_target() != reference.symbolic_target()
    {
        return Err(git_err(
            HOOK,
            Error::new(ErrorCode::Modified, git2::ErrorClass::Reference, CHANGED),
        ));
    }
    transaction.remove(name).map_err(|error| git_err(HOOK, error))?;
    transaction.commit()
}

pub(crate) fn delete_branch(
    repo: &Repository,
    branch: &git2::Branch<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), SharedError> {
    let name = branch.get().name().map_err(|error| git_err(HOOK, error))?;
    let directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    let path = directory
        .to_str()
        .ok_or_else(|| SharedError::Validation { reason: NON_UTF8_PATH.to_owned() })?;
    crate::ref_write::refuse_checked_out_branch(path, name)?;
    delete_reference(repo, branch.get(), environment)?;
    crate::checkout::remove_branch_config(
        repo,
        branch.name().map_err(|error| git_err(HOOK, error))?,
    )
}

pub(crate) fn transaction(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<RefTransaction<'_>, Error> {
    RefTransaction::new(repo, environment)
}

pub(crate) fn create_branch<'repo>(
    repo: &'repo Repository,
    name: &str,
    oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<git2::Branch<'repo>, SharedError> {
    let reference = format!("{}{name}", crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX);
    let zero = repository_zero_oid(repo).map_err(|error| git_err(HOOK, error))?;
    update(repo, environment, &reference, Some(oid), zero, HOOK)?;
    repo.find_branch(name, git2::BranchType::Local).map_err(|error| git_err(HOOK, error))
}

pub(crate) fn update(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    name: &str,
    new: Option<Oid>,
    expected: Oid,
    message: &str,
) -> Result<(), SharedError> {
    let mut transaction = transaction(repo, environment).map_err(|error| git_err(HOOK, error))?;
    transaction.lock_ref(name).map_err(|error| git_err(HOOK, error))?;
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
        Some(oid) => transaction.set_target(name, oid, None, message),
        None => transaction.remove(name),
    }
    .map_err(|error| git_err(HOOK, error))?;
    transaction.commit()
}

#[cfg(test)]
#[path = "../tests/unit/ref_transaction.rs"]
mod tests;
