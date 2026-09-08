#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LeaseError {
    #[error("lease state is unavailable")]
    StateUnavailable,
    #[error("worktree authority refused the operation")]
    AuthorityRefused,
    #[error("lease owner belongs to a different runtime")]
    ForeignOwner,
    #[error("lease has been fenced or released")]
    Fenced,
    #[error("worktree is occupied by an agent")]
    Occupied,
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
