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
    #[error("discard entry '{id}' was not made in this clone and cannot be restored here")]
    ForeignClone { id: String },
    #[error("repository has an operation in progress; restore is refused")]
    OperationInProgress,
    #[error(
        "nothing was changed because no backup can be saved of the changes{location}: {reason}; `--confirm-without-backup` goes on without one",
        location = crate::render_conflict_location(paths)
    )]
    SaveRequired { paths: Vec<String>, reason: String },
    #[error(
        "nothing was changed because aborting would lose changes made by hand{location}; `--keep-changes` aborts and keeps them with the discarded changes",
        location = crate::render_conflict_location(paths)
    )]
    ChangesByHand { paths: Vec<String> },
}
