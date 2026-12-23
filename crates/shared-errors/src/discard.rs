// see NGG-4365: typed refusals for the recoverable-discard ledger, kept
// separate from BranchRemovalRejection/MergeRecoveryRejection since the
// failure modes (stale ledger entries, divergent worktrees) differ.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscardRejection {
    #[error("discard entry '{id}' was not found")]
    EntryNotFound { id: String },
    #[error("discard entry id '{id}' is not valid")]
    InvalidEntryId { id: String },
    #[error("discard entry '{id}' ledger record could not be read: {detail}")]
    CorruptManifest { id: String, detail: String },
    #[error("discard ledger ref '{ref_name}' is already taken")]
    RefCollision { ref_name: String },
    #[error("discard entry '{id}' has nothing left to restore")]
    NothingToRestore { id: String },
    #[error("discard entry '{id}' can only be restored manually from '{backup_path}'")]
    ManualRestoreRequired { id: String, backup_path: String },
    #[error(
        "reset touches more than {limit} paths; the discard would be incomplete, so the reset was refused"
    )]
    TooManyChangedPaths { limit: usize },
}
