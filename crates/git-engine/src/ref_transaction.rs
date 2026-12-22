use std::collections::BTreeMap;

use git2::{Error, ErrorCode, Oid, Reflog, Repository, Signature, Transaction};

use crate::{GitEnvironmentPolicy, pre_push_hook::run_hook, validation::repository_zero_oid};

const HOOK: &str = "reference-transaction";
const PREPARED: &str = "prepared";
const COMMITTED: &str = "committed";
const ABORTED: &str = "aborted";
const CHANGED: &str = "reference changed while preparing transaction";
const UNLOCKED: &str = "reference must be locked before staging an update";

pub(crate) struct RefTransaction<'repo> {
    repo: &'repo Repository,
    inner: Transaction<'repo>,
    environment: GitEnvironmentPolicy,
    changes: BTreeMap<String, (Oid, Option<Oid>)>,
}

impl<'repo> RefTransaction<'repo> {
    pub(crate) fn new(
        repo: &'repo Repository,
        environment: GitEnvironmentPolicy,
    ) -> Result<Self, Error> {
        Ok(Self { repo, inner: repo.transaction()?, environment, changes: BTreeMap::new() })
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
        self.inner.set_reflog(name, reflog)
    }

    pub(crate) fn commit(self) -> Result<(), Error> {
        let input: String = self
            .changes
            .iter()
            .filter_map(|(name, (old, new))| new.map(|new| format!("{old} {new} {name}\n")))
            .collect();
        let run = |state| {
            run_hook(self.repo, self.environment, HOOK, &[state], &input, |detail| {
                shared_errors::Error::Git { operation: HOOK, detail }
            })
            .map(drop)
            .map_err(|error| Error::from_str(&error.to_string()))
        };
        if input.is_empty() {
            return self.inner.commit();
        }
        if let Err(error) = run(PREPARED) {
            drop(self.inner);
            let _aborted = run(ABORTED);
            return Err(error);
        }
        let result = self.inner.commit();
        let _notification = run(if result.is_ok() { COMMITTED } else { ABORTED });
        result
    }
}

pub(crate) fn delete_reference(
    repo: &Repository,
    reference: &git2::Reference<'_>,
) -> Result<(), Error> {
    let name = reference.name()?;
    let mut transaction = transaction(repo)?;
    transaction.lock_ref(name)?;
    let current = repo.find_reference(name)?;
    if current.target() != reference.target()
        || current.symbolic_target() != reference.symbolic_target()
    {
        return Err(Error::new(ErrorCode::Modified, git2::ErrorClass::Reference, CHANGED));
    }
    transaction.remove(name)?;
    transaction.commit()
}

pub(crate) fn delete_branch(repo: &Repository, branch: &git2::Branch<'_>) -> Result<(), Error> {
    let name = branch.get().name()?;
    let directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    let path = directory.to_str().ok_or_else(|| Error::from_str(UNLOCKED))?;
    crate::ref_write::refuse_checked_out_branch(path, name)
        .map_err(|error| Error::from_str(&error.to_string()))?;
    delete_reference(repo, branch.get())?;
    crate::checkout::remove_branch_config(repo, branch.name()?)
        .map_err(|error| Error::from_str(&error.to_string()))
}

pub(crate) fn transaction(repo: &Repository) -> Result<RefTransaction<'_>, Error> {
    RefTransaction::new(repo, GitEnvironmentPolicy::ScrubInherited)
}

pub(crate) fn update(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    name: &str,
    new: Option<Oid>,
    expected: Oid,
    message: &str,
) -> Result<(), Error> {
    let mut transaction = RefTransaction::new(repo, environment)?;
    transaction.lock_ref(name)?;
    let old = transaction.changes.get(name).ok_or_else(|| Error::from_str(UNLOCKED))?.0;
    if old != expected {
        return Err(Error::new(ErrorCode::Modified, git2::ErrorClass::Reference, CHANGED));
    }
    match new {
        Some(oid) => transaction.set_target(name, oid, None, message)?,
        None => transaction.remove(name)?,
    }
    transaction.commit()
}

#[cfg(test)]
#[path = "../tests/unit/ref_transaction.rs"]
mod tests;
