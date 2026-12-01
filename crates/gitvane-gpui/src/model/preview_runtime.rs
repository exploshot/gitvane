use crate::copy;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewRuntimeState {
    #[default]
    Probing,
    Available,
    Missing,
    Installing,
}

impl PreviewRuntimeState {
    pub fn block(self) -> Option<&'static str> {
        match self {
            Self::Probing => Some(copy::REVIEW_PREVIEW_PROBING),
            Self::Available => None,
            Self::Missing => Some(copy::REVIEW_PREVIEW_RUNTIME_MISSING),
            Self::Installing => Some(copy::REVIEW_PREVIEW_RUNTIME_INSTALLING),
        }
    }

    pub fn has_card(self) -> bool {
        matches!(self, Self::Missing | Self::Installing)
    }

    pub fn installable(self) -> bool {
        self == Self::Missing
    }
}
