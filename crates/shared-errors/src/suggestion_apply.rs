#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SuggestionApplyRejection {
    #[error("suggestion line range is invalid or lies beyond the end of the file")]
    LineRangeInvalid,
    #[error("suggestion replacement contains a NUL byte")]
    ReplacementNotText,
    #[error("the checkout is not at the commit the suggestion was made against")]
    HeadMismatch,
    #[error("the file no longer matches the lines the suggestion replaces")]
    LinesChanged,
    #[error("the file cannot be edited in the working tree")]
    FileUnavailable,
}
