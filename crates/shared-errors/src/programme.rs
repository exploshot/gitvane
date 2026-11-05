#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgrammeRejection {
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
