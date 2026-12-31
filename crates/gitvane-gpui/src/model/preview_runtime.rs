use crate::copy;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewRuntimeState {
    #[default]
    Probing,
    Available,
    Installing,
    Blocked(shared_types::preview::PreviewUnavailable),
    ProbeFailed,
}

impl PreviewRuntimeState {
    pub fn block(self) -> Option<&'static str> {
        match self {
            Self::Probing => Some(copy::REVIEW_PREVIEW_PROBING.as_str()),
            Self::Available => None,
            Self::Installing => Some(copy::REVIEW_PREVIEW_RUNTIME_INSTALLING.as_str()),
            Self::Blocked(reason) => {
                Some(super::pull_request_preview::unavailable_line(reason).as_str())
            }
            Self::ProbeFailed => Some(copy::REVIEW_PREVIEW_PROBE_FAILED.as_str()),
        }
    }
}
