use serde_json::Value;
use shared_errors::Result;
use shared_types::provider::{
    ProviderActorKind, ProviderPullRequestEvent, ProviderPullRequestEventKind,
};

use crate::contract::identity::RepositoryIdentity;
use crate::github::{borrow_path, page_query, positive_number};
use crate::gitlab::GitlabAdapter;
use crate::pull_request_events::{DatedEvent, finish};
use crate::transport::pagination::PageCursor;
use crate::wire;

const MERGE_REQUESTS_SEGMENT: &str = "merge_requests";
const LABEL_EVENTS_SEGMENT: &str = "resource_label_events";
const NOTES_SEGMENT: &str = "notes";
const COMMITS_SEGMENT: &str = "commits";
const SORT_KEY: &str = "sort";
const SORT_DESCENDING: &str = "desc";
const LABEL_ACTION_ADD: &str = "add";
const COMMITS_NOTE_PREFIX: &str = "added ";
const COMMITS_NOTE_MARKER: &str = " commit";
const REVIEW_REQUEST_NOTE_PREFIX: &str = "requested review from ";
const APPROVAL_NOTE_PREFIX: &str = "approved this merge request";

fn event_actor(value: &Value, field: &str) -> Result<(String, Option<ProviderActorKind>)> {
    let login = wire::text(wire::object(value, field)?, "username")?;
    Ok((login, Some(ProviderActorKind::User)))
}

fn event(
    kind: ProviderPullRequestEventKind,
    value: &Value,
    actor_field: &str,
) -> Result<DatedEvent> {
    let (login, actor_kind) = event_actor(value, actor_field)?;
    DatedEvent::new(kind, &login, actor_kind, &wire::text(value, "created_at")?)
}

fn note_kind(body: &str) -> Option<ProviderPullRequestEventKind> {
    if body.starts_with(COMMITS_NOTE_PREFIX) && body.contains(COMMITS_NOTE_MARKER) {
        Some(ProviderPullRequestEventKind::CommitsPushed)
    } else if body.starts_with(REVIEW_REQUEST_NOTE_PREFIX) {
        Some(ProviderPullRequestEventKind::ReviewRequested)
    } else if body.starts_with(APPROVAL_NOTE_PREFIX) {
        Some(ProviderPullRequestEventKind::Reviewed)
    } else {
        None
    }
}

fn recent_first_query() -> Vec<(&'static str, String)> {
    let mut query = page_query();
    query.push((SORT_KEY, SORT_DESCENDING.to_owned()));
    query
}

impl GitlabAdapter {
    pub async fn pull_request_events(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Vec<ProviderPullRequestEvent>> {
        let mut base = self.repository_path(repository)?;
        base.extend([MERGE_REQUESTS_SEGMENT.into(), positive_number(number)?]);
        let merge_request = self.client().get(&borrow_path(&base)).await?;
        let mut events =
            vec![event(ProviderPullRequestEventKind::Opened, &merge_request, "author")?];

        let mut labels = base.clone();
        labels.push(LABEL_EVENTS_SEGMENT.into());
        let label_page = self
            .client()
            .page(&borrow_path(&labels), &recent_first_query(), PageCursor::First)
            .await?;
        for value in &label_page.items {
            if wire::text(value, "action")? == LABEL_ACTION_ADD {
                events.push(event(ProviderPullRequestEventKind::Labeled, value, "user")?);
            }
        }

        let mut notes = base;
        notes.push(NOTES_SEGMENT.into());
        let note_page = self
            .client()
            .page(&borrow_path(&notes), &recent_first_query(), PageCursor::First)
            .await?;
        for value in &note_page.items {
            if wire::optional_flag(value, "system")? != Some(true) {
                continue;
            }
            let Some(body) = wire::optional_raw(value, "body")? else {
                continue;
            };
            if let Some(kind) = note_kind(body) {
                events.push(event(kind, value, "author")?);
            }
        }
        Ok(finish(events))
    }

    pub async fn commit_count(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<u32>> {
        let mut path = self.repository_path(repository)?;
        path.extend([
            MERGE_REQUESTS_SEGMENT.into(),
            positive_number(number)?,
            COMMITS_SEGMENT.into(),
        ]);
        let page =
            self.client().page(&borrow_path(&path), &page_query(), PageCursor::First).await?;
        if page.next.is_some() {
            return Ok(None);
        }
        let count = u64::try_from(page.items.len()).map_err(|_| wire::rejected(COMMITS_SEGMENT))?;
        crate::pull_request_events::commit_count(Some(count))
    }
}
