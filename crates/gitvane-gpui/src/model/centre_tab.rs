use crate::copy;
use crate::element_ids::{CENTRE_TAB_CHANGES_ID, CENTRE_TAB_COMMITS_ID};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CentreTab {
    #[default]
    Commits,
    Changes,
}

impl CentreTab {
    pub const ALL: [Self; 2] = [Self::Commits, Self::Changes];

    pub fn id(self) -> &'static str {
        match self {
            Self::Commits => CENTRE_TAB_COMMITS_ID,
            Self::Changes => CENTRE_TAB_CHANGES_ID,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Commits => copy::CENTRE_TAB_COMMITS,
            Self::Changes => copy::CENTRE_TAB_CHANGES,
        }
    }
}
