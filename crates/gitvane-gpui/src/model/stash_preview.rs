use shared_types::{DiffTarget, StashEntry};

use crate::copy;
use crate::element_ids::{
    STASH_APPLY_ID, STASH_ASK_DROP_ID, STASH_CANCEL_DROP_ID, STASH_CONFIRM_DROP_ID,
    STASH_COPY_PATCH_ID, STASH_PART_TRACKED_ID, STASH_PART_UNTRACKED_ID, STASH_POP_ID,
    STASH_SHOW_BASE_ID,
};
use crate::model::times::relative_long;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashCommand {
    Apply,
    Pop,
    CopyPatch,
    AskDrop,
    ConfirmDrop,
    CancelDrop,
    ShowBase,
}

impl StashCommand {
    pub fn id(self) -> &'static str {
        match self {
            Self::Apply => STASH_APPLY_ID,
            Self::Pop => STASH_POP_ID,
            Self::CopyPatch => STASH_COPY_PATCH_ID,
            Self::AskDrop => STASH_ASK_DROP_ID,
            Self::ConfirmDrop => STASH_CONFIRM_DROP_ID,
            Self::CancelDrop => STASH_CANCEL_DROP_ID,
            Self::ShowBase => STASH_SHOW_BASE_ID,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Apply => copy::STASH_APPLY,
            Self::Pop => copy::STASH_POP,
            Self::CopyPatch => copy::STASH_COPY_PATCH,
            Self::AskDrop => copy::STASH_ASK_DROP,
            Self::ConfirmDrop => copy::STASH_CONFIRM_DROP,
            Self::CancelDrop => copy::STASH_DROP_CONFIRM_CANCEL,
            Self::ShowBase => copy::STASH_SHOW_BASE,
        }
    }
}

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
        let mut parts = vec![StashPart::Tracked];
        if self.stash.untracked_parent_oid.is_some() {
            parts.push(StashPart::Untracked);
        }
        parts
    }

    pub fn reference(&self) -> String {
        copy::stash_ref(self.stash.index)
    }

    pub fn meta(&self, now: i64) -> String {
        let branch = match self.stash.branch_name.as_deref() {
            Some(branch) => branch,
            None => copy::STASH_NO_BRANCH,
        };
        match self.stash.created_at {
            Some(created) => copy::stash_meta_line(branch, &relative_long(now, created)),
            None => branch.to_owned(),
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
