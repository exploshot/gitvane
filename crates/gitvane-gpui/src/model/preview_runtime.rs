use crate::copy;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewRuntimeState {
    #[default]
    Probing,
    Available,
    Missing,
    Installing,
    UnavailableInBuild,
}

impl PreviewRuntimeState {
    pub fn block(self) -> Option<&'static str> {
        match self {
            Self::Probing => Some(copy::REVIEW_PREVIEW_PROBING),
            Self::Available => None,
            Self::Missing => Some(copy::REVIEW_PREVIEW_RUNTIME_MISSING),
            Self::Installing => Some(copy::REVIEW_PREVIEW_RUNTIME_INSTALLING),
            Self::UnavailableInBuild => Some(copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE),
        }
    }

    pub fn has_card(self) -> bool {
        matches!(self, Self::Missing | Self::Installing | Self::UnavailableInBuild)
    }

    pub fn installable(self) -> bool {
        self == Self::Missing
    }
}
