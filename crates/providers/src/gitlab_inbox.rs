use serde_json::Value;
use shared_errors::Result;
use shared_types::{MAX_PR_INBOX_PAGES_PER_BUCKET, PrInboxBucket};

use crate::contract::{
    capability::CapabilityOutcome,
    identity::{ProviderKind, RemoteRepositoryId},
    inbox::{
        InboxRepositoryRef, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage,
    },
    sync::{MAX_PULL_REQUESTS_PER_PAGE, PullRequestSyncState},
};
use crate::github::page_query;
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
pub(crate) const SORT_KEY: &str = "sort";
pub(crate) const SORT_DESCENDING: &str = "desc";

const FIRST_PAGE: u32 = 1;
const PAGE_AFTER_CAP: u32 = MAX_PR_INBOX_PAGES_PER_BUCKET + 1;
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
        cursor.verify(self.scope(), bucket)?;
        let account_id =
            wire::positive_number_field(self.scope().account().as_str(), ACCOUNT_ID_FIELD)?;
        let current_page = match cursor.checkpoint() {
            None => FIRST_PAGE,
            Some(checkpoint) => parse_inbox_page(checkpoint)?,
        };
        let segments = [MERGE_REQUESTS_SEGMENT];
        let query = inbox_query(bucket, &account_id);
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
        let items = page
            .items
            .iter()
            .map(|node| parse_inbox_item(node, bucket, &account_id))
            .collect::<Result<Vec<_>>>()?;
        reject_duplicate_items(items.iter().map(|inbox| &inbox.item))?;
        let next = match page.next {
            None => None,
            Some(next_url) => {
                let next_page = extract_page_number(&next_url)?;
                if next_page <= current_page {
                    return Err(invalid(REPEATED_INBOX_PAGE));
                }
                let is_truncation_cursor =
                    current_page == MAX_PR_INBOX_PAGES_PER_BUCKET && next_page == PAGE_AFTER_CAP;
                if next_page > MAX_PR_INBOX_PAGES_PER_BUCKET && !is_truncation_cursor {
                    return Err(invalid(INVALID_INBOX_PAGE));
                }
                Some(PullRequestInboxCursor::next(self.scope(), bucket, &next_page.to_string())?)
            }
        };
        Ok(CapabilityOutcome::Available(PullRequestInboxPage::new(items, next, page.rate_limit)?))
    }
}

fn parse_inbox_page(checkpoint: &str) -> Result<u32> {
    let page = checkpoint.parse::<u32>().map_err(|_| invalid(INVALID_INBOX_PAGE))?;
    let canonical = page.to_string() == checkpoint;
    if !canonical || page <= FIRST_PAGE || page > MAX_PR_INBOX_PAGES_PER_BUCKET {
        return Err(invalid(INVALID_INBOX_PAGE));
    }
    Ok(page)
}

fn inbox_query(bucket: PrInboxBucket, account_id: &str) -> Vec<(&'static str, String)> {
    let mut query = page_query();
    query.extend(open_merge_request_filter(bucket, account_id));
    query.push((ORDER_BY_KEY, ORDER_BY_CREATED_AT.to_owned()));
    query.push((SORT_KEY, SORT_DESCENDING.to_owned()));
    query
}

pub(crate) fn open_merge_request_filter(
    bucket: PrInboxBucket,
    account_id: &str,
) -> Vec<(&'static str, String)> {
    let mut query = vec![(STATE_KEY, GITLAB_QUERY_STATE_OPENED.to_owned())];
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
    if item.state != PullRequestSyncState::Open {
        return Err(invalid(INBOX_ITEM_NOT_OPEN));
    }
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
