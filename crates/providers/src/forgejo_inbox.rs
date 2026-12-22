use std::collections::HashMap;

use futures_util::stream::{self, StreamExt};
use reqwest::StatusCode;
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::{PrInboxBucket, PrInboxStateScope};

use crate::contract::{
    capability::CapabilityOutcome,
    inbox::{
        InboxRepositoryRef, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage,
        recent_since,
    },
    sync::{MAX_PULL_REQUESTS_PER_PAGE, ParsedPullRequest, resolve_parsed},
    time::Timestamp,
};
use crate::forgejo::{ForgejoAdapter, PULLS_SEGMENT, extended};
use crate::forgejo_sync::parse_record;
use crate::github::{borrow_path, positive_number};
use crate::github_inbox::state_in_scope;
use crate::gitlab_inbox::{following_inbox_cursor, inbox_page_number};
use crate::gitlab_sync::reject_duplicate_items;
use crate::wire;

const SEARCH_PATH: [&str; 3] = ["repos", "issues", "search"];
const DETAIL_REQUESTS: usize = 4;
const START_OF_DAY: &str = "T00:00:00Z";
const MAX_HELD_ROWS: usize = 4_000;
const HELD_ROWS_POISONED: &str = "pull request inbox row cache lock failed";

type InboxRowKey = (PrInboxBucket, PrInboxStateScope, InboxRepositoryRef, u64);
type InboxRow = (Timestamp, Option<PullRequestInboxItem>);
pub(crate) type InboxRows = HashMap<InboxRowKey, InboxRow>;

impl ForgejoAdapter {
    pub async fn list_pull_request_inbox_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> Result<CapabilityOutcome<PullRequestInboxPage>> {
        let scope = self.rest().scope();
        let state = cursor.state();
        cursor.verify(scope, bucket, state)?;
        let current_page = inbox_page_number(&cursor)?;
        let query = self.inbox_query(bucket, state)?;
        let page = self.client().numbered_page(&SEARCH_PATH, &query, current_page).await?;
        if page.items.len() > MAX_PULL_REQUESTS_PER_PAGE {
            return Err(wire::rejected("issues.search"));
        }
        let found: Vec<Result<Option<PullRequestInboxItem>>> = stream::iter(page.items)
            .map(|row| async move { self.inbox_item(&row, bucket, state).await })
            .buffered(DETAIL_REQUESTS)
            .collect()
            .await;
        let mut items: Vec<PullRequestInboxItem> = Vec::with_capacity(found.len());
        let mut row_error = None;
        for row in found {
            match row {
                Ok(item) => items.extend(item),
                Err(error) => row_error = row_error.or(Some(error)),
            }
        }
        reject_duplicate_items(items.iter().map(|inbox| &inbox.item))?;
        let next = page
            .next
            .map(|url| following_inbox_cursor(scope, bucket, state, current_page, &url))
            .transpose()?;
        let page = PullRequestInboxPage::new(items, next, page.rate_limit)?;
        Ok(CapabilityOutcome::Available(page.with_row_error(row_error)))
    }

    fn inbox_query(
        &self,
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
    ) -> Result<Vec<(&'static str, String)>> {
        let mut query = self.client().page_query();
        let involvement = match bucket {
            PrInboxBucket::Authored => "created",
            PrInboxBucket::ReviewRequested => "review_requested",
        };
        query.extend([("type", PULLS_SEGMENT.to_owned()), (involvement, true.to_string())]);
        match state {
            PrInboxStateScope::Open => query.push(("state", "open".to_owned())),
            PrInboxStateScope::Recent => {
                let since = recent_since(self.client().clock.as_ref())?;
                query.extend([
                    ("state", "all".to_owned()),
                    ("since", format!("{since}{START_OF_DAY}")),
                ]);
            }
        }
        Ok(query)
    }

    // see NGG-4244: the search rows carry no head, base or reviewers.
    async fn inbox_item(
        &self,
        found: &Value,
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
    ) -> Result<Option<PullRequestInboxItem>> {
        let listed = wire::object(found, "repository")?;
        let repository = InboxRepositoryRef::parse(
            wire::count(listed, "id")?,
            &wire::text(listed, "full_name")?,
        )?;
        let number = wire::count(found, "number")?;
        let updated_at = Timestamp::from_field(found, "updated_at")?;
        let key = (bucket, state, repository.clone(), number);
        if let Some((_, item)) = self.held_row(&key, &updated_at)? {
            return Ok(item);
        }
        let (owner, name) = repository.locator().require_flat()?;
        let base = ["repos".to_owned(), owner.to_owned(), name.to_owned()];
        let path = extended(&base, &[PULLS_SEGMENT, &positive_number(number)?]);
        let row = match self.client().get(&borrow_path(&path)).await {
            Ok(row) => row,
            Err(Error::ProviderResponse { status_code, .. })
                if status_code == StatusCode::NOT_FOUND.as_u16() =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let instance = self.rest().scope().instance();
        let ParsedPullRequest::Synced(item) =
            resolve_parsed(parse_record(&row, instance, repository.remote_id()))?
        else {
            return self.hold_row(key, updated_at, None);
        };
        let target = wire::object(wire::object(&row, "base")?, "repo")?;
        let listed = state_in_scope(item.state, state)
            && self.belongs_to(&row, bucket)?
            && wire::optional_flag(target, "archived")? != Some(true);
        if !listed {
            return self.hold_row(key, updated_at, None);
        }
        let mut item = *item;
        item.review_decision = self.decision_at(&base, number).await?;
        let is_draft = item.display.draft == Some(true);
        self.hold_row(key, updated_at, Some(PullRequestInboxItem { repository, item, is_draft }))
    }

    fn held_row(&self, key: &InboxRowKey, updated_at: &Timestamp) -> Result<Option<InboxRow>> {
        let rows = self.inbox_rows.lock().map_err(|_| wire::invalid(HELD_ROWS_POISONED))?;
        Ok(rows.get(key).filter(|(held_at, _)| held_at == updated_at).cloned())
    }

    fn hold_row(
        &self,
        key: InboxRowKey,
        updated_at: Timestamp,
        item: Option<PullRequestInboxItem>,
    ) -> Result<Option<PullRequestInboxItem>> {
        let mut rows = self.inbox_rows.lock().map_err(|_| wire::invalid(HELD_ROWS_POISONED))?;
        if rows.len() >= MAX_HELD_ROWS {
            rows.clear();
        }
        rows.insert(key, (updated_at, item.clone()));
        Ok(item)
    }

    fn belongs_to(&self, row: &Value, bucket: PrInboxBucket) -> Result<bool> {
        match bucket {
            PrInboxBucket::Authored => self.is_viewer(row),
            PrInboxBucket::ReviewRequested => {
                let requested = |field: &'static str| {
                    row.get(field)
                        .filter(|rows| !rows.is_null())
                        .map(|rows| wire::root_list(rows, field))
                };
                let teams = requested("requested_reviewers_teams").transpose()?;
                let users = requested("requested_reviewers").transpose()?;
                let viewer = self.rest().scope().account().as_str();
                let asked = users
                    .into_iter()
                    .flatten()
                    .map(|user| wire::count(user, "id"))
                    .collect::<Result<Vec<_>>>()?;
                Ok(teams.is_some_and(|teams| !teams.is_empty())
                    || asked.iter().any(|id| id.to_string() == viewer))
            }
        }
    }
}
