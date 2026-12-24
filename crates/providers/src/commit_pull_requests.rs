use std::collections::BTreeSet;

use serde_json::Value;
use shared_errors::Result;

use crate::contract::capability::{Capability, CapabilityOutcome};
use crate::contract::commit_pull_requests::{
    CommitPullRequest, CommitPullRequests, MAX_COMMIT_PULL_REQUESTS,
};
use crate::contract::dto::{ChangeRequestState, web_url_within};
use crate::contract::identity::{ProviderKind, RepositoryIdentity};
use crate::contract::sync::bounded_title;
use crate::forgejo::ForgejoAdapter;
use crate::github::{GithubAdapter, borrow_path};
use crate::gitlab::GitlabAdapter;
use crate::wire;

const COMMIT_FIELD: &str = "commit_oid";
const RESPONSE_FIELD: &str = "commit pull requests";

impl GithubAdapter {
    pub async fn commit_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        commit_oid: &str,
    ) -> Result<CapabilityOutcome<CommitPullRequests>> {
        let oid = wire::commit_oid(commit_oid, COMMIT_FIELD)?;
        let mut path = self.repository_path(repository).await?;
        path.extend(["commits".to_owned(), oid, "pulls".to_owned()]);
        let response =
            self.client().get_commit_pull_requests(&borrow_path(&path), commit_oid).await?;
        if matches!(response, CapabilityOutcome::Available(None)) {
            self.repository_by_remote_id(repository.remote_id()).await?;
        }
        parse_response(response, repository)
    }
}

impl GitlabAdapter {
    pub async fn commit_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        commit_oid: &str,
    ) -> Result<CapabilityOutcome<CommitPullRequests>> {
        let oid = wire::commit_oid(commit_oid, COMMIT_FIELD)?;
        let mut path = self.repository_path(repository)?;
        path.extend([
            "repository".to_owned(),
            "commits".to_owned(),
            oid,
            "merge_requests".to_owned(),
        ]);
        let response =
            self.client().get_commit_pull_requests(&borrow_path(&path), commit_oid).await?;
        if matches!(response, CapabilityOutcome::Available(None)) {
            self.repository_by_remote_id(repository.remote_id()).await?;
        }
        parse_response(response, repository)
    }
}

impl ForgejoAdapter {
    pub async fn commit_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        commit_oid: &str,
    ) -> Result<CapabilityOutcome<CommitPullRequests>> {
        wire::commit_oid(commit_oid, COMMIT_FIELD)?;
        if repository.scope() != self.rest().scope() {
            return Err(wire::rejected("repository account scope"));
        }
        Ok(CapabilityOutcome::unavailable(Capability::CommitPullRequests))
    }
}

fn parse_response(
    response: CapabilityOutcome<Option<Value>>,
    repository: &RepositoryIdentity,
) -> Result<CapabilityOutcome<CommitPullRequests>> {
    let value = match response {
        CapabilityOutcome::Available(Some(value)) => value,
        CapabilityOutcome::Available(None) => {
            return Ok(CapabilityOutcome::Available(CommitPullRequests {
                requests: Vec::new(),
                incomplete: false,
            }));
        }
        CapabilityOutcome::Unavailable { capability, detail } => {
            return Ok(CapabilityOutcome::Unavailable { capability, detail });
        }
    };
    let items = wire::root_list(&value, RESPONSE_FIELD)?;
    let mut incomplete = items.len() >= MAX_COMMIT_PULL_REQUESTS;
    let mut numbers = BTreeSet::new();
    let mut requests = Vec::new();
    for value in items.iter().take(MAX_COMMIT_PULL_REQUESTS) {
        match parse_pull_request(value, repository) {
            Ok(request) if numbers.insert(request.number) => requests.push(request),
            Ok(_) | Err(_) => incomplete = true,
        }
    }
    Ok(CapabilityOutcome::Available(CommitPullRequests { requests, incomplete }))
}

fn parse_pull_request(value: &Value, repository: &RepositoryIdentity) -> Result<CommitPullRequest> {
    let kind = repository.scope().instance().kind();
    let (number_field, url_field, base_branch, merged) = match kind {
        ProviderKind::GitHub => (
            "number",
            "html_url",
            wire::ref_name_field(wire::object(value, "base")?, "ref")?,
            crate::contract::time::Timestamp::optional_from_field(value, "merged_at")?.is_some()
                || wire::optional_flag(value, "merged")? == Some(true),
        ),
        ProviderKind::GitLab => (
            "iid",
            "web_url",
            wire::ref_name_field(value, "target_branch")?,
            wire::text(value, "state")? == "merged",
        ),
        ProviderKind::Forgejo => return Err(wire::rejected(RESPONSE_FIELD)),
    };
    let state = match wire::text(value, "state")?.as_str() {
        "open" if kind == ProviderKind::GitHub && !merged => ChangeRequestState::Open,
        "opened" if kind == ProviderKind::GitLab => ChangeRequestState::Open,
        "closed" if merged => ChangeRequestState::Merged,
        "closed" => ChangeRequestState::Closed,
        "merged" if kind == ProviderKind::GitLab => ChangeRequestState::Merged,
        "locked" if kind == ProviderKind::GitLab => ChangeRequestState::Locked,
        _ => return Err(wire::rejected("state")),
    };
    let number = wire::count(value, number_field)?;
    if number == 0 {
        return Err(wire::rejected(number_field));
    }
    let title = wire::present(value, "title")?.as_str().ok_or_else(|| wire::rejected("title"))?;
    let title = bounded_title(title).map_err(|_| wire::rejected("title"))?;
    let number_path = number.to_string();
    let locator = repository.locator();
    let path: Vec<&str> = locator
        .namespace()
        .iter()
        .map(String::as_str)
        .chain([locator.name()])
        .chain(kind.change_request_path().iter().copied())
        .chain([number_path.as_str()])
        .collect();
    let web_url = web_url_within(
        &wire::text(value, url_field)?,
        repository.scope().instance().web_origin(),
        url_field,
        &path,
    )?;
    Ok(CommitPullRequest { number, title, state, web_url, merged, base_branch })
}
