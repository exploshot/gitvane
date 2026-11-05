#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgrammeRejection {
    #[error("programme PR content changed")]
    Stale,
    #[error("programme approval has unanswered required questions")]
    QuestionsOpen,
    #[error("programme PR requires its own current approval")]
    ApprovalRequired,
    #[error("programme PR is waiting on a blocking prerequisite or check")]
    BuildBlocked,
    #[error("programme PR is already merged")]
    AlreadyMerged,
    #[error("programme repository is unavailable")]
    RepositoryUnavailable,
    #[error("programme build input is unavailable")]
    BuildUnavailable,
    #[error("programme timestamp is unavailable")]
    TimestampUnavailable,
    #[error("programme was not found")]
    NotFound,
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
    #[error("programme.invalid_stack_relation")]
    InvalidStackRelation { from_pr_id: String, to_pr_id: String },
    #[error("programme.unknown_work_context")]
    UnknownWorkContext { pr_id: String },
    #[error("programme.invalid_estimated_minutes")]
    InvalidEstimatedMinutes { pr_id: String },
    #[error("programme.critical_path_overflow")]
    CriticalPathOverflow,
    #[error("pull request was not found in the programme")]
    PullRequestNotFound,
    #[error("pull request key identifies more than one programme PR")]
    AmbiguousPullRequestKey,
    #[error("question was not found in the selected scope")]
    QuestionNotFound,
    #[error("programme revision changed")]
    StaleRevision,
    #[error("question changed")]
    StaleQuestionHash,
    #[error("question input is invalid")]
    InvalidQuestion,
    #[error("selected option is invalid")]
    InvalidOption,
    #[error("question state does not permit this action")]
    InvalidState,
    #[error("agent suggestions are disabled for this programme")]
    AgentSuggestionsDisabled,
    #[error("question already exists")]
    DuplicateQuestion,
    #[error("question identifier generation failed")]
    RandomUnavailable,
    #[error("question timestamp is invalid")]
    InvalidClock,
    #[error("stack dependencies must stay within one repository")]
    CrossRepositoryStack,
    #[error("programme dependency relation is invalid")]
    InvalidDependency,
    #[error("programme blocking dependencies contain a cycle")]
    DependencyCycle,
}
