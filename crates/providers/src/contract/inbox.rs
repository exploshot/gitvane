use std::collections::BTreeSet;
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::{PrInboxBucket, PrInboxStateScope};

use crate::contract::time::Clock;
use crate::contract::{
    cursor_history::advance_cursor_history,
    identity::{AccountScope, RemoteRepositoryId, RepositoryLocator},
    sync::{MAX_PULL_REQUESTS_PER_PAGE, PullRequestSyncItem},
};
use crate::transport::pagination::RateLimit;
use crate::wire::invalid;
use shared_types::pull_request_inbox::{
    DASHBOARD_RECENT_PR_MAX_PAGES, DASHBOARD_RECENT_PR_WINDOW_DAYS, MAX_PR_INBOX_PAGES_PER_BUCKET,
};

pub const MAX_INBOX_CURSOR_BYTES: usize = 512;

const UNASSIGNED_REPOSITORY_ID: u64 = 0;
const INVALID_INBOX_REPOSITORY_ID: &str = "pull request inbox repository identifier is invalid";
const INVALID_INBOX_CURSOR: &str = "pull request inbox cursor is invalid";
const REPEATED_INBOX_CURSOR: &str = "pull request inbox cursor repeated the provider page";
const INBOX_CURSOR_HISTORY_LIMIT: &str =
    "pull request inbox cursor history exceeded its page bound";
const INBOX_CURSOR_SCOPE_MISMATCH: &str =
    "pull request inbox cursor does not match the current account";
const INBOX_CURSOR_BUCKET_MISMATCH: &str =
    "pull request inbox cursor does not match the requested bucket";
const INBOX_CURSOR_STATE_MISMATCH: &str =
    "pull request inbox cursor does not match the requested state scope";
const INVALID_RECENT_WINDOW: &str = "pull request inbox recent window is out of range";
const SECONDS_PER_DAY: i64 = 86_400;
const RECENT_SINCE_FORMAT: &str = "%Y-%m-%d";
const INBOX_PAGE_TOO_LARGE: &str = "pull request inbox page exceeds the item bound";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InboxRepositoryRef {
    remote_id: RemoteRepositoryId,
    locator: RepositoryLocator,
}

impl InboxRepositoryRef {
    pub fn parse(remote_id: u64, full_path: &str) -> Result<Self> {
        if remote_id == UNASSIGNED_REPOSITORY_ID {
            return Err(invalid(INVALID_INBOX_REPOSITORY_ID));
        }
        Ok(Self {
            remote_id: RemoteRepositoryId::from_number(remote_id),
            locator: RepositoryLocator::parse(full_path)?,
        })
    }

    pub fn remote_id(&self) -> &RemoteRepositoryId {
        &self.remote_id
    }

    pub fn locator(&self) -> &RepositoryLocator {
        &self.locator
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxItem {
    pub repository: InboxRepositoryRef,
    pub item: PullRequestSyncItem,
    pub is_draft: bool,
}

// see NGG-329: bound to exact account scope and bucket, like NGG-226 sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInboxToken {
    scope: AccountScope,
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
    end_cursor: String,
    seen_cursors: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestInboxCursor {
    First { scope: AccountScope, bucket: PrInboxBucket, state: PrInboxStateScope },
    Next(PullRequestInboxToken),
}

pub fn inbox_page_bound(state: PrInboxStateScope) -> u32 {
    match state {
        PrInboxStateScope::Open => MAX_PR_INBOX_PAGES_PER_BUCKET,
        PrInboxStateScope::Recent => DASHBOARD_RECENT_PR_MAX_PAGES,
    }
}

pub fn recent_since(clock: &dyn Clock) -> Result<String> {
    let since = clock.unix_seconds()? - DASHBOARD_RECENT_PR_WINDOW_DAYS * SECONDS_PER_DAY;
    let stamp =
        chrono::DateTime::from_timestamp(since, 0).ok_or_else(|| invalid(INVALID_RECENT_WINDOW))?;
    Ok(stamp.format(RECENT_SINCE_FORMAT).to_string())
}

pub fn checked_inbox_cursor(raw: &str) -> Result<&str> {
    let acceptable = !raw.is_empty()
        && raw.len() <= MAX_INBOX_CURSOR_BYTES
        && raw.bytes().all(|byte| byte.is_ascii_graphic());
    if !acceptable {
        return Err(invalid(INVALID_INBOX_CURSOR));
    }
    Ok(raw)
}

impl PullRequestInboxCursor {
    pub fn first(scope: &AccountScope, bucket: PrInboxBucket, state: PrInboxStateScope) -> Self {
        Self::First { scope: scope.clone(), bucket, state }
    }

    pub fn next(
        scope: &AccountScope,
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
        end_cursor: &str,
    ) -> Result<Self> {
        Ok(Self::Next(PullRequestInboxToken {
            scope: scope.clone(),
            bucket,
            state,
            end_cursor: checked_inbox_cursor(end_cursor)?.to_owned(),
            seen_cursors: BTreeSet::from([end_cursor.to_owned()]),
        }))
    }

    pub(crate) fn next_page(
        &self,
        scope: &AccountScope,
        bucket: PrInboxBucket,
        end_cursor: &str,
    ) -> Result<Self> {
        let state = self.state();
        let mut next = Self::next(scope, bucket, state, end_cursor)?;
        let next_token = match &mut next {
            Self::Next(token) => token,
            Self::First { .. } => return Err(invalid(INVALID_INBOX_CURSOR)),
        };
        next_token.seen_cursors = match self {
            Self::First { .. } => next_token.seen_cursors.clone(),
            Self::Next(token) => advance_cursor_history(
                &token.seen_cursors,
                end_cursor,
                inbox_page_bound(state) as usize,
                REPEATED_INBOX_CURSOR,
                INBOX_CURSOR_HISTORY_LIMIT,
            )?,
        };
        Ok(next)
    }

    pub fn checkpoint(&self) -> Option<&str> {
        match self {
            Self::First { .. } => None,
            Self::Next(token) => Some(&token.end_cursor),
        }
    }

    pub fn bucket(&self) -> PrInboxBucket {
        match self {
            Self::First { bucket, .. } => *bucket,
            Self::Next(token) => token.bucket,
        }
    }

    pub fn state(&self) -> PrInboxStateScope {
        match self {
            Self::First { state, .. } => *state,
            Self::Next(token) => token.state,
        }
    }

    pub fn verify(
        &self,
        scope: &AccountScope,
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
    ) -> Result<()> {
        let (bound_scope, bound_bucket) = match self {
            Self::First { scope, bucket, .. } => (scope, *bucket),
            Self::Next(token) => (&token.scope, token.bucket),
        };
        if self.state() != state {
            return Err(invalid(INBOX_CURSOR_STATE_MISMATCH));
        }
        if bound_scope != scope {
            return Err(invalid(INBOX_CURSOR_SCOPE_MISMATCH));
        }
        if bound_bucket != bucket {
            return Err(invalid(INBOX_CURSOR_BUCKET_MISMATCH));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct PullRequestInboxPage {
    items: Vec<PullRequestInboxItem>,
    next: Option<PullRequestInboxCursor>,
    rate_limit: RateLimit,
    row_error: Option<Error>,
}

impl PullRequestInboxPage {
    pub fn new(
        items: Vec<PullRequestInboxItem>,
        next: Option<PullRequestInboxCursor>,
        rate_limit: RateLimit,
    ) -> Result<Self> {
        if items.len() > MAX_PULL_REQUESTS_PER_PAGE {
            return Err(invalid(INBOX_PAGE_TOO_LARGE));
        }
        Ok(Self { items, next, rate_limit, row_error: None })
    }

    pub fn with_row_error(self, row_error: Option<Error>) -> Self {
        Self { row_error, ..self }
    }

    pub fn row_error(&self) -> Option<&Error> {
        self.row_error.as_ref()
    }

    pub fn without_rate_limit(self) -> Self {
        Self { rate_limit: RateLimit::default(), ..self }
    }

    pub fn items(&self) -> &[PullRequestInboxItem] {
        &self.items
    }

    pub fn next(&self) -> Option<&PullRequestInboxCursor> {
        self.next.as_ref()
    }

    pub fn rate_limit(&self) -> &RateLimit {
        &self.rate_limit
    }

    pub fn into_parts(
        self,
    ) -> (Vec<PullRequestInboxItem>, Option<PullRequestInboxCursor>, RateLimit) {
        (self.items, self.next, self.rate_limit)
    }
}

// see NGG-336
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxSignal {
    Changed { poll_interval: Option<Duration> },
    Unchanged { poll_interval: Option<Duration> },
    Unsupported,
}
