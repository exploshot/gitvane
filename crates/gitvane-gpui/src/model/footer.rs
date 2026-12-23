use crate::model::HeadChip;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FooterHead {
    Branch(String),
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterBranch {
    pub color: Option<usize>,
    pub head: FooterHead,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changes: usize,
}

impl FooterBranch {
    pub fn from_head(chip: Option<HeadChip>, changes: usize) -> Self {
        let color = chip.as_ref().map(|chip| chip.color);
        let head = match &chip {
            Some(chip) => FooterHead::Branch(chip.name.clone()),
            None => FooterHead::Detached,
        };
        let tracking = chip.and_then(|chip| chip.tracking);
        Self {
            color,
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
