use std::collections::BTreeSet;

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::PrInboxBucket;

use crate::contract::{
    capability::{Capability, CapabilityOutcome},
    identity::{AccountScope, Deployment, ProviderKind},
    inbox::{
        InboxRepositoryRef, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage,
    },
    sync::{MAX_PULL_REQUESTS_PER_PAGE, PullRequestSyncState},
};
use crate::github::GithubAdapter;
use crate::github_sync::{parse_item, required, required_nullable};
use crate::transport::{GitHubGraphQlRequest, GitHubInboxRequest, is_cloud_github_api};
use crate::wire;

const PULL_REQUEST_TYPENAME: &str = "PullRequest";
const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for the inbox";
const DUPLICATE_PULL_REQUEST: &str = "pull request inbox page contained a duplicate pull request";
const SEARCH_NODES: &str = "search.nodes";
const SEARCH_TYPENAME: &str = "search.nodes.__typename";
const SEARCH_END_CURSOR: &str = "search.pageInfo.endCursor";
const TEAM_TYPENAME: &str = "Team";
const USER_TYPENAME: &str = "User";
const VIEWER_MISMATCH: &str = "pull request inbox viewer does not match the authenticated account";
const BUCKET_MISMATCH: &str = "pull request inbox item does not match the requested bucket";
const TEAM_MEMBERS_INCOMPLETE: &str = "pull request inbox team membership page is incomplete";

impl GithubAdapter {
    // see NGG-329: cloud-only cross-repository inbox page via fixed search.
    pub async fn list_pull_request_inbox_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> Result<CapabilityOutcome<PullRequestInboxPage>> {
        if self.scope().instance().kind() != ProviderKind::GitHub {
            return Err(wire::rejected("provider kind"));
        }
        if self.scope().instance().deployment() != Deployment::Cloud {
            return Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync));
        }
        if !is_cloud_github_api(self.scope().instance().origin()) {
            return Err(Error::Validation { reason: UNSUPPORTED_CLOUD_ORIGIN.to_owned() });
        }
        cursor.verify(self.scope(), bucket)?;
        let request = GitHubInboxRequest::new(bucket, cursor.checkpoint())?;
        let response =
            self.client().execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await?;
        let data = required(&response.value, "data")?;
        let viewer = required_nullable(data, "viewer")?.ok_or_else(|| wire::rejected("viewer"))?;
        if wire::count(viewer, "databaseId")?.to_string() != self.scope().account().as_str() {
            return Err(Error::Validation { reason: VIEWER_MISMATCH.to_owned() });
        }
        let viewer_login = wire::text(viewer, "login")?;
        let search = required_nullable(data, "search")?.ok_or_else(|| wire::rejected("search"))?;
        let items = parse_search_nodes(search, bucket, &viewer_login)?;
        let next = parse_next_cursor(self.scope(), search, bucket, &cursor)?;
        Ok(CapabilityOutcome::Available(PullRequestInboxPage::new(
            items,
            next,
            response.rate_limit,
        )?))
    }
}

fn parse_search_nodes(
    search: &Value,
    bucket: PrInboxBucket,
    viewer_login: &str,
) -> Result<Vec<PullRequestInboxItem>> {
    let nodes =
        required(search, "nodes")?.as_array().ok_or_else(|| wire::rejected(SEARCH_NODES))?;
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected(SEARCH_NODES));
    }
    let mut seen = BTreeSet::new();
    let mut items = Vec::with_capacity(nodes.len());
    for node in nodes {
        let (inbox, listed) = parse_search_node(node, bucket, viewer_login)?;
        if !seen.insert(inbox.item.full_database_id.as_i64()) {
            return Err(Error::Validation { reason: DUPLICATE_PULL_REQUEST.to_owned() });
        }
        if listed {
            items.push(inbox);
        }
    }
    Ok(items)
}

// see NGG-329: search lag can return archived or closed PRs; D6 lists neither.
fn parse_search_node(
    node: &Value,
    bucket: PrInboxBucket,
    viewer_login: &str,
) -> Result<(PullRequestInboxItem, bool)> {
    if !node.is_object() {
        return Err(wire::rejected(SEARCH_NODES));
    }
    if wire::text(node, "__typename")? != PULL_REQUEST_TYPENAME {
        return Err(wire::rejected(SEARCH_TYPENAME));
    }
    let item = parse_item(node)?;
    let belongs = match bucket {
        PrInboxBucket::Authored => {
            item.author.as_deref().is_some_and(|author| author.eq_ignore_ascii_case(viewer_login))
        }
        PrInboxBucket::ReviewRequested => review_requested_for_viewer(node, viewer_login)?,
    };
    if !belongs {
        return Err(Error::Validation { reason: BUCKET_MISMATCH.to_owned() });
    }
    let is_draft = wire::flag(node, "isDraft")?;
    let repository_value =
        required_nullable(node, "repository")?.ok_or_else(|| wire::rejected("repository"))?;
    let repository = InboxRepositoryRef::parse(
        wire::count(repository_value, "databaseId")?,
        &wire::text(repository_value, "nameWithOwner")?,
    )?;
    repository.locator().require_flat()?;
    let listed =
        !wire::flag(repository_value, "isArchived")? && item.state == PullRequestSyncState::Open;
    Ok((PullRequestInboxItem { repository, item, is_draft }, listed))
}

fn review_requested_for_viewer(node: &Value, viewer_login: &str) -> Result<bool> {
    let requests = required(node, "reviewRequests")?;
    let nodes = required(requests, "nodes")?
        .as_array()
        .ok_or_else(|| wire::rejected("reviewRequests.nodes"))?;
    let mut incomplete_team_members = false;
    for request in nodes {
        let reviewer = required_nullable(request, "requestedReviewer")?
            .ok_or_else(|| wire::rejected("reviewRequests.requestedReviewer"))?;
        let typename = wire::text(reviewer, "__typename")?;
        if typename == USER_TYPENAME {
            if wire::text(reviewer, "login")?.eq_ignore_ascii_case(viewer_login) {
                return Ok(true);
            }
            continue;
        }
        if typename != TEAM_TYPENAME {
            continue;
        }
        let members = required(reviewer, "members")?;
        let member_nodes = required(members, "nodes")?
            .as_array()
            .ok_or_else(|| wire::rejected("reviewRequests.requestedReviewer.members.nodes"))?;
        if member_nodes.len() > crate::contract::sync::MAX_SYNC_REVIEWERS {
            return Err(wire::rejected("reviewRequests.requestedReviewer.members.nodes"));
        }
        let page_info = required(members, "pageInfo")?;
        incomplete_team_members |= wire::flag(page_info, "hasNextPage")?;
        for member in member_nodes {
            if wire::text(member, "login")?.eq_ignore_ascii_case(viewer_login) {
                return Ok(true);
            }
        }
    }
    if incomplete_team_members {
        return Err(Error::Validation { reason: TEAM_MEMBERS_INCOMPLETE.to_owned() });
    }
    Ok(false)
}

fn parse_next_cursor(
    scope: &AccountScope,
    search: &Value,
    bucket: PrInboxBucket,
    cursor: &PullRequestInboxCursor,
) -> Result<Option<PullRequestInboxCursor>> {
    let page_info = required(search, "pageInfo")?;
    if !wire::flag(page_info, "hasNextPage")? {
        return Ok(None);
    }
    let end_cursor = required_nullable(page_info, "endCursor")?
        .and_then(Value::as_str)
        .ok_or_else(|| wire::rejected(SEARCH_END_CURSOR))?;
    cursor.next_page(scope, bucket, end_cursor).map(Some)
}
