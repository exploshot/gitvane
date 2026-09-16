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
    sync::{PullRequestSyncState, MAX_PULL_REQUESTS_PER_PAGE},
};
use crate::github::GithubAdapter;
use crate::github_sync::{parse_item, required, required_nullable};
use crate::transport::{is_cloud_github_api, GitHubGraphQlRequest, GitHubInboxRequest};
use crate::wire;

const PULL_REQUEST_TYPENAME: &str = "PullRequest";
const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for the inbox";
const REPEATED_CURSOR: &str = "pull request inbox cursor repeated the provider page";
const DUPLICATE_PULL_REQUEST: &str = "pull request inbox page contained a duplicate pull request";
const SEARCH_NODES: &str = "search.nodes";
const SEARCH_TYPENAME: &str = "search.nodes.__typename";
const SEARCH_END_CURSOR: &str = "search.pageInfo.endCursor";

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
        let search = required_nullable(required(&response.value, "data")?, "search")?
            .ok_or_else(|| wire::rejected("search"))?;
        let items = parse_search_nodes(search)?;
        let next = parse_next_cursor(self.scope(), search, bucket)?;
        if let (Some(incoming), Some(outgoing)) =
            (cursor.checkpoint(), next.as_ref().and_then(PullRequestInboxCursor::checkpoint))
        {
            if incoming == outgoing {
                return Err(Error::Validation { reason: REPEATED_CURSOR.to_owned() });
            }
        }
        Ok(CapabilityOutcome::Available(PullRequestInboxPage::new(
            items,
            next,
            response.rate_limit,
        )?))
    }
}

fn parse_search_nodes(search: &Value) -> Result<Vec<PullRequestInboxItem>> {
    let nodes =
        required(search, "nodes")?.as_array().ok_or_else(|| wire::rejected(SEARCH_NODES))?;
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected(SEARCH_NODES));
    }
    let mut seen = BTreeSet::new();
    let mut items = Vec::with_capacity(nodes.len());
    for node in nodes {
        let (inbox, listed) = parse_search_node(node)?;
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
fn parse_search_node(node: &Value) -> Result<(PullRequestInboxItem, bool)> {
    if !node.is_object() {
        return Err(wire::rejected(SEARCH_NODES));
    }
    if wire::text(node, "__typename")? != PULL_REQUEST_TYPENAME {
        return Err(wire::rejected(SEARCH_TYPENAME));
    }
    let item = parse_item(node)?;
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

fn parse_next_cursor(
    scope: &AccountScope,
    search: &Value,
    bucket: PrInboxBucket,
) -> Result<Option<PullRequestInboxCursor>> {
    let page_info = required(search, "pageInfo")?;
    if !wire::flag(page_info, "hasNextPage")? {
        return Ok(None);
    }
    let end_cursor = required_nullable(page_info, "endCursor")?
        .and_then(Value::as_str)
        .ok_or_else(|| wire::rejected(SEARCH_END_CURSOR))?;
    PullRequestInboxCursor::next(scope, bucket, end_cursor).map(Some)
}
