#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum LeaseError {
    #[error("lease state is unavailable")]
    StateUnavailable,
    #[error("lease storage failed: {detail}")]
    Storage { detail: String },
    #[error("lease ledger is busy")]
    LedgerBusy,
    #[error("{}", crate::held_by_other_version(holders))]
    HeldByOtherVersion { holders: String },
    #[error("worktree authority refused the operation")]
    AuthorityRefused,
    #[error("lease owner belongs to a different runtime")]
    ForeignOwner,
    #[error("lease has been fenced or released")]
    Fenced,
    #[error("repository lease {lease_id} at fence {fence} is closed")]
    RepositoryLeaseClosed { lease_id: String, fence: u64 },
    #[error("repository lease is occupied by {owner} on task {task_id}")]
    RepositoryLeaseOccupied { worktree: std::path::PathBuf, owner: String, task_id: String },
    #[error("repository lease {lease_id} at fence {fence} is pending")]
    RepositoryLeasePending { lease_id: String, fence: u64 },
    #[error("repository lease {lease_id} at fence {fence} is fenced")]
    RepositoryLeaseFenced { lease_id: String, fence: u64 },
    #[error("repository lease control record is malformed: {reason}")]
    RepositoryLeaseMalformedControlRecord { reason: &'static str },
    #[error("repository lease control record belongs to another repository")]
    RepositoryLeaseForeignControlRecord,
    #[error("repository lease is occupied")]
    Occupied,
    #[error("repository checkout coordination is occupied")]
    CheckoutCoordinationOccupied,
    #[error("worktree is occupied by agent {owner} on task {task_id}")]
    OccupiedByAgent { worktree: std::path::PathBuf, owner: String, task_id: String },
    #[error("agent worker capacity is exhausted")]
    Capacity,
    #[error("lease configuration or label is invalid")]
    InvalidInput,
    #[error("lease clock moved backwards or overflowed")]
    InvalidClock,
    #[error("lease fencing generation is exhausted")]
    GenerationExhausted,
    #[error("secure lease identifier generation failed")]
    RandomUnavailable,
    #[error("lease was not found")]
    NotFound,
}

pub type LeaseResult<T> = std::result::Result<T, LeaseError>;
