use workspace_runtime::dashboard::RepositorySummary;

use crate::model::HeadChip;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FooterHead {
    Branch(String),
    Detached,
    Unborn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterBranch {
    pub head: FooterHead,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changes: usize,
}

impl FooterBranch {
    pub fn from_summary(summary: &RepositorySummary) -> Self {
        let head = match (&summary.head, summary.detached) {
            (Some(name), _) => FooterHead::Branch(name.clone()),
            (None, true) => FooterHead::Detached,
            (None, false) => FooterHead::Unborn,
        };
        Self { head, ahead: summary.ahead, behind: summary.behind, changes: summary.entries }
    }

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
        }
    }

    pub fn diverged(&self) -> bool {
        self.ahead.is_some_and(|count| count > 0) || self.behind.is_some_and(|count| count > 0)
    }
}
