pub const AGENT_LEASE_ADVISORY_OPERATION: &str = "agent_lease_advisory";

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("owned worker lease failed: {0}")]
    Lease(#[from] crate::LeaseError),
    #[error("owned worker operation failed: {0}")]
    Operation(#[from] crate::Error),
    #[error("owned worker thread could not start: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("owned worker or supervisor failed to join")]
    JoinFailed,
    #[error("owned worker was cancelled")]
    Cancelled,
    #[error("owned worker did not stop before the shutdown deadline")]
    ShutdownTimedOut,
    #[error("owned worker completion was already observed")]
    AlreadyObserved,
    #[error("owned worker advisory lock acquisition timed out")]
    AdvisoryLockTimedOut,
    #[error("worker process group retention timed out")]
    ProcessGroupRetentionTimedOut,
    #[error("owned worker stopping failed ({cause}); completion also failed ({completion})")]
    StoppingFailed {
        #[source]
        cause: Box<WorkerError>,
        completion: Box<WorkerError>,
    },
    #[error("owned worker failed ({cause}); advisory release also failed ({release})")]
    ReleaseFailed {
        #[source]
        cause: Box<WorkerError>,
        release: Box<WorkerError>,
    },
}

impl WorkerError {
    pub fn repository_unavailable(&self) -> Option<crate::Error> {
        match self {
            Self::Operation(crate::Error::RepositoryPathUnavailable { path }) => {
                Some(crate::Error::RepositoryPathUnavailable { path: path.clone() })
            }
            Self::Operation(crate::Error::RepositoryNotFound { path }) => {
                Some(crate::Error::RepositoryNotFound { path: path.clone() })
            }
            Self::StoppingFailed { cause, completion }
            | Self::ReleaseFailed { cause, release: completion } => {
                cause.repository_unavailable().or_else(|| completion.repository_unavailable())
            }
            _ => None,
        }
    }
}

pub type WorkerResult<T> = core::result::Result<T, WorkerError>;

#[derive(Debug, thiserror::Error)]
#[error("worker process wait failed after {outcome:?}: {error}")]
pub struct WorkerProcessWaitError<T: std::fmt::Debug> {
    pub outcome: Option<T>,
    #[source]
    pub error: WorkerError,
}
