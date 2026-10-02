#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReviewAnchorRejection {
    #[error("anchor path is empty, absolute, or escapes the repository root")]
    FilePathInvalid,
    #[error("anchor line numbers are one-based and must not start at zero")]
    LineRangeUnnumbered,
    #[error("anchor line range ends before it starts")]
    LineRangeInverted,
    #[error("anchor line range spans more lines than an anchor may cover")]
    LineRangeTooLarge,
    #[error("anchor line range lies beyond the end of its revision")]
    LineRangeOutsideRevision,
    #[error("anchor commit identifier is not a git object id")]
    CommitIdentifierInvalid,
    #[error("anchor content hash is not a sha-256 digest")]
    ContentHashInvalid,
    #[error("head transition maps one path to more than one successor")]
    PathMappingAmbiguous,
    #[error("head transition does not start at the commit the anchor was taken on")]
    TransitionOriginMismatch,
    #[error("revision holds more lines than reconciliation may scan")]
    RevisionTooLarge,
    #[error("revision text does not reproduce the hashes the anchor was taken with")]
    PreviousRevisionMismatch,
    #[error("anchor resolution does not match the planned repository reconciliation")]
    ResolutionMismatch,
    #[error("relocated anchor lines are outside the target review diff")]
    RelocatedLineOutsideTargetDiff,
}
