use shared_types::{DiffTarget, StashEntry};

use crate::copy;
use crate::model::repository::stash_meta;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StashCommand {
        Apply => ("stash-page-apply", copy::COMMON_APPLY.as_str()),
        Pop => ("stash-page-pop", copy::STASH_POP.as_str()),
        CopyPatch => ("stash-page-copy-patch", copy::STASH_COPY_PATCH.as_str()),
        AskDrop => ("stash-page-drop", copy::STASH_ASK_DROP.as_str()),
        ConfirmDrop => ("stash-page-drop-confirm", copy::COMMON_DROP_STASH.as_str()),
        CancelDrop => ("stash-page-drop-cancel", copy::COMMON_CANCEL.as_str()),
        ShowBase => ("stash-page-show-base", copy::STASH_SHOW_BASE.as_str()),
    }
    id: &'static str = 0;
    label: &'static str = 1;
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StashPart {
        #[default]
        Tracked => ("stash-part-tracked", copy::COMMON_TRACKED_FILES.as_str()),
        Untracked => ("stash-part-untracked", copy::COMMON_UNTRACKED_FILES.as_str()),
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
