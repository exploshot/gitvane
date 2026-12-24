use git2::{Oid, Repository, Signature};
use shared_errors::{Error, UndoRejection};
use shared_types::UndoKind;

use super::super::{UndoMessage, git_error, stash_oids};
use super::{RefTransaction, object_error, rejected, unsupported};

pub(super) const STASH_REF: &str = "refs/stash";
const STASH_EFFECT: &str = "the saved stash list does not describe exactly one removed stash";
const POP_REDO_EFFECT: &str = "stash pop did not record the resulting file and index state; redo could overwrite local changes";

pub(super) struct StashChange {
    expected: Vec<String>,
    pub(super) destination: Vec<String>,
    pub(super) saved: Option<Oid>,
    pop_after: Option<(Oid, super::super::pop::PopSnapshot)>,
    restored: Option<super::super::StashRecord>,
}

pub(super) fn plan(
    repo: &mut Repository,
    message: &UndoMessage,
    redo: bool,
) -> Result<Option<StashChange>, Error> {
    if message.track_stash {
        super::super::read_stash_records(repo)?;
    }
    if message.kind == UndoKind::StashSave {
        return save_plan(repo, message, redo).map(Some);
    }
    if !matches!(message.kind, UndoKind::StashDrop | UndoKind::StashPop) {
        return Ok(None);
    }
    let after = message.stash_after.as_ref().ok_or_else(|| unsupported(STASH_EFFECT))?;
    if !message.track_stash || message.stash_before.len() != after.len() + 1 {
        return Err(unsupported(STASH_EFFECT));
    }
    let removed = super::super::removed_stash(&message.stash_before, after)
        .ok_or_else(|| unsupported(STASH_EFFECT))?;
    let expected = if redo { message.stash_before.clone() } else { after.clone() };
    if stash_oids(repo)? != expected {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    let destination = if redo {
        after.clone()
    } else {
        std::iter::once(removed.to_owned()).chain(after.iter().cloned()).collect()
    };
    for oid in &destination {
        repo.find_commit(Oid::from_str(oid).map_err(git_error)?).map_err(object_error)?;
    }
    let pop_after = if redo && message.kind == UndoKind::StashPop {
        let fingerprint = message.pop_after.clone().ok_or_else(|| unsupported(POP_REDO_EFFECT))?;
        Some((Oid::from_str(removed).map_err(git_error)?, fingerprint))
    } else {
        None
    };
    let restored = if redo {
        None
    } else {
        Some(super::super::recorded_stash(
            repo,
            message,
            Oid::from_str(removed).map_err(git_error)?,
        )?)
    };
    Ok(Some(StashChange { expected, destination, saved: None, pop_after, restored }))
}

impl StashChange {
    pub(super) fn restored_record(&self) -> Option<super::super::StashRecord> {
        self.restored.clone()
    }

    pub(super) fn require_current(&self, repo: &Repository) -> Result<(), Error> {
        if let Some((stash, expected)) = &self.pop_after
            && &super::super::pop::fingerprint(repo, *stash)? != expected
        {
            let mut paths = expected.paths.clone();
            if paths.is_empty() {
                let index = repo.index().map_err(git_error)?;
                let path = index.path().ok_or_else(|| unsupported(POP_REDO_EFFECT))?;
                paths.push(path.display().to_string());
            }
            return Err(rejected(UndoRejection::LocalChanges { total: paths.len(), paths }));
        }
        let reflog = repo.reflog(STASH_REF).map_err(git_error)?;
        let actual: Vec<String> = reflog.iter().map(|entry| entry.id_new().to_string()).collect();
        let tip = super::super::read_ref_value(repo, STASH_REF)?;
        let expected = self
            .expected
            .first()
            .map(|oid| super::super::RefValueRecord::Object { oid: oid.clone() });
        if actual != self.expected || tip != expected {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        Ok(())
    }

    pub(super) fn stage(
        &self,
        repo: &Repository,
        transaction: &mut RefTransaction<'_>,
        signature: &Signature<'_>,
        message: &str,
    ) -> Result<(), Error> {
        let mut destination = super::super::read_stash_records(repo)?;
        if let Some(record) = &self.restored {
            destination.insert(0, record.clone());
        } else {
            if destination.is_empty() {
                return Err(unsupported(STASH_EFFECT));
            }
            destination.remove(0);
        }
        if destination.iter().map(|record| &record.oid).ne(self.destination.iter()) {
            return Err(unsupported(STASH_EFFECT));
        }
        let mut reflog = repo.reflog(STASH_REF).map_err(git_error)?;
        while !reflog.is_empty() {
            reflog.remove(0, true).map_err(git_error)?;
        }
        for record in destination.iter().rev() {
            let time = git2::Time::new(record.seconds, record.offset);
            let committer =
                Signature::new(&record.name, &record.email, &time).map_err(git_error)?;
            reflog
                .append(
                    Oid::from_str(&record.oid).map_err(git_error)?,
                    &committer,
                    record.message.as_deref(),
                )
                .map_err(git_error)?;
        }
        transaction.set_reflog(STASH_REF, reflog)?;
        match self.destination.first() {
            Some(oid) => transaction.set_target(
                STASH_REF,
                Oid::from_str(oid).map_err(git_error)?,
                Some(signature),
                message,
            ),
            None if !self.expected.is_empty() => transaction.remove(STASH_REF),
            None => Ok(()),
        }
    }
}

const STASH_HEAD_PARENT: usize = 0;
const STASH_MIN_PARENTS: usize = 2;
const STASH_MAX_PARENTS: usize = 3;
const STASH_HEAD_EFFECT: &str = "the saved stash does not belong to the recorded HEAD";

fn save_plan(
    repo: &mut Repository,
    message: &UndoMessage,
    redo: bool,
) -> Result<StashChange, Error> {
    let after = message.stash_after.as_ref().ok_or_else(|| unsupported(STASH_EFFECT))?;
    let Some((saved, rest)) = after.split_first() else {
        return Err(unsupported(STASH_EFFECT));
    };
    if !message.track_stash || rest != message.stash_before {
        return Err(unsupported(STASH_EFFECT));
    }
    let oid = Oid::from_str(saved).map_err(git_error)?;
    let stash = repo.find_commit(oid).map_err(object_error)?;
    if !(STASH_MIN_PARENTS..=STASH_MAX_PARENTS).contains(&stash.parent_count()) {
        return Err(unsupported(STASH_EFFECT));
    }
    let base = stash.parent_id(STASH_HEAD_PARENT).map_err(git_error)?;
    if !message.refs.iter().any(|tracked| tracked.name == super::HEAD_REF)
        || super::head_oid(repo, message, redo, false)? != Some(base)
        || super::head_oid(repo, message, redo, true)? != Some(base)
    {
        return Err(unsupported(STASH_HEAD_EFFECT));
    }
    let new_stash = if redo {
        let now = crate::ref_ledger::unix_now()?;
        let previous = stash.committer().when();
        let next = previous.seconds().checked_add(1).ok_or_else(|| unsupported(STASH_EFFECT))?;
        let time = git2::Time::new(now.max(next), previous.offset_minutes());
        let signature =
            Signature::new(super::super::SIGNATURE_NAME, super::super::SIGNATURE_EMAIL, &time)
                .map_err(git_error)?;
        let parents: Vec<_> = stash.parents().collect();
        let parents: Vec<_> = parents.iter().collect();
        repo.commit(
            None,
            &signature,
            &signature,
            stash.message().map_err(git_error)?,
            &stash.tree().map_err(git_error)?,
            &parents,
        )
        .map_err(git_error)?
    } else {
        oid
    };
    let expected = if redo { message.stash_before.clone() } else { after.clone() };
    let destination = if redo {
        std::iter::once(new_stash.to_string()).chain(message.stash_before.iter().cloned()).collect()
    } else {
        message.stash_before.clone()
    };
    drop(stash);
    if stash_oids(repo)? != expected {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    let restored = if redo {
        let mut record = super::super::recorded_stash(repo, message, oid)?;
        record.oid = new_stash.to_string();
        Some(record)
    } else {
        None
    };
    Ok(StashChange { expected, destination, saved: Some(oid), pop_after: None, restored })
}
