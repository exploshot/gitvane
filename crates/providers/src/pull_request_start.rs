use shared_errors::{Error, PullRequestStartRejection, Result};
use shared_types::forge_repository::CODEBERG_HOST;

use crate::contract::identity::{Deployment, ProviderKind, RepositoryLocator};
use crate::transport::origin::InstanceOrigin;

const GITHUB_HOST: &str = "github.com";
const GITLAB_HOST: &str = "gitlab.com";
const HTTPS_PORT: u16 = 443;
const MAX_BRANCH_BYTES: usize = 255;
const COMPARE: &str = "compare";
const EXPAND: &str = "expand";
const EXPAND_VALUE: &str = "1";
const GITLAB_DASH: &str = "-";
const MERGE_REQUESTS: &str = "merge_requests";
const NEW: &str = "new";
const SOURCE_BRANCH: &str = "merge_request[source_branch]";
const TARGET_BRANCH: &str = "merge_request[target_branch]";

pub fn supported_cloud_host(host: &str) -> bool {
    matches!(host, GITHUB_HOST | GITLAB_HOST | CODEBERG_HOST)
}

fn refused(reason: PullRequestStartRejection) -> Error {
    Error::PullRequestStart { reason }
}

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty() && branch.len() <= MAX_BRANCH_BYTES && !branch.chars().any(char::is_control)
}

pub fn new_change_request_url(
    kind: ProviderKind,
    deployment: Deployment,
    origin: &InstanceOrigin,
    full_path: &str,
    default_branch: Option<&str>,
    source_branch: &str,
) -> Result<String> {
    let expected_host = match kind {
        ProviderKind::GitHub => GITHUB_HOST,
        ProviderKind::GitLab => GITLAB_HOST,
        ProviderKind::Forgejo => CODEBERG_HOST,
    };
    if deployment != Deployment::Cloud
        || origin.host() != expected_host
        || origin.port() != HTTPS_PORT
    {
        return Err(refused(PullRequestStartRejection::UnsupportedHost));
    }
    let base = default_branch
        .filter(|branch| valid_branch(branch))
        .ok_or_else(|| refused(PullRequestStartRejection::MissingDefaultBranch))?;
    if !valid_branch(source_branch) {
        return Err(refused(PullRequestStartRejection::StaleRemoteBranch));
    }
    if source_branch == base {
        return Err(refused(PullRequestStartRejection::DefaultBranch));
    }
    let locator = RepositoryLocator::parse(full_path)?;
    let full_path = locator.full_path();
    let segments: Vec<&str> = full_path.split('/').collect();
    let url = match kind {
        ProviderKind::GitHub | ProviderKind::Forgejo => {
            let mut path = segments;
            path.push(COMPARE);
            let comparison = format!("{base}...{source_branch}");
            path.push(&comparison);
            origin.resolve(&path, &[(EXPAND, EXPAND_VALUE.to_owned())])?
        }
        ProviderKind::GitLab => {
            let mut path = segments;
            path.extend([GITLAB_DASH, MERGE_REQUESTS, NEW]);
            origin.resolve(
                &path,
                &[(SOURCE_BRANCH, source_branch.to_owned()), (TARGET_BRANCH, base.to_owned())],
            )?
        }
    };
    Ok(url.to_string())
}
