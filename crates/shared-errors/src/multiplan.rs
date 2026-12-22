#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MultiplanRejection {
    #[error("multiplan PR content changed")]
    Stale,
    #[error("multiplan approval has unanswered required questions")]
    QuestionsOpen,
    #[error("multiplan PR requires its own current approval")]
    ApprovalRequired,
    #[error("multiplan PR is waiting on a blocking prerequisite or check")]
    BuildBlocked,
    #[error("multiplan PR is already merged")]
    AlreadyMerged,
    #[error("multiplan repository is unavailable")]
    RepositoryUnavailable,
    #[error("multiplan build input is unavailable")]
    BuildUnavailable,
    #[error("multiplan has queued or running builds")]
    BuildsActive,
    #[error(
        "{pr_key} is being built; wait for the build to end or stop it before you change the pull request or its order"
    )]
    PullRequestBuilding { pr_key: String },
    #[error("multiplan timestamp is unavailable")]
    TimestampUnavailable,
    #[error("multiplan was not found")]
    NotFound,
    #[error("multiplan.duplicate_pr")]
    DuplicatePr { pr_id: String },
    #[error("multiplan.duplicate_group")]
    DuplicateGroup { group_id: String },
    #[error("multiplan.unknown_group")]
    UnknownGroup { pr_id: String, group_id: String },
    #[error("multiplan.unknown_endpoint")]
    UnknownEndpoint { pr_id: String },
    #[error("multiplan.self_edge")]
    SelfEdge { pr_id: String },
    #[error("multiplan.duplicate_dependency_id")]
    DuplicateDependencyId { edge_id: String },
    #[error("multiplan.invalid_stack_relation")]
    InvalidStackRelation { from_pr_id: String, to_pr_id: String },
    #[error("multiplan.merge_first_within_stack")]
    MergeFirstWithinStack { from_pr_id: String, to_pr_id: String },
    #[error("multiplan.unknown_work_context")]
    UnknownWorkContext { pr_id: String },
    #[error("multiplan.invalid_estimated_minutes")]
    InvalidEstimatedMinutes { pr_id: String },
    #[error("multiplan.critical_path_overflow")]
    CriticalPathOverflow,
    #[error("pull request was not found in the multiplan")]
    PullRequestNotFound,
    #[error("pull request key identifies more than one multiplan PR")]
    AmbiguousPullRequestKey,
    #[error("question was not found in the selected scope")]
    QuestionNotFound,
    #[error("multiplan revision changed")]
    StaleRevision,
    #[error("question changed")]
    StaleQuestionHash,
    #[error("question input is invalid")]
    InvalidQuestion,
    #[error("selector matches more pull requests than a question can offer")]
    SelectorTooBroad,
    #[error("selected option is invalid")]
    InvalidOption,
    #[error("question state does not permit this action")]
    InvalidState,
    #[error("agent suggestions are disabled for this multiplan")]
    AgentSuggestionsDisabled,
    #[error("question already exists")]
    DuplicateQuestion,
    #[error("question identifier generation failed")]
    RandomUnavailable,
    #[error("question timestamp is invalid")]
    InvalidClock,
    #[error("stack dependencies must stay within one repository")]
    CrossRepositoryStack,
    #[error("multiplan dependency relation is invalid")]
    InvalidDependency,
    #[error("multiplan blocking dependencies contain a cycle")]
    DependencyCycle,
    #[error("multiplan step was not found")]
    StepNotFound,
    #[error("multiplan step already exists")]
    DuplicateStep,
    #[error("the value is empty, too long or not allowed for this programme")]
    InvalidEdit,
    #[error("the programme changed after this edit, so it cannot be undone")]
    UndoUnavailable,
}
