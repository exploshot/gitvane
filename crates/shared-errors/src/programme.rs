#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgrammeRejection {
    #[error("programme.not_found")]
    NotFound { programme_id: String },
    #[error("programme.stale_revision")]
    StaleRevision { programme_id: String },
    #[error("programme.duplicate_pr")]
    DuplicatePr { pr_id: String },
    #[error("programme.duplicate_group")]
    DuplicateGroup { group_id: String },
    #[error("programme.unknown_group")]
    UnknownGroup { pr_id: String, group_id: String },
    #[error("programme.unknown_endpoint")]
    UnknownEndpoint { pr_id: String },
    #[error("programme.self_edge")]
    SelfEdge { pr_id: String },
    #[error("programme.duplicate_dependency_id")]
    DuplicateDependencyId { edge_id: String },
    #[error("programme.cross_repository_stack")]
    CrossRepositoryStack { from_pr_id: String, to_pr_id: String },
    #[error("programme.invalid_stack_relation")]
    InvalidStackRelation { from_pr_id: String, to_pr_id: String },
    #[error("programme.unknown_work_context")]
    UnknownWorkContext { pr_id: String },
    #[error("programme.invalid_estimated_minutes")]
    InvalidEstimatedMinutes { pr_id: String },
    #[error("programme.critical_path_overflow")]
    CriticalPathOverflow,
}
