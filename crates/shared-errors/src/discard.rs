#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscardRejection {
    #[error("discard entry '{id}' was not found")]
    EntryNotFound { id: String },
    #[error("discard entry id '{id}' is not valid")]
    InvalidEntryId { id: String },
    #[error("discard entry '{id}' ledger record could not be read: {detail}")]
    CorruptEntry { id: String, detail: String },
    #[error("discard ledger ref '{ref_name}' is already taken")]
    RefCollision { ref_name: String },
    #[error("discard entry '{id}' belongs to a different worktree and cannot be restored here")]
    ForeignWorktree { id: String },
    #[error(
        "reset touches more than {limit} paths; the discard would be incomplete, so the reset was refused"
    )]
    TooManyChangedPaths { limit: usize },
}
