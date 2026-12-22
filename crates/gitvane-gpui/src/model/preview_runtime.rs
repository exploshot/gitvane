use crate::copy;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PreviewRuntimeState {
        Probing => (Some(copy::REVIEW_PREVIEW_PROBING),),
        Available => (None,),
        Missing => (Some(copy::REVIEW_PREVIEW_RUNTIME_MISSING),),
        Installing => (Some(copy::REVIEW_PREVIEW_RUNTIME_INSTALLING),),
        UnavailableInBuild => (Some(copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE),),
    }
    block: Option<&'static str> = 0;
}

impl Default for PreviewRuntimeState {
    fn default() -> Self {
        Self::Probing
    }
}
