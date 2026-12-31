use shared_errors::LocalAgentReviewAvailability;

pub const LOCAL_REVIEW_MISSING: &str = LocalAgentReviewAvailability::PullRequestUnavailable.text();

pub const LOCAL_REVIEW_CHANGED: &str = LocalAgentReviewAvailability::RevisionChanged.text();
pub const LOCAL_REVIEW_STATE_UNAVAILABLE: &str =
    LocalAgentReviewAvailability::StorageUnavailable.text();
pub const LOCAL_REVIEW_AGENT_REPOSITORY: &str =
    LocalAgentReviewAvailability::RepositoryUnavailable.text();
pub const LOCAL_REVIEW_AGENT_RUNTIME: &str =
    LocalAgentReviewAvailability::RuntimeUnavailable.text();
pub const LOCAL_REVIEW_AGENT_OUTPUT: &str = LocalAgentReviewAvailability::MalformedOutput.text();
pub const LOCAL_REVIEW_AGENT_SUGGESTION_UNAVAILABLE: &str =
    LocalAgentReviewAvailability::SuggestionUnavailable.text();
