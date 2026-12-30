use shared_types::{DiffTarget, StashEntry};

use crate::copy;
use crate::model::repository::stash_meta;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StashCommand {
        Apply => ("stash-page-apply", copy::STASH_APPLY),
        Pop => ("stash-page-pop", copy::STASH_POP),
        CopyPatch => ("stash-page-copy-patch", copy::STASH_COPY_PATCH),
        AskDrop => ("stash-page-drop", copy::STASH_ASK_DROP),
        ConfirmDrop => ("stash-page-drop-confirm", copy::STASH_CONFIRM_DROP),
        CancelDrop => ("stash-page-drop-cancel", copy::CANCEL),
        ShowBase => ("stash-page-show-base", copy::STASH_SHOW_BASE),
    }
    id: &'static str = 0;
    label: &'static str = 1;
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StashPart {
        #[default]
        Tracked => ("stash-part-tracked", copy::STASH_PART_TRACKED),
        Untracked => ("stash-part-untracked", copy::STASH_PART_UNTRACKED),
    }
    id: &'static str = 0;
    label: &'static str = 1;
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
        stash_meta(&self.stash, now)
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
