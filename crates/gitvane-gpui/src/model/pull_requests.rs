use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestAccount, DashboardPullRequestCounts, DashboardPullRequestFilter,
    DashboardPullRequestGroup, DashboardPullRequestNotice, DashboardPullRequestRow,
    DashboardPullRequests, HiddenByFilter,
};
use shared_errors::{ErrorClass, error_class_for_code};
use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_inbox::PrInboxBucket;
use shared_types::pull_request_ipc::PrReviewDecision;

use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::FilterChip;

const CI_FAILURE_STATES: [&str; 3] = ["failure", "failed", "error"];
const BROWSABLE_SCHEMES: [&str; 2] = ["https://", "http://"];
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;

pub fn is_browsable(url: &str) -> bool {
    BROWSABLE_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
}

pub fn updated_ago(now_seconds: i64, updated_seconds: i64) -> String {
    let elapsed = now_seconds.saturating_sub(updated_seconds).max(0);
    if elapsed < SECONDS_PER_MINUTE {
        copy::AGO_NOW.to_owned()
    } else if elapsed < SECONDS_PER_HOUR {
        format!("{}{}", elapsed / SECONDS_PER_MINUTE, copy::AGO_MINUTES)
    } else if elapsed < SECONDS_PER_DAY {
        format!("{}{}", elapsed / SECONDS_PER_HOUR, copy::AGO_HOURS)
    } else {
        format!("{}{}", elapsed / SECONDS_PER_DAY, copy::AGO_DAYS)
    }
}

pub fn notice_text(notice: DashboardPullRequestNotice) -> &'static str {
    match notice {
        DashboardPullRequestNotice::Reconnect => copy::PR_NOTICE_RECONNECT,
        DashboardPullRequestNotice::NeverSynced => copy::PR_NOTICE_NEVER_SYNCED,
        DashboardPullRequestNotice::Incomplete => copy::PR_NOTICE_INCOMPLETE,
        DashboardPullRequestNotice::Truncated => copy::PR_NOTICE_TRUNCATED,
        DashboardPullRequestNotice::TeamUnavailable => copy::PR_NOTICE_TEAM_UNAVAILABLE,
    }
}

fn is_truncated(notice: DashboardPullRequestNotice) -> bool {
    notice == DashboardPullRequestNotice::Truncated
}

pub fn has_truncated_notice(pull_requests: &DashboardPullRequests) -> bool {
    pull_requests.groups.iter().any(|group| {
        group.notice.is_some_and(is_truncated)
            || group.account_notices.iter().any(|account| is_truncated(account.notice))
    })
}

pub fn filter_label(filter: DashboardPullRequestFilter) -> &'static str {
    match filter {
        DashboardPullRequestFilter::All => copy::PR_FILTER_ALL,
        DashboardPullRequestFilter::ReviewRequested => copy::PR_FILTER_REVIEW,
        DashboardPullRequestFilter::Authored => copy::PR_FILTER_AUTHORED,
    }
}

fn bucket_heading(bucket: PrInboxBucket) -> &'static str {
    match bucket {
        PrInboxBucket::ReviewRequested => copy::PR_GROUP_REVIEW,
        PrInboxBucket::Authored => copy::PR_GROUP_AUTHORED,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PillView {
    pub label: String,
    pub tone: BadgeTone,
}

pub(super) fn author_text(author: Option<&str>) -> String {
    match author {
        Some(login) => login.to_owned(),
        None => copy::PR_UNKNOWN_AUTHOR.to_owned(),
    }
}

pub(super) fn ci_pill(label: String) -> PillView {
    let failed = CI_FAILURE_STATES.contains(&label.to_lowercase().as_str());
    PillView { label, tone: if failed { BadgeTone::Danger } else { BadgeTone::Neutral } }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRowView {
    pub key: String,
    pub connection_id: String,
    pub repository_remote_id: String,
    pub title: String,
    pub repository: String,
    pub number: u64,
    pub reference: String,
    pub pills: Vec<PillView>,
    pub author: Option<String>,
    pub account: Option<String>,
    pub account_unavailable: bool,
    pub updated: Option<String>,
    pub web_url: Option<String>,
    pub detail: PullRequestRowDetail,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestRowDetail {
    pub state: Option<PrQueryState>,
    pub checks: Option<String>,
    pub comments: Option<String>,
    pub branches: Option<String>,
    pub labels: Option<Vec<String>>,
    pub reviewers: Option<Vec<String>>,
    pub decision: Option<PillView>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestGroupView {
    pub bucket: PrInboxBucket,
    pub heading: &'static str,
    pub rows: Vec<PullRequestRowView>,
    pub notice: Option<&'static str>,
    pub account_notices: Vec<String>,
    pub shows_empty_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCardView {
    pub filter: DashboardPullRequestFilter,
    pub counts: DashboardPullRequestCounts,
    pub groups: Vec<PullRequestGroupView>,
    pub chips: Vec<FilterChip>,
    pub hidden: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestCardState {
    Loading,
    Hidden,
    Unavailable,
    Ready(PullRequestCardView),
}

pub(super) fn decision_pill(decision: PrReviewDecision) -> PillView {
    let (label, tone) = match decision {
        PrReviewDecision::Approved => (copy::PR_APPROVED, BadgeTone::Neutral),
        PrReviewDecision::ChangesRequested => (copy::PR_CHANGES_REQUESTED, BadgeTone::Danger),
        PrReviewDecision::ReviewRequired => (copy::PR_REVIEW_REQUIRED, BadgeTone::Warning),
    };
    PillView { label: label.to_owned(), tone }
}

fn pills(row: &DashboardPullRequestRow) -> Vec<PillView> {
    let inbox = &row.inbox_row;
    let draft = inbox
        .is_draft
        .then(|| PillView { label: copy::PR_DRAFT.to_owned(), tone: BadgeTone::Neutral });
    let decision = inbox.pull_request.review_decision.map(decision_pill);
    let ci = inbox.ci_status.clone().map(ci_pill);
    let size = if inbox.change_size_too_large {
        Some(PillView {
            label: copy::PR_CHANGE_SIZE_TOO_LARGE.to_owned(),
            tone: BadgeTone::Warning,
        })
    } else if let Some((additions, deletions)) = inbox.additions.zip(inbox.deletions) {
        Some(PillView {
            label: copy::pr_change_size(additions, deletions),
            tone: BadgeTone::Neutral,
        })
    } else {
        inbox
            .changes_count
            .map(|count| PillView { label: copy::pr_file_count(count), tone: BadgeTone::Neutral })
    };
    [draft, decision, ci, size].into_iter().flatten().collect()
}

fn row_view(
    row: &DashboardPullRequestRow,
    shows_account_login: bool,
    now_seconds: i64,
) -> PullRequestRowView {
    let (account, account_unavailable, web_url) = match &row.account {
        DashboardPullRequestAccount::Connected { login, web_url } => {
            (shows_account_login.then(|| login.clone()), false, Some(web_url.clone()))
        }
        DashboardPullRequestAccount::Unavailable => {
            (Some(copy::PR_ACCOUNT_UNAVAILABLE.to_owned()), true, None)
        }
    };
    let inbox = &row.inbox_row;
    PullRequestRowView {
        key: format!("{}-{}", inbox.connection_id, inbox.pull_request.id),
        connection_id: inbox.connection_id.clone(),
        repository_remote_id: inbox.repository_remote_id.clone(),
        title: inbox.pull_request.title.clone(),
        repository: inbox.repository_full_path.clone(),
        number: row.number,
        reference: format!("{} #{}", inbox.repository_full_path, row.number),
        pills: pills(row),
        author: Some(author_text(inbox.pull_request.author.as_deref())),
        account,
        account_unavailable,
        updated: row.updated_at.map(|updated| updated_ago(now_seconds, updated)),
        web_url,
        detail: PullRequestRowDetail::default(),
    }
}

fn group_view(
    group: &DashboardPullRequestGroup,
    shows_account_login: bool,
    now_seconds: i64,
) -> PullRequestGroupView {
    PullRequestGroupView {
        bucket: group.bucket,
        heading: bucket_heading(group.bucket),
        rows: group
            .rows
            .iter()
            .map(|row| row_view(row, shows_account_login, now_seconds))
            .collect(),
        notice: group.notice.filter(|notice| !is_truncated(*notice)).map(notice_text),
        account_notices: group
            .account_notices
            .iter()
            .filter(|account| !is_truncated(account.notice))
            .map(|account| match &account.login {
                Some(login) => format!("{login}: {}", notice_text(account.notice)),
                None => notice_text(account.notice).to_owned(),
            })
            .collect(),
        shows_empty_line: group.shows_empty_line(),
    }
}

impl PullRequestCardState {
    pub fn from_pull_requests(
        pull_requests: &DashboardPullRequests,
        filter: DashboardPullRequestFilter,
        now_seconds: i64,
    ) -> Self {
        if !pull_requests.accounts_exist {
            return Self::Hidden;
        }
        Self::Ready(PullRequestCardView {
            filter,
            counts: pull_requests.counts,
            groups: pull_requests
                .groups_for(filter)
                .map(|group| group_view(group, pull_requests.shows_account_login, now_seconds))
                .collect(),
            chips: Vec::new(),
            hidden: match pull_requests.hidden_by_filter {
                HiddenByFilter::Count(count) => Some(count),
                HiddenByFilter::NotFiltered | HiddenByFilter::Unavailable(_) => None,
            },
        })
    }

    pub fn with_chips(mut self, chips: Vec<FilterChip>) -> Self {
        if let Self::Ready(view) = &mut self {
            view.chips = chips;
        }
        self
    }
}

const RATE_LIMITED_CODE: &str = "rate_limited";

fn sync_failure_reason(code: &str) -> &'static str {
    if code == RATE_LIMITED_CODE {
        return copy::PR_SYNC_REASON_RATE_LIMITED;
    }
    match error_class_for_code(code) {
        Some(ErrorClass::Credential) => copy::PR_SYNC_REASON_CREDENTIAL,
        Some(ErrorClass::NotFound) => copy::PR_SYNC_REASON_NOT_FOUND,
        Some(ErrorClass::Transport) => copy::PR_SYNC_REASON_TRANSPORT,
        Some(ErrorClass::Refused) => copy::PR_SYNC_REASON_REFUSED,
        Some(ErrorClass::Busy | ErrorClass::Unavailable) => copy::PR_SYNC_REASON_UNAVAILABLE,
        Some(ErrorClass::InvalidInput) => copy::PR_SYNC_REASON_REJECTED,
        Some(ErrorClass::Conflict | ErrorClass::Internal) | None => copy::PR_SYNC_REASON_UNEXPECTED,
    }
}

pub fn sync_failure_detail(
    pull_requests: Option<&DashboardPullRequests>,
    provider_account_id: &str,
    code: Option<&str>,
) -> String {
    let account =
        match pull_requests.and_then(|loaded| loaded.account_identities.get(provider_account_id)) {
            Some(identity) => copy::pr_sync_account(identity.kind.label(), &identity.login),
            None => copy::PR_SYNC_ACCOUNT_UNKNOWN.to_owned(),
        };
    match code {
        Some(code) => copy::pr_sync_failure_detail(&account, sync_failure_reason(code)),
        None => account,
    }
}

pub fn state_pill(state: &PrQueryState) -> PillView {
    let (label, tone) = match state {
        PrQueryState::Open => (copy::REPO_PR_STATE_OPEN, BadgeTone::Success),
        PrQueryState::Merged => (copy::REPO_PR_STATE_MERGED, BadgeTone::Neutral),
        PrQueryState::Closed => (copy::REPO_PR_STATE_CLOSED, BadgeTone::Neutral),
        PrQueryState::Locked => (copy::REPO_PR_STATE_LOCKED, BadgeTone::Neutral),
    };
    PillView { label: label.to_owned(), tone }
}
