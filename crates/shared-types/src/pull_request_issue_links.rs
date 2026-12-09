pub const MAX_PULL_REQUEST_ISSUE_LINKS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestIssueScope {
    pub provider_account_id: String,
    pub remote_id: String,
    pub number: u64,
}
