use std::path::Path;

use shared_errors::{Error, LoreRefusal};

use crate::read::refused;
use crate::repository::Repository;
use crate::{Checkpoint, LoreRevision, hex, revision};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoreWork {
    Staging,
    Discard,
    Commit { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LorePosition {
    head: Option<String>,
    staged: Option<String>,
    committing: Option<String>,
}

impl LorePosition {
    pub fn read(root: &Path, checkpoint: Checkpoint<'_>) -> Result<Self, Error> {
        let repository = Repository::open(root, checkpoint)?;
        Ok(Self {
            head: repository.current()?.as_ref().map(hex),
            staged: repository.staged()?.as_ref().map(hex),
            committing: repository.committing()?.as_ref().map(hex),
        })
    }

    pub fn cut_short(
        self,
        root: &Path,
        work: &LoreWork,
        detail: &str,
        checkpoint: Checkpoint<'_>,
    ) -> Result<LoreRevision, Error> {
        if *work == LoreWork::Discard {
            return Err(refused(LoreRefusal::DiscardUnfinished, detail));
        }
        let unknown =
            |error: Error| refused(LoreRefusal::OutcomeUnknown, format!("{detail}; {error}"));
        let after = Self::read(root, checkpoint).map_err(unknown)?;
        let LoreWork::Commit { message } = work else {
            return Err(if self.staged == after.staged {
                refused(LoreRefusal::NothingChanged, detail)
            } else {
                refused(LoreRefusal::StagingUnfinished, detail)
            });
        };
        let Some(head) = after.head.filter(|head| self.head.as_ref() != Some(head)) else {
            let committing = after.committing.filter(|now| self.committing.as_ref() != Some(now));
            return Err(match committing {
                Some(revision) => refused(LoreRefusal::CommitUnsettled, revision),
                None => refused(LoreRefusal::NothingChanged, detail),
            });
        };
        let written = revision(root, &head, checkpoint).map_err(unknown)?;
        let ours = written.parents.first() == self.head.as_ref()
            && written.message.as_ref() == Some(message);
        if ours { Ok(written) } else { Err(refused(LoreRefusal::HistoryMoved, head)) }
    }
}
