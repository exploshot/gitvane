use crate::copy;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewRuntimeState {
    #[default]
    Probing,
    Available,
    Missing,
    Installing,
    Blocked(shared_types::preview::PreviewPrecondition),
    ProbeFailed,
}

impl PreviewRuntimeState {
    pub fn block(self) -> Option<&'static str> {
        match self {
            Self::Probing => Some(copy::REVIEW_PREVIEW_PROBING),
            Self::Available => None,
            Self::Missing => Some(copy::REVIEW_PREVIEW_RUNTIME_MISSING),
            Self::Installing => Some(copy::REVIEW_PREVIEW_RUNTIME_INSTALLING),
            Self::Blocked(reason) => Some(super::pull_request_preview::precondition_line(reason)),
            Self::ProbeFailed => Some(copy::REVIEW_PREVIEW_PROBE_FAILED),
        }
    }
}
