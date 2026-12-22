use crate::ref_transaction::transaction;
use git2::{ErrorCode, Reflog, Repository};
use shared_errors::{Error, StashMutationRefusal};

use crate::ref_transaction::RefTransaction as Transaction;
use crate::repository::git_err;

use super::STASH_REF;

pub(super) struct LockedStash<'repo> {
    operation: &'static str,
    transaction: Transaction<'repo>,
    reflog: Reflog<'repo>,
    index: usize,
}

impl<'repo> LockedStash<'repo> {
    // see NGG-296: Git's ref lock fences identity checks and stash application.
    pub(super) fn new(
        operation: &'static str,
        repository: &'repo Repository,
        index: usize,
        expected_oid: &str,
        environment: crate::GitEnvironmentPolicy,
    ) -> Result<Self, Error> {
        let mut transaction =
            transaction(repository, environment).map_err(|err| git_err(operation, err))?;
        transaction.lock_ref(STASH_REF).map_err(|err| git_err(operation, err))?;
        let reflog = match repository.reflog(STASH_REF) {
            Ok(reflog) => reflog,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Err(Error::StashMutationRefused {
                    operation,
                    reason: StashMutationRefusal::IndexOutOfRange { index, count: 0 },
                });
            }
            Err(err) => return Err(git_err(operation, err)),
        };
        let entry = reflog.get(index).ok_or_else(|| Error::StashMutationRefused {
            operation,
            reason: StashMutationRefusal::IndexOutOfRange { index, count: reflog.len() },
        })?;
        let actual_oid = entry.id_new().to_string();
        if actual_oid != expected_oid {
            return Err(Error::StashMutationRefused {
                operation,
                reason: StashMutationRefusal::EntryMoved {
                    index,
                    expected_oid: expected_oid.to_string(),
                    actual_oid,
                },
            });
        }
        Ok(Self { operation, transaction, reflog, index })
    }

    pub(super) fn remove(mut self) -> Result<(), Error> {
        self.reflog.remove(self.index, true).map_err(|err| git_err(self.operation, err))?;
        if self.reflog.is_empty() {
            self.transaction.remove(STASH_REF).map_err(|err| git_err(self.operation, err))?;
        } else if self.index == 0 {
            let newest = self.reflog.get(0).ok_or(Error::StashMutationRefused {
                operation: self.operation,
                reason: StashMutationRefusal::IndexOutOfRange { index: 0, count: 0 },
            })?;
            self.transaction
                .set_target(STASH_REF, newest.id_new(), None, "")
                .map_err(|err| git_err(self.operation, err))?;
        }
        self.transaction
            .set_reflog(STASH_REF, self.reflog)
            .map_err(|err| git_err(self.operation, err))?;
        self.transaction.commit()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/stash_identity.rs"]
mod tests;
