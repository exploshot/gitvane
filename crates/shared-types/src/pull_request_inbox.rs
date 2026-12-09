use shared_errors::{Error, Result};

use crate::{
    pr_query::{PrQuery, PrQueryState},
    pull_request_ipc::NormalizedPullRequest,
    saved_pr_view_ipc::{SavedPrViewOrigin, SavedPrViewRejectionReason},
    team_membership::PrTeamMembershipStatus,
};

// see NGG-3539
pub const MAX_PR_INBOX_PAGES_PER_BUCKET: u32 = 17;
// see NGG-2755
pub const DASHBOARD_RECENT_PR_WINDOW_DAYS: i64 = 30;
pub const DASHBOARD_RECENT_PR_MAX_PAGES: u32 = 4;
pub const MIN_PR_INBOX_LIST_LIMIT: u32 = 1;
pub const PR_INBOX_LIST_LIMIT: u32 = 1_000;
pub const MAX_CONDITIONAL_REQUEST_KEY_BYTES: usize = 2_048;
pub const MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES: usize = 1_024;
pub const MAX_CONDITIONAL_VALIDATOR_BYTES: usize = 256;
pub const MAX_CONDITIONAL_VALIDATORS: usize = 64;
pub const PR_INBOX_CHANGED_EVENT: &str = "pr-inbox-changed";

const INVALID_ACCOUNT_SCOPE: &str = "conditional validator account scope is invalid";
const INVALID_REQUEST_KEY: &str = "conditional validator request key is invalid";
const INVALID_ETAG: &str = "conditional validator etag is invalid";
const INVALID_LAST_MODIFIED: &str = "conditional validator last-modified is invalid";
const MISSING_VALIDATOR: &str = "conditional validator record carries no validator";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrInboxBucket {
    Authored,
    ReviewRequested,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrInboxStateScope {
    Open,
    Recent,
}

pub const PR_INBOX_STATE_SCOPES: [PrInboxStateScope; 2] =
    [PrInboxStateScope::Open, PrInboxStateScope::Recent];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxStateCounts {
    pub open: usize,
    pub closed: usize,
    pub merged: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxRow {
    pub pull_request: NormalizedPullRequest,
    pub ci_status: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changes_count: Option<i64>,
    pub change_size_too_large: bool,
    pub is_draft: bool,
    pub connection_id: String,
    pub provider_account_id: String,
    pub provider_kind: crate::provider::ProviderKind,
    pub provider_host: String,
    pub repository_remote_id: String,
    pub repository_full_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum PrInboxAccountState {
    NeverSynced,
    Partial,
    Complete,
    Truncated,
    Failed { reason: PrInboxStaleReason },
    ReconnectRequired,
    CredentialPending,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxProviderFailure {
    pub code: String,
    pub status_code: Option<u16>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PrInboxStaleReason {
    RefreshStalled,
    Authentication,
    RateLimited {
        #[serde(rename = "resetAt")]
        reset_at: Option<i64>,
    },
    Offline,
    Provider(PrInboxProviderFailure),
    InvalidPage,
    PageCap,
}

// see NGG-329
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxAccountStatus {
    pub connection_id: String,
    pub provider_account_id: Option<String>,
    pub bucket: Option<PrInboxBucket>,
    pub state: PrInboxAccountState,
    pub last_complete_at: Option<i64>,
    #[serde(default)]
    pub team_membership: Option<PrTeamMembershipStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxPage {
    pub bucket: PrInboxBucket,
    pub items: Vec<PrInboxRow>,
    pub authored_count: usize,
    pub review_requested_count: usize,
    pub all_count: usize,
    pub state_counts: PrInboxStateCounts,
    pub truncated: bool,
    pub accounts: Vec<PrInboxAccountStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxSyncSummary {
    pub accounts: Vec<PrInboxAccountStatus>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxChangedEvent {
    pub connection_ids: Vec<String>,
    pub repositories: Vec<PrInboxChangedRepository>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxChangedRepository {
    pub connection_id: String,
    pub remote_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxAccountPollInterval {
    pub connection_id: String,
    pub seconds: u32,
}

// see NGG-336
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxPollOutcome {
    pub changed: bool,
    pub next_poll_after_seconds: u32,
    pub account_poll_intervals: Vec<PrInboxAccountPollInterval>,
    pub changed_connection_ids: Vec<String>,
    pub changed_repositories: Vec<PrInboxChangedRepository>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxFilter {
    pub query: Option<PrQuery>,
    pub include_drafts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxListRequest {
    pub bucket: PrInboxBucket,
    pub state: PrQueryState,
    pub filter: PrInboxFilter,
    pub limit: u32,
    #[serde(default)]
    pub provider_account_id: Option<String>,
    #[serde(default)]
    pub connection_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrInboxFilterDto {
    pub id: String,
    pub name: String,
    pub filter: PrInboxFilter,
    pub sort_order: i32,
    pub updated_at: i64,
    pub origin: SavedPrViewOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrInboxFilterInput {
    pub id: Option<String>,
    pub name: String,
    pub filter: PrInboxFilter,
    pub sort_order: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrInboxFilterRejectionDto {
    pub id: String,
    pub name: String,
    pub sort_order: i32,
    pub origin: SavedPrViewOrigin,
    pub reason: SavedPrViewRejectionReason,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPrInboxFilterPage {
    pub filters: Vec<SavedPrInboxFilterDto>,
    pub rejected: Vec<SavedPrInboxFilterRejectionDto>,
    pub limit: u32,
    pub truncated: bool,
}

// see NGG-329: restored on launch when the active filter was never saved
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrInboxLastUsedFilter {
    pub bucket: PrInboxBucket,
    pub filter: PrInboxFilter,
    pub saved_filter_id: Option<String>,
    pub updated_at: i64,
}

// see NGG-336: latest validator per (account scope, request key); no history
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireConditionalValidatorRecord")]
pub struct ConditionalValidatorRecord {
    account_scope: String,
    request_key: String,
    etag: Option<String>,
    last_modified: Option<String>,
    stored_at: i64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireConditionalValidatorRecord {
    account_scope: String,
    request_key: String,
    etag: Option<String>,
    last_modified: Option<String>,
    stored_at: i64,
}

fn visible_ascii(raw: &str, max_bytes: usize) -> bool {
    !raw.is_empty() && raw.len() <= max_bytes && raw.bytes().all(|byte| byte.is_ascii_graphic())
}

fn printable_ascii(raw: &str, max_bytes: usize) -> bool {
    !raw.is_empty()
        && raw.len() <= max_bytes
        && raw.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ')
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

impl TryFrom<WireConditionalValidatorRecord> for ConditionalValidatorRecord {
    type Error = Error;

    fn try_from(wire: WireConditionalValidatorRecord) -> Result<Self> {
        if !printable_ascii(&wire.account_scope, MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES) {
            return Err(invalid(INVALID_ACCOUNT_SCOPE));
        }
        if !visible_ascii(&wire.request_key, MAX_CONDITIONAL_REQUEST_KEY_BYTES) {
            return Err(invalid(INVALID_REQUEST_KEY));
        }
        if wire.etag.is_none() && wire.last_modified.is_none() {
            return Err(invalid(MISSING_VALIDATOR));
        }
        if wire
            .etag
            .as_deref()
            .is_some_and(|etag| !visible_ascii(etag, MAX_CONDITIONAL_VALIDATOR_BYTES))
        {
            return Err(invalid(INVALID_ETAG));
        }
        if wire
            .last_modified
            .as_deref()
            .is_some_and(|value| !printable_ascii(value, MAX_CONDITIONAL_VALIDATOR_BYTES))
        {
            return Err(invalid(INVALID_LAST_MODIFIED));
        }
        Ok(Self {
            account_scope: wire.account_scope,
            request_key: wire.request_key,
            etag: wire.etag,
            last_modified: wire.last_modified,
            stored_at: wire.stored_at,
        })
    }
}

impl ConditionalValidatorRecord {
    pub fn new(
        account_scope: String,
        request_key: String,
        etag: Option<String>,
        last_modified: Option<String>,
        stored_at: i64,
    ) -> Result<Self> {
        Self::try_from(WireConditionalValidatorRecord {
            account_scope,
            request_key,
            etag,
            last_modified,
            stored_at,
        })
    }

    pub fn account_scope(&self) -> &str {
        &self.account_scope
    }

    pub fn request_key(&self) -> &str {
        &self.request_key
    }

    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    pub fn last_modified(&self) -> Option<&str> {
        self.last_modified.as_deref()
    }

    pub fn stored_at(&self) -> i64 {
        self.stored_at
    }
}
