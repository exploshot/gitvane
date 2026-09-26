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
    #[error("owned worker completion was already observed")]
    AlreadyObserved,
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

pub type WorkerResult<T> = core::result::Result<T, WorkerError>;
