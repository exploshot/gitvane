use std::collections::BTreeSet;

use shared_errors::{Error, Result};
use shared_types::{PrInboxBucket, PrInboxStateScope};

use crate::contract::{
    capability::{Capability, CapabilityOutcome},
    identity::AccountScope,
    inbox::{
        InboxRepositoryRef, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage,
        recent_since,
    },
    sync::{MAX_PULL_REQUESTS_PER_PAGE, PullRequestReviewerKind, PullRequestSyncState},
};
use crate::github::GithubAdapter;
use crate::github_graphql::{PullRequestInboxProbe, pull_request_inbox_page};
use crate::github_sync::{
    Label, Latest, Page, Person, PullRequestFields, Requested, RequestedKind, Stack, checks_rollup,
    fold_unknown_reviewer_kinds, inbox_scalars, parse_item, unknown_reviewer,
};
use crate::probe_cache::change_marker;
use crate::transport::{GitHubGraphQlRequest, GitHubInboxRequest};
use crate::wire;

use pull_request_inbox_page::{
    PullRequestInboxPageSearchNodes as SearchNode,
    PullRequestInboxPageSearchNodesOnPullRequest as InboxNode,
    PullRequestInboxPageSearchNodesOnPullRequestAuthorOn as InboxAuthorKind,
    PullRequestInboxPageSearchNodesOnPullRequestRepository as InboxRepository,
    PullRequestInboxPageSearchNodesOnPullRequestReviewRequestsNodesRequestedReviewer as InboxReviewer,
};

const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for the inbox";
const DUPLICATE_PULL_REQUEST: &str = "pull request inbox page contained a duplicate pull request";
const SEARCH_NODES: &str = "search.nodes";
const SEARCH_TYPENAME: &str = "search.nodes.__typename";
const SEARCH_PULL_REQUESTS: &str = "/data/search/nodes";
const SEARCH_CONNECTION: &str = "/data/search";
const SEARCH_END_CURSOR: &str = "search.pageInfo.endCursor";
const VIEWER_MISMATCH: &str = "pull request inbox viewer does not match the authenticated account";
const BUCKET_MISMATCH: &str = "pull request inbox item does not match the requested bucket";

impl GithubAdapter {
    // cloud-only cross-repository inbox page via fixed search.
    pub async fn list_pull_request_inbox_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> Result<CapabilityOutcome<PullRequestInboxPage>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync));
        }
        let state = cursor.state();
        cursor.verify(self.scope(), bucket, state)?;
        let since = recent_since(self.client().clock.as_ref())?;
        let request = GitHubInboxRequest::new(bucket, state, since, cursor.checkpoint())?;
        let key = (bucket, state, cursor.checkpoint().map(str::to_owned));
        let probe = async {
            self.client()
                .execute_github_response::<PullRequestInboxProbe>(request.probe_variables()?)
                .await
        };
        let unchanged = self
            .inbox_pages
            .unchanged_or_refetch(&key, SEARCH_CONNECTION, probe, |page, response| {
                let (items, next, _) = page.into_parts();
                PullRequestInboxPage::new(items, next, response.rate_limit)
            })
            .await?;
        if let Some(unchanged) = unchanged {
            return Ok(CapabilityOutcome::Available(unchanged));
        }
        let mut response =
            self.client().execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await?;
        fold_unknown_reviewer_kinds(response.value.pointer_mut(SEARCH_PULL_REQUESTS));
        let marker = change_marker(&response.value, SEARCH_CONNECTION);
        let bytes = response.value.to_string().len();
        let (data, rate_limit) = response.into_data::<pull_request_inbox_page::ResponseData>()?;
        let viewer_id = data.viewer.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        if u64::try_from(viewer_id).map_err(|_| wire::rejected("databaseId"))?.to_string()
            != self.scope().account().as_str()
        {
            return Err(Error::Validation { reason: VIEWER_MISMATCH.to_owned() });
        }
        let items = parse_search_nodes(data.search.nodes, bucket, state, &data.viewer.login)?;
        let next = parse_next_cursor(
            self.scope(),
            data.search.page_info.has_next_page,
            data.search.page_info.end_cursor,
            bucket,
            &cursor,
        )?;
        let page = PullRequestInboxPage::new(items, next, rate_limit)?;
        self.inbox_pages.store(key, marker, bytes, page.clone()).await?;
        Ok(CapabilityOutcome::Available(page))
    }
}

fn parse_search_nodes(
    nodes: Option<Vec<Option<SearchNode>>>,
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
    viewer_login: &str,
) -> Result<Vec<PullRequestInboxItem>> {
    let nodes = nodes.ok_or_else(|| wire::rejected(SEARCH_NODES))?;
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected(SEARCH_NODES));
    }
    let mut seen = BTreeSet::new();
    let mut items = Vec::with_capacity(nodes.len());
    for node in nodes {
        let node = node.ok_or_else(|| wire::rejected(SEARCH_NODES))?;
        let (inbox, listed) = parse_search_node(node, bucket, state, viewer_login)?;
        if !seen.insert(inbox.item.full_database_id.as_i64()) {
            return Err(Error::Validation { reason: DUPLICATE_PULL_REQUEST.to_owned() });
        }
        if listed {
            items.push(inbox);
        }
    }
    Ok(items)
}

// Search lag can return archived or closed PRs; neither is listed.
fn parse_search_node(
    node: SearchNode,
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
    viewer_login: &str,
) -> Result<(PullRequestInboxItem, bool)> {
    let node = match node {
        SearchNode::PullRequest(node) => node,
        SearchNode::App
        | SearchNode::Discussion
        | SearchNode::Issue
        | SearchNode::MarketplaceListing
        | SearchNode::Organization
        | SearchNode::Repository
        | SearchNode::User => return Err(wire::rejected(SEARCH_TYPENAME)),
    };
    let requested_for_viewer = match bucket {
        PrInboxBucket::Authored => false,
        PrInboxBucket::ReviewRequested => review_requested_for_viewer(&node, viewer_login)?,
    };
    let is_draft = node.is_draft;
    let (fields, remote) = inbox_fields(node)?;
    let item = parse_item(fields)?;
    let belongs = match bucket {
        PrInboxBucket::Authored => {
            item.author.as_deref().is_some_and(|author| author.eq_ignore_ascii_case(viewer_login))
        }
        PrInboxBucket::ReviewRequested => requested_for_viewer,
    };
    if !belongs {
        return Err(Error::Validation { reason: BUCKET_MISMATCH.to_owned() });
    }
    let repository_id = remote.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
    let repository = InboxRepositoryRef::parse(
        u64::try_from(repository_id).map_err(|_| wire::rejected("databaseId"))?,
        &remote.name_with_owner,
    )?;
    repository.locator().require_flat()?;
    let listed = !remote.is_archived && state_in_scope(item.state, state);
    Ok((PullRequestInboxItem { repository, item, is_draft }, listed))
}

pub(crate) fn state_in_scope(state: PullRequestSyncState, scope: PrInboxStateScope) -> bool {
    match scope {
        PrInboxStateScope::Open => state == PullRequestSyncState::Open,
        PrInboxStateScope::Recent => state != PullRequestSyncState::Open,
    }
}

fn inbox_requested(reviewer: Option<InboxReviewer>) -> Option<Requested> {
    let user = |login: String| {
        Some(Requested {
            kind: RequestedKind::Known(PullRequestReviewerKind::User),
            login,
            avatar_url: None,
        })
    };
    match reviewer? {
        InboxReviewer::User(reviewer) => user(reviewer.login),
        InboxReviewer::Bot(reviewer) => user(reviewer.login),
        InboxReviewer::Mannequin(reviewer) => user(reviewer.login),
        InboxReviewer::Team(team) => Some(Requested {
            kind: RequestedKind::Known(PullRequestReviewerKind::Team),
            login: team.slug,
            avatar_url: None,
        }),
        InboxReviewer::EnterpriseTeam => unknown_reviewer(),
    }
}

fn inbox_fields(node: InboxNode) -> Result<(PullRequestFields, InboxRepository)> {
    let fields = PullRequestFields {
        full_database_id: node.full_database_id,
        number: node.number,
        title: node.title,
        state: inbox_scalars::state(node.state)?,
        is_draft: node.is_draft,
        head_oid: node.head_ref_oid,
        base_oid: node.base_ref_oid,
        head_ref_name: node.head_ref_name,
        is_cross_repository: node.is_cross_repository,
        base_ref_name: node.base_ref_name,
        author_is_bot: node
            .author
            .as_ref()
            .is_some_and(|author| matches!(author.on, InboxAuthorKind::Bot)),
        author: node
            .author
            .map(|author| Person { login: author.login, avatar_url: Some(author.avatar_url) }),
        assignees: Some(Page::new(
            node.assignees.page_info.has_next_page,
            node.assignees.nodes,
            |assignee| Some(Person { login: assignee.login, avatar_url: None }),
        )),
        additions: node.additions,
        deletions: node.deletions,
        has_conflict: inbox_scalars::has_conflict(node.mergeable)?,
        ci: node
            .status_check_rollup
            .map(|rollup| checks_rollup!(inbox_scalars, rollup))
            .transpose()?,
        stack: node.stack_entry.map(|_| Stack { position: None, number: None, size: None }),
        review_decision: node.review_decision.map(inbox_scalars::review_decision).transpose()?,
        updated_at: node.updated_at,
        created_at: None,
        closed_at: None,
        merged_at: None,
        reviews: None,
        labels: node.labels.map(|page| {
            Page::new(page.page_info.has_next_page, page.nodes, |label| {
                Some(Label { name: label.name, color: None })
            })
        }),
        review_requests: node.review_requests.map(|page| {
            Page::new(page.page_info.has_next_page, page.nodes, |request| {
                inbox_requested(request.requested_reviewer)
            })
        }),
        latest_reviews: node.latest_reviews.map(|page| {
            Page::new(page.page_info.has_next_page, page.nodes, |review| {
                Some(Latest {
                    state: inbox_scalars::review_state(review.state),
                    author: review
                        .author
                        .map(|author| Person { login: author.login, avatar_url: None }),
                })
            })
        }),
        body: Some(node.body),
        changed_files: None,
        comment_count: None,
    };
    Ok((fields, node.repository))
}

fn review_requested_for_viewer(node: &InboxNode, viewer_login: &str) -> Result<bool> {
    let requests = node.review_requests.as_ref().ok_or_else(|| wire::rejected("reviewRequests"))?;
    let nodes = requests.nodes.as_ref().ok_or_else(|| wire::rejected("reviewRequests.nodes"))?;
    for request in nodes {
        let request = request.as_ref().ok_or_else(|| wire::rejected("reviewRequests.nodes"))?;
        let reviewer = request
            .requested_reviewer
            .as_ref()
            .ok_or_else(|| wire::rejected("reviewRequests.requestedReviewer"))?;
        match reviewer {
            InboxReviewer::User(user) if user.login.eq_ignore_ascii_case(viewer_login) => {
                return Ok(true);
            }
            InboxReviewer::Team(_) => return Ok(true),
            InboxReviewer::User(_)
            | InboxReviewer::Bot(_)
            | InboxReviewer::Mannequin(_)
            | InboxReviewer::EnterpriseTeam => {}
        }
    }
    Ok(false)
}

fn parse_next_cursor(
    scope: &AccountScope,
    has_next_page: bool,
    end_cursor: Option<String>,
    bucket: PrInboxBucket,
    cursor: &PullRequestInboxCursor,
) -> Result<Option<PullRequestInboxCursor>> {
    if !has_next_page {
        return Ok(None);
    }
    let end_cursor = end_cursor.ok_or_else(|| wire::rejected(SEARCH_END_CURSOR))?;
    cursor.next_page(scope, bucket, &end_cursor).map(Some)
}
