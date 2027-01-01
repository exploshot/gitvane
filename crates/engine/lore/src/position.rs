use std::path::Path;

use shared_errors::{Error, LoreRefusal};

use crate::read::refused;
use crate::repository::Repository;
use crate::{Checkpoint, hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreWork {
    Staging,
    Discard,
    Commit,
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

    pub fn cut_short(self, work: LoreWork, after: Self, detail: String) -> Error {
        let moved =
            |from: Option<String>, to: Option<String>| to.filter(|to| from.as_ref() != Some(to));
        match work {
            LoreWork::Discard => refused(LoreRefusal::DiscardUnfinished, detail),
            LoreWork::Staging if self.staged != after.staged => {
                refused(LoreRefusal::StagingUnfinished, detail)
            }
            LoreWork::Staging => refused(LoreRefusal::NothingChanged, detail),
            LoreWork::Commit => {
                if let Some(revision) = moved(self.head, after.head) {
                    return refused(LoreRefusal::CommitWritten, revision);
                }
                match moved(self.committing, after.committing) {
                    Some(revision) => refused(LoreRefusal::CommitUnsettled, revision),
                    None => refused(LoreRefusal::NothingChanged, detail),
                }
            }
        }
    }
}
