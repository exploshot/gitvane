use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewFilter {
    #[default]
    All,
    AttentionOnly,
    StatusIssues,
}

impl ViewFilter {
    pub const ALL: [ViewFilter; 3] = [Self::All, Self::AttentionOnly, Self::StatusIssues];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => copy::FILTER_ALL,
            Self::AttentionOnly => copy::FILTER_ATTENTION,
            Self::StatusIssues => copy::FILTER_STATUS_ISSUES,
        }
    }
}
