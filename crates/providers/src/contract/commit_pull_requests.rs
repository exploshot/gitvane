use super::dto::ChangeRequestState;

pub const MAX_COMMIT_PULL_REQUESTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPullRequest {
    pub number: u64,
    pub title: String,
    pub state: ChangeRequestState,
    pub web_url: String,
    pub merged: bool,
    pub base_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPullRequests {
    pub requests: Vec<CommitPullRequest>,
    pub incomplete: bool,
}
