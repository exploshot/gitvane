use crate::model::HeadChip;
use std::{collections::BTreeMap, path::PathBuf};
use workspace_runtime::automatic_fetch::RemoteFetchState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FooterHead {
    Branch(String),
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterBranch {
    pub head: FooterHead,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changes: usize,
    pub fetch_age: String,
    pub fetch_hint: String,
    pub fetch_failed: bool,
}

impl FooterBranch {
    pub fn from_head(chip: Option<HeadChip>, changes: usize) -> Self {
        let head = match &chip {
            Some(chip) => FooterHead::Branch(chip.name.clone()),
            None => FooterHead::Detached,
        };
        let tracking = chip.and_then(|chip| chip.tracking);
        Self {
            head,
            ahead: tracking.map(|(ahead, _)| ahead),
            behind: tracking.map(|(_, behind)| behind),
            changes,
            fetch_age: String::new(),
            fetch_hint: String::new(),
            fetch_failed: false,
        }
    }

    pub fn diverged(&self) -> bool {
        self.ahead.is_some_and(|count| count > 0) || self.behind.is_some_and(|count| count > 0)
    }
}

#[derive(Default)]
pub struct FetchHistory(pub BTreeMap<(PathBuf, String), RemoteFetchState>);
impl gpui::Global for FetchHistory {}
