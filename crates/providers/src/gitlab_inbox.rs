use serde_json::Value;
use shared_errors::Result;
use shared_types::{PrInboxBucket, PrInboxStateScope};

use crate::contract::{
    capability::CapabilityOutcome,
    identity::{ProviderKind, RemoteRepositoryId},
    inbox::{
        InboxRepositoryRef, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage,
        inbox_page_bound, recent_since,
    },
    sync::MAX_PULL_REQUESTS_PER_PAGE,
    time::Clock,
};
use crate::github::page_query;
use crate::github_inbox::state_in_scope;
use crate::gitlab::{GITLAB_QUERY_STATE_OPENED, GitlabAdapter};
use crate::gitlab_sync::{
    extract_page_number, parse_gitlab_item_for_project, reject_duplicate_items,
};
use crate::transport::pagination::PageCursor;
use crate::wire::{self, invalid};

pub(crate) const MERGE_REQUESTS_SEGMENT: &str = "merge_requests";
const PAGE_KEY: &str = "page";
const STATE_KEY: &str = "state";
const SCOPE_KEY: &str = "scope";
const SCOPE_CREATED_BY_ME: &str = "created_by_me";
const SCOPE_ALL: &str = "all";
const REVIEWER_ID_KEY: &str = "reviewer_id";
const NON_ARCHIVED_KEY: &str = "non_archived";
const NON_ARCHIVED_ONLY: &str = "true";
// see NGG-321/NGG-336: newest-created first, so the page cap drops the oldest.
pub(crate) const ORDER_BY_KEY: &str = "order_by";
const ORDER_BY_CREATED_AT: &str = "created_at";
pub(crate) const ORDER_BY_UPDATED_AT: &str = "updated_at";
const GITLAB_QUERY_STATE_ALL: &str = "all";
pub(crate) const UPDATED_AFTER_KEY: &str = "updated_after";
pub(crate) const SORT_KEY: &str = "sort";
pub(crate) const SORT_DESCENDING: &str = "desc";

const FIRST_PAGE: u32 = 1;
const REFERENCE_SEPARATOR: char = '!';
pub(crate) const ACCOUNT_ID_FIELD: &str = "account id";

const INVALID_INBOX_PAGE: &str = "pull request inbox page number is invalid";
const REPEATED_INBOX_PAGE: &str = "pull request inbox pagination repeated a fetched page";
const INBOX_ITEM_NOT_OPEN: &str = "pull request inbox item is not open";
const INBOX_REFERENCE_MISMATCH: &str =
    "pull request inbox item reference does not match its number";
const INBOX_AUTHOR_MISMATCH: &str =
    "pull request inbox item was not authored by the current account";
const INBOX_REVIEWER_MISMATCH: &str =
    "pull request inbox item does not request review from the current account";

impl GitlabAdapter {
    pub async fn list_pull_request_inbox_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> Result<CapabilityOutcome<PullRequestInboxPage>> {
        if self.scope().instance().kind() != ProviderKind::GitLab {
            return Err(wire::rejected("provider kind"));
        }
        let state = cursor.state();
        cursor.verify(self.scope(), bucket, state)?;
        let account_id =
            wire::positive_number_field(self.scope().account().as_str(), ACCOUNT_ID_FIELD)?;
        let current_page = match cursor.checkpoint() {
            None => FIRST_PAGE,
            Some(checkpoint) => parse_inbox_page(checkpoint, state)?,
        };
        let segments = [MERGE_REQUESTS_SEGMENT];
        let query = inbox_query(bucket, &account_id, state, self.client().clock.as_ref())?;
        let page_cursor = if current_page == FIRST_PAGE {
            PageCursor::First
        } else {
            let mut paged = query.clone();
            paged.push((PAGE_KEY, current_page.to_string()));
            PageCursor::Next(self.scope().instance().origin().resolve(&segments, &paged)?)
        };
        let page = self.client().page(&segments, &query, page_cursor).await?;
        if page.items.len() > MAX_PULL_REQUESTS_PER_PAGE {
            return Err(wire::rejected("merge_requests.nodes"));
        }
        let mut items = Vec::with_capacity(page.items.len());
        for node in &page.items {
            let inbox = parse_inbox_item(node, bucket, &account_id)?;
            if state_in_scope(inbox.item.state, state) {
                items.push(inbox);
            } else if state == PrInboxStateScope::Open {
                return Err(invalid(INBOX_ITEM_NOT_OPEN));
            }
        }
        reject_duplicate_items(items.iter().map(|inbox| &inbox.item))?;
        let next = match page.next {
            None => None,
            Some(next_url) => {
                let next_page = extract_page_number(&next_url)?;
                if next_page <= current_page {
                    return Err(invalid(REPEATED_INBOX_PAGE));
                }
                let page_bound = inbox_page_bound(state);
                let is_truncation_cursor =
                    current_page == page_bound && next_page == page_bound + 1;
                if next_page > page_bound && !is_truncation_cursor {
                    return Err(invalid(INVALID_INBOX_PAGE));
                }
                Some(PullRequestInboxCursor::next(
                    self.scope(),
                    bucket,
                    state,
                    &next_page.to_string(),
                )?)
            }
        };
        Ok(CapabilityOutcome::Available(PullRequestInboxPage::new(items, next, page.rate_limit)?))
    }
}

fn parse_inbox_page(checkpoint: &str, state: PrInboxStateScope) -> Result<u32> {
    let page = checkpoint.parse::<u32>().map_err(|_| invalid(INVALID_INBOX_PAGE))?;
    let canonical = page.to_string() == checkpoint;
    if !canonical || page <= FIRST_PAGE || page > inbox_page_bound(state) {
        return Err(invalid(INVALID_INBOX_PAGE));
    }
    Ok(page)
}

fn inbox_query(
    bucket: PrInboxBucket,
    account_id: &str,
    state: PrInboxStateScope,
    clock: &dyn Clock,
) -> Result<Vec<(&'static str, String)>> {
    let mut query = page_query();
    match state {
        PrInboxStateScope::Open => {
            query.extend(merge_request_filter(bucket, account_id, GITLAB_QUERY_STATE_OPENED));
            query.push((ORDER_BY_KEY, ORDER_BY_CREATED_AT.to_owned()));
        }
        PrInboxStateScope::Recent => {
            query.extend(merge_request_filter(bucket, account_id, GITLAB_QUERY_STATE_ALL));
            query.push((UPDATED_AFTER_KEY, recent_since(clock)?));
            query.push((ORDER_BY_KEY, ORDER_BY_UPDATED_AT.to_owned()));
        }
    }
    query.push((SORT_KEY, SORT_DESCENDING.to_owned()));
    Ok(query)
}

pub(crate) fn merge_request_filter(
    bucket: PrInboxBucket,
    account_id: &str,
    state: &str,
) -> Vec<(&'static str, String)> {
    let mut query = vec![(STATE_KEY, state.to_owned())];
    match bucket {
        PrInboxBucket::Authored => {
            query.push((SCOPE_KEY, SCOPE_CREATED_BY_ME.to_owned()));
        }
        PrInboxBucket::ReviewRequested => {
            query.push((SCOPE_KEY, SCOPE_ALL.to_owned()));
            query.push((REVIEWER_ID_KEY, account_id.to_owned()));
        }
    }
    query.push((NON_ARCHIVED_KEY, NON_ARCHIVED_ONLY.to_owned()));
    query
}

fn parse_inbox_item(
    value: &Value,
    bucket: PrInboxBucket,
    account_id: &str,
) -> Result<PullRequestInboxItem> {
    if !value.is_object() {
        return Err(wire::rejected("merge_requests.item"));
    }
    let project_id = wire::count(value, "project_id")?;
    let item = parse_gitlab_item_for_project(value, &RemoteRepositoryId::from_number(project_id))?;
    let references = wire::object(value, "references")?;
    let full_reference = wire::text(references, "full")?;
    let (full_path, number) = full_reference
        .rsplit_once(REFERENCE_SEPARATOR)
        .ok_or_else(|| invalid(INBOX_REFERENCE_MISMATCH))?;
    if number != item.number.to_string() {
        return Err(invalid(INBOX_REFERENCE_MISMATCH));
    }
    let repository = InboxRepositoryRef::parse(project_id, full_path)?;
    match bucket {
        PrInboxBucket::Authored => {
            let author = wire::object(value, "author")?;
            if wire::count(author, "id")?.to_string() != account_id {
                return Err(invalid(INBOX_AUTHOR_MISMATCH));
            }
        }
        PrInboxBucket::ReviewRequested => {
            let reviewer_ids = wire::list(value, "reviewers")?
                .iter()
                .map(|reviewer| wire::count(reviewer, "id"))
                .collect::<Result<Vec<_>>>()?;
            if !reviewer_ids.iter().any(|reviewer_id| reviewer_id.to_string() == account_id) {
                return Err(invalid(INBOX_REVIEWER_MISMATCH));
            }
        }
    }
    let is_draft = wire::flag(value, "draft")?;
    Ok(PullRequestInboxItem { repository, item, is_draft })
}
