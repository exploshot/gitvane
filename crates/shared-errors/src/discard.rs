#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscardRejection {
    #[error("discard entry '{id}' was not found")]
    EntryNotFound { id: String },
    #[error("discard entry id '{id}' is not valid")]
    InvalidEntryId { id: String },
    #[error("discard entry '{id}' ledger record could not be read: {detail}")]
    CorruptEntry { id: String, detail: String },
    #[error("discard entry '{id}' belongs to a different worktree and cannot be restored here")]
    ForeignWorktree { id: String },
    #[error("repository has an operation in progress; restore is refused")]
    OperationInProgress,
    #[error("the change cannot be saved before it runs: {reason}")]
    SaveRequired { reason: String },
}
