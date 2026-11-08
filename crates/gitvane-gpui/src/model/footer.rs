use workspace_runtime::dashboard::RepositorySummary;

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

    pub fn diverged(&self) -> bool {
        self.ahead.is_some_and(|count| count > 0) || self.behind.is_some_and(|count| count > 0)
    }
}
