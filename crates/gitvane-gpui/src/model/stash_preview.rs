use shared_types::{DiffTarget, StashEntry};

use crate::copy;
use crate::element_ids::{STASH_PART_TRACKED_ID, STASH_PART_UNTRACKED_ID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StashPart {
    #[default]
    Tracked,
    Untracked,
}

impl StashPart {
    pub fn id(self) -> &'static str {
        match self {
            Self::Tracked => STASH_PART_TRACKED_ID,
            Self::Untracked => STASH_PART_UNTRACKED_ID,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Tracked => copy::STASH_PART_TRACKED,
            Self::Untracked => copy::STASH_PART_UNTRACKED,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StashPreview {
    stash: StashEntry,
    part: StashPart,
}

impl StashPreview {
    pub fn new(stash: StashEntry) -> Self {
        Self { stash, part: StashPart::Tracked }
    }

    pub fn oid(&self) -> &str {
        &self.stash.oid
    }

    pub fn stash(&self) -> &StashEntry {
        &self.stash
    }

    pub fn part(&self) -> StashPart {
        self.part
    }

    pub fn tabs(&self) -> Vec<StashPart> {
        if self.stash.untracked_parent_oid.is_some() {
            vec![StashPart::Tracked, StashPart::Untracked]
        } else {
            Vec::new()
        }
    }

    pub fn select(&mut self, part: StashPart) -> bool {
        if self.part == part || !self.tabs().contains(&part) {
            return false;
        }
        self.part = part;
        true
    }

    pub fn target(&self) -> DiffTarget {
        match (self.part, self.stash.untracked_parent_oid.as_deref()) {
            (StashPart::Untracked, Some(untracked)) => {
                DiffTarget::EmptyTreeToTree { new_sha: untracked.to_owned() }
            }
            _ => DiffTarget::TreeToTree {
                old_sha: self.stash.parent_oid.clone(),
                new_sha: self.stash.oid.clone(),
            },
        }
    }
}
