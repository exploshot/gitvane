use crate::symbols;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::SystemTime;

use gitvane_core::dashboard_pull_requests::{
    DashboardInboxFailure, DashboardPullRequestAccount, DashboardPullRequestCounts,
    DashboardPullRequestFilter, DashboardPullRequestGroup, DashboardPullRequestNotice,
    DashboardPullRequestRow, DashboardPullRequests, HiddenByFilter,
};
use gitvane_core::pr_fact_refresh::{ACCESS_DENIED_CODE, APP_BLOCKED_CODE, sync_error_code};
use gitvane_core::provider_commands::ReferenceUrls;
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_errors::{
    BACKGROUND_RESERVE_CODE, Error, ErrorClass, RATE_LIMITED_CODE, SECONDARY_RATE_LIMITED_CODE,
    error_class_for_code,
};
use shared_types::ViewerTeams;
use shared_types::check_outcome::{CheckOutcome, FORK_PIPELINE_NOT_COUNTED};
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderMergeMethod;
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxStateCounts};
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrReviewDecision, PullRequestMergeability, PullRequestReviewerDisplay,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
use shared_types::text_safety::is_bidi_control;
use store::team_organizations;

use crate::atoms::{AvatarSource, BadgeTone, StatusKind};
use crate::copy;
use crate::model::FilterChip;
use crate::model::ReviewVerdict;
use crate::model::TooltipCard;
use crate::model::person_picture::login_picture;
use crate::model::pr_list_query::{PrListSort, ReviewBucket, RowFacts, has_reviewed};
use crate::model::pull_request_defer::Deferrals;
use crate::model::repository_pull_requests::{PullRequestStateFilter, count_text};
use crate::model::times::{
    MILLIS_PER_SECOND, SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE, absolute_label,
    epoch_seconds,
};
use crate::theme;
use gitvane_core::pull_request_deferrals::{
    format_defer_minutes, pull_request_key, remaining_minutes,
};

const LABEL_COLOR_HEX_DIGITS: usize = 6;
const HEX_RADIX: u32 = 16;
const BROWSABLE_SCHEMES: [&str; 2] = ["https://", "http://"];

pub fn is_browsable(url: &str) -> bool {
    BROWSABLE_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
}

pub fn updated_ago(now_seconds: i64, updated_seconds: i64) -> String {
    let elapsed = now_seconds.saturating_sub(updated_seconds).max(0);
    if elapsed < SECONDS_PER_MINUTE {
        copy::AGO_NOW.to_owned()
    } else if elapsed < SECONDS_PER_HOUR {
        copy::ago_minutes(elapsed / SECONDS_PER_MINUTE)
    } else if elapsed < SECONDS_PER_DAY {
        copy::ago_hours(elapsed / SECONDS_PER_HOUR)
    } else {
        copy::ago_days(elapsed / SECONDS_PER_DAY)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OfflineMark {
    pub synced_at: Option<i64>,
    pub ready: bool,
    pub queued: usize,
    pub conflicts: usize,
    pub reviewing: bool,
}

pub type OfflineMarks = std::collections::HashMap<u64, OfflineMark>;

pub type RepositoryOfflineMarks =
    std::collections::HashMap<String, std::collections::HashMap<String, OfflineMarks>>;

fn row_mark<'a>(
    marks: &'a RepositoryOfflineMarks,
    row: &PullRequestRowView,
) -> Option<&'a OfflineMark> {
    marks
        .get(&row.connection_id)
        .and_then(|connection| connection.get(&row.repository_remote_id))
        .and_then(|repository| repository.get(&row.number))
}

pub fn open_offline_synced_at(
    marks: &OfflineMarks,
    open_numbers: impl IntoIterator<Item = u64>,
) -> Option<Option<i64>> {
    let ready: Vec<&OfflineMark> = open_numbers
        .into_iter()
        .map(|number| marks.get(&number).filter(|mark| mark.ready))
        .collect::<Option<_>>()?;
    (!ready.is_empty()).then(|| ready.iter().filter_map(|mark| mark.synced_at).min())
}

pub fn row_has_outbox(marks: &RepositoryOfflineMarks, row: &PullRequestRowView) -> bool {
    row_mark(marks, row).is_some_and(|mark| mark.has_outbox())
}

pub fn row_review_pending(marks: &RepositoryOfflineMarks, row: &PullRequestRowView) -> bool {
    row_mark(marks, row).is_some_and(|mark| mark.reviewing)
}

pub fn row_offline_texts(
    marks: &RepositoryOfflineMarks,
    row: &PullRequestRowView,
    now_seconds: i64,
) -> Vec<String> {
    row_mark(marks, row).map(|mark| mark.texts(now_seconds)).into_iter().flatten().collect()
}

impl OfflineMark {
    pub fn has_outbox(&self) -> bool {
        self.has_conflicts() || self.queued > 0 || self.reviewing
    }

    pub fn has_conflicts(&self) -> bool {
        self.conflicts > 0
    }

    pub fn texts(&self, now_seconds: i64) -> Vec<String> {
        [
            self.ready.then(|| copy::OFFLINE_READY.as_str().to_owned()),
            self.reviewing.then(|| copy::OFFLINE_REVIEW_SUBMITTING.as_str().to_owned()),
            self.synced_at.map(|synced| copy::offline_synced(updated_ago(now_seconds, synced))),
            (self.queued > 0).then(|| copy::offline_queued(self.queued)),
            self.has_conflicts()
                .then(|| copy::common_count_one_conflict_other_conflicts(self.conflicts)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

pub fn notice_text(notice: DashboardPullRequestNotice, now: i64) -> String {
    match notice {
        DashboardPullRequestNotice::Reconnect => copy::PR_NOTICE_RECONNECT.to_owned(),
        DashboardPullRequestNotice::NeverSynced => copy::PR_NOTICE_NEVER_SYNCED.to_owned(),
        DashboardPullRequestNotice::Incomplete(_) => copy::PR_NOTICE_INCOMPLETE.to_owned(),
        DashboardPullRequestNotice::RateLimited { reset_at } => {
            match reset_at.and_then(|seconds| reset_label(seconds, now)) {
                Some(time) => copy::pr_notice_rate_limited_at(&time),
                None => copy::PR_NOTICE_RATE_LIMITED_NO_RESET.to_owned(),
            }
        }
        DashboardPullRequestNotice::Truncated => copy::PR_NOTICE_TRUNCATED.to_owned(),
        DashboardPullRequestNotice::TeamUnavailable => copy::PR_NOTICE_TEAM_UNAVAILABLE.to_owned(),
        DashboardPullRequestNotice::TeamCurrent { teams } => copy::pr_notice_team_current(teams),
        DashboardPullRequestNotice::TeamRefreshed { teams } => {
            copy::pr_notice_team_refreshed(teams)
        }
    }
}

fn notice_reason(notice: DashboardPullRequestNotice) -> Option<::texts::Text> {
    match notice {
        DashboardPullRequestNotice::Incomplete(failure) => Some(match failure {
            DashboardInboxFailure::Authentication => copy::PR_NOTICE_REASON_AUTHENTICATION,
            DashboardInboxFailure::Offline => copy::PR_NOTICE_REASON_OFFLINE,
            DashboardInboxFailure::RefreshStalled => copy::PR_NOTICE_REASON_STALLED,
            DashboardInboxFailure::InvalidPage => copy::PR_NOTICE_REASON_INVALID_PAGE,
            DashboardInboxFailure::PageLimitReached => copy::PR_NOTICE_REASON_PAGE_LIMIT,
            DashboardInboxFailure::Provider | DashboardInboxFailure::Other => {
                copy::PR_NOTICE_REASON_OTHER
            }
        }),
        DashboardPullRequestNotice::Reconnect
        | DashboardPullRequestNotice::NeverSynced
        | DashboardPullRequestNotice::RateLimited { .. }
        | DashboardPullRequestNotice::Truncated
        | DashboardPullRequestNotice::TeamUnavailable
        | DashboardPullRequestNotice::TeamCurrent { .. }
        | DashboardPullRequestNotice::TeamRefreshed { .. } => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestNotice {
    pub text: String,
    pub login: Option<String>,
    pub reason: Option<&'static str>,
    pub cause: Option<String>,
}

impl PullRequestNotice {
    pub fn detail(&self) -> Option<String> {
        let parts: Vec<&str> = self
            .login
            .as_deref()
            .into_iter()
            .chain(self.reason)
            .chain(self.cause.as_deref())
            .collect();
        (!parts.is_empty()).then(|| parts.join(symbols::PR_NOTICE_DETAIL_SEPARATOR))
    }

    pub fn identity(&self) -> String {
        match self.detail() {
            Some(detail) => format!("{detail}: {}", self.text),
            None => self.text.clone(),
        }
    }
}

fn collect_notices<'a>(
    groups: impl Iterator<Item = &'a DashboardPullRequestGroup>,
    announced: impl Fn(DashboardPullRequestNotice, Option<i64>) -> bool,
    now: i64,
) -> Vec<PullRequestNotice> {
    let mut notices = Vec::new();
    for group in groups {
        let account_notices: Vec<_> = group
            .account_notices
            .iter()
            .map(|account| {
                let (login, cause) = (account.login.clone(), account.cause.clone());
                (account.notice, login, cause, account.failed_at)
            })
            .collect();
        let group_notice = group
            .notice
            .filter(|notice| !account_notices.iter().any(|(existing, ..)| existing == notice))
            .map(|notice| (notice, None, None, None));
        for (notice, login, cause, _) in
            group_notice.into_iter().chain(account_notices).filter(|(notice, .., failed_at)| {
                announced(*notice, *failed_at)
                    && !(group.has_more && *notice == DashboardPullRequestNotice::Truncated)
            })
        {
            let notice = PullRequestNotice {
                text: notice_text(notice, now),
                login,
                reason: notice_reason(notice).map(|text| text.as_str()),
                cause,
            };
            if !notices.contains(&notice) {
                notices.push(notice);
            }
        }
    }
    notices
}

pub fn has_failure_before(pull_requests: &DashboardPullRequests, started_at: i64) -> bool {
    pull_requests
        .groups
        .iter()
        .flat_map(|group| &group.account_notices)
        .any(|account| account.failed_at.is_some_and(|at| at < started_at))
}

pub fn pull_request_notices(
    pull_requests: &DashboardPullRequests,
    sweep_starts: bool,
    started_at: i64,
) -> Vec<PullRequestNotice> {
    let stalled = DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::RefreshStalled);
    collect_notices(
        pull_requests.groups.iter(),
        |notice, failed_at| {
            !(notice.is_informational()
                || sweep_starts && notice == stalled
                || failed_at.is_some_and(|at| at < started_at))
        },
        epoch_seconds(SystemTime::now()),
    )
}

pub fn filter_label(filter: DashboardPullRequestFilter) -> ::texts::Text {
    match filter {
        DashboardPullRequestFilter::All => copy::COMMON_ALL,
        DashboardPullRequestFilter::ReviewRequested => copy::PR_FILTER_REVIEW,
        DashboardPullRequestFilter::Authored => copy::PR_FILTER_AUTHORED,
    }
}

fn bucket_heading(bucket: PrInboxBucket) -> ::texts::Text {
    match bucket {
        PrInboxBucket::ReviewRequested => copy::COMMON_REVIEW_REQUESTED,
        PrInboxBucket::Authored => copy::PR_GROUP_AUTHORED,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerView {
    pub login: String,
    pub team: bool,
    pub removable: bool,
    pub avatar: Option<AvatarSource>,
    pub state: Option<PillView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PillView {
    pub label: String,
    pub tone: BadgeTone,
}

impl PillView {
    pub fn new(label: impl Into<String>, tone: BadgeTone) -> Self {
        Self { label: label.into(), tone }
    }
}

pub(super) fn author_text(author: Option<&str>) -> String {
    match author {
        Some(login) => login.to_owned(),
        None => copy::COMMON_UNKNOWN_AUTHOR.to_owned(),
    }
}

const ROLLUP_FAILURE: &str = "failure";
const ROLLUP_RUNNING: &str = "running";
const ROLLUP_CANCELLED: &str = "cancelled";
const ROLLUP_SUCCESS: &str = "success";

pub(super) fn ci_pill(label: String) -> PillView {
    let tone = match ci_tone(&label) {
        alert @ (BadgeTone::Danger | BadgeTone::Warning) => alert,
        _ => BadgeTone::Neutral,
    };
    PillView::new(ci_text(label), tone)
}

fn ci_text(rollup: String) -> String {
    let text = match CheckOutcome::of(&rollup) {
        CheckOutcome::Passed => copy::PR_CHECKS_PASSED,
        CheckOutcome::Failed => copy::COMMON_CHECKS_FAILED,
        CheckOutcome::Cancelled => copy::PR_CHECKS_CANCELLED,
        CheckOutcome::Running => copy::PR_CHECKS_RUNNING,
        CheckOutcome::Pending => copy::PR_CHECKS_WAITING,
        CheckOutcome::Neutral if rollup == FORK_PIPELINE_NOT_COUNTED => copy::PR_CI_IN_FORK,
        CheckOutcome::Neutral | CheckOutcome::Unknown => return rollup,
    };
    text.to_owned()
}

pub(super) fn change_pill(additions: i64, deletions: i64) -> PillView {
    PillView::new(copy::pr_change_size(additions, deletions), BadgeTone::Neutral)
}

pub(super) fn ci_tone(rollup: &str) -> BadgeTone {
    match CheckOutcome::of(rollup) {
        CheckOutcome::Passed => BadgeTone::Success,
        CheckOutcome::Failed => BadgeTone::Danger,
        CheckOutcome::Cancelled => BadgeTone::Warning,
        CheckOutcome::Running => BadgeTone::Info,
        CheckOutcome::Neutral | CheckOutcome::Pending | CheckOutcome::Unknown => BadgeTone::Neutral,
    }
}

pub fn ci_status_kind(rollup: &str) -> StatusKind {
    match CheckOutcome::of(rollup) {
        CheckOutcome::Passed => StatusKind::Success,
        CheckOutcome::Failed => StatusKind::Failure,
        CheckOutcome::Cancelled => StatusKind::Attention,
        CheckOutcome::Running => StatusKind::Running,
        CheckOutcome::Pending => StatusKind::Pending,
        CheckOutcome::Neutral | CheckOutcome::Unknown => StatusKind::Neutral,
    }
}

pub(super) fn row_ci(rollup: String, counts: Option<CiCounts>) -> RowCi {
    let title = TooltipCard::titled(ci_text(rollup.clone()));
    let card = match counts {
        Some(CiCounts { passed, failed, cancelled, pending }) => {
            let settled = title
                .row(copy::COMMON_PASSED, passed.to_string())
                .row(copy::COMMON_FAILED, failed.to_string());
            let settled = match cancelled {
                Some(count @ 1..) => settled.row(copy::COMMON_CANCELLED, count.to_string()),
                Some(_) | None => settled,
            };
            settled.row(copy::COMMON_PENDING, pending.to_string())
        }
        None if rollup == FORK_PIPELINE_NOT_COUNTED => title,
        None => title.row(copy::PR_CHECKS_REPORTED_BY_HOST, copy::PR_CHECKS_COUNTS_MISSING),
    };
    RowCi {
        tone: ci_tone(&rollup),
        status: ci_status_kind(&rollup),
        pill: ci_pill(rollup),
        card,
        counts,
    }
}

pub(super) fn checks_ci(counts: CiCounts) -> Option<RowCi> {
    let rollup = if counts.failed > 0 {
        ROLLUP_FAILURE
    } else if counts.pending > 0 {
        ROLLUP_RUNNING
    } else if counts.cancelled.is_some_and(|count| count > 0) {
        ROLLUP_CANCELLED
    } else if counts.passed > 0 {
        ROLLUP_SUCCESS
    } else {
        return None;
    };
    Some(row_ci(rollup.to_owned(), Some(counts)))
}

fn label_color(color: &str) -> Option<u32> {
    let digits = match color.as_bytes() {
        [b'#', ..] => &color[1..],
        _ => color,
    };
    (digits.len() == LABEL_COLOR_HEX_DIGITS && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then_some(digits)
        .and_then(|digits| u32::from_str_radix(digits, HEX_RADIX).ok())
}

fn is_self_reviewed(pull_request: &NormalizedPullRequest) -> bool {
    pull_request.author.as_deref().is_some_and(|author| {
        pull_request.display.reviewers.iter().flatten().any(|reviewer| {
            reviewer.state == Some(PullRequestReviewerDisplayState::Approved)
                && reviewer.login.eq_ignore_ascii_case(author)
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeShortcutKind {
    Merge,
    AutoMerge,
}

impl MergeShortcutKind {
    pub fn bar_action(self) -> PullRequestBarAction {
        match self {
            Self::Merge => PullRequestBarAction::MergeShortcut,
            Self::AutoMerge => PullRequestBarAction::AutoMergeShortcut,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestBarAction {
    OpenReview,
    OpenChecks,
    OpenInBrowser,
    StartStack,
    TakeOffline,
    Defer,
    SetOverflow(bool),
    Copy(String, ::texts::Text),
    Merge(ProviderMergeMethod),
    AdminMerge(ProviderMergeMethod),
    MergeShortcut,
    AutoMergeShortcut,
    Close,
    Reopen,
    MarkReady,
    ConvertToDraft,
    Checkout,
    RerunChecks,
    SetMergeMenu(bool),
    EditReviewerDraft(String),
    AddReviewer,
    PickReviewer(String),
    DismissReviewerSuggestions,
    RemoveReviewer(String),
    EditLabelDraft(String),
    AddLabel,
    RemoveLabel(String),
    EditCommentDraft(String),
    PostComment,
    OpenVerdict(ReviewVerdict),
    TypeVerdictBody(String),
    SubmitVerdict,
    CancelVerdict,
    DismissVerdict,
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestHead {
    pub branch: Option<String>,
    pub oid: String,
    pub from_fork: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRowView {
    pub provider_kind: Option<shared_types::provider::ProviderKind>,
    pub key: String,
    pub connection_id: String,
    pub repository_remote_id: String,
    pub title: String,
    pub repository: String,
    pub number: u64,
    pub reference: String,
    pub pills: Vec<PillView>,
    pub author: Option<String>,
    pub author_picture: Option<AvatarSource>,
    pub avatar_origin: AvatarOrigin,
    pub account: Option<String>,
    pub account_unavailable: bool,
    pub updated: Option<String>,
    pub web_url: Option<String>,
    pub repository_web_url: Option<String>,
    pub reference_urls: Option<Arc<ReferenceUrls>>,
    pub repository_can_write: Option<bool>,
    pub head: Option<PullRequestHead>,
    pub detail: PullRequestRowDetail,
    pub viewer: ViewerSignals,
    pub facts: RowFacts,
}

pub(super) struct TeamScope<'a> {
    organizations: Vec<String>,
    teams: Option<&'a ViewerTeams>,
}

impl<'a> TeamScope<'a> {
    pub(super) fn of(teams: Option<&'a ViewerTeams>, repository_path: &str) -> Self {
        Self { organizations: team_organizations(repository_path), teams }
    }

    fn contains(&self, team_slug: &str) -> bool {
        self.teams.is_some_and(|teams| {
            teams.iter().any(|team| {
                team.team_slug() == team_slug
                    && self
                        .organizations
                        .iter()
                        .any(|organization| team.organization_login() == organization)
            })
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewerSignals {
    pub review_requested: bool,
    pub team_review_requested: bool,
    pub authored: bool,
    pub reviewed: bool,
    pub approved: bool,
    pub assigned: bool,
    pub stacked_on: bool,
}

impl ViewerSignals {
    pub(super) fn of(
        pull_request: &NormalizedPullRequest,
        viewer: Option<&str>,
        scope: &TeamScope<'_>,
    ) -> Self {
        let Some(viewer) = viewer else {
            return Self::default();
        };
        let is_viewer = |login: &str| login.eq_ignore_ascii_case(viewer);
        let requested = || {
            pull_request.display.reviewers.iter().flatten().filter(|reviewer| {
                reviewer.state == Some(PullRequestReviewerDisplayState::Requested)
            })
        };
        let team_review_requested = requested().any(|reviewer| {
            reviewer.kind == Some(PullRequestReviewerDisplayKind::Team)
                && scope.contains(&reviewer.login)
        });
        Self {
            review_requested: team_review_requested
                || requested().any(|reviewer| {
                    reviewer.kind != Some(PullRequestReviewerDisplayKind::Team)
                        && is_viewer(&reviewer.login)
                }),
            team_review_requested,
            authored: pull_request.author.as_deref().is_some_and(is_viewer),
            reviewed: pull_request.display.reviewers.iter().flatten().any(|reviewer| {
                reviewer.kind != Some(PullRequestReviewerDisplayKind::Team)
                    && is_viewer(&reviewer.login)
                    && has_reviewed(reviewer.state)
            }),
            approved: pull_request.display.reviewers.iter().flatten().any(|reviewer| {
                reviewer.kind != Some(PullRequestReviewerDisplayKind::Team)
                    && is_viewer(&reviewer.login)
                    && reviewer.state == Some(PullRequestReviewerDisplayState::Approved)
            }),
            assigned: pull_request
                .display
                .assignees
                .iter()
                .flatten()
                .any(|assignee| is_viewer(&assignee.login)),
            stacked_on: false,
        }
    }
}

impl PullRequestRowView {
    fn stack_key(&self, group: Option<&'static str>) -> Option<StackKey> {
        let name = self.detail.stack_name.as_ref()?;
        Some((group, format!("{}/{}/{name}", self.connection_id, self.repository)))
    }

    pub fn is_open(&self) -> bool {
        self.detail.state == Some(PrQueryState::Open)
    }
}

pub type StackKey = (Option<&'static str>, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLead {
    pub key: StackKey,
    pub collapsed: bool,
    pub followers: Vec<String>,
}

pub type StackLeads = HashMap<String, StackLead>;

pub fn stack_lead_of<'a>(stacks: &'a StackLeads, follower: &str) -> Option<&'a str> {
    let (lead, _) = stacks.iter().find(|(_, lead)| lead.followers.iter().any(|f| f == follower))?;
    Some(lead)
}

pub fn collapse_stacks(
    rows: &mut Vec<&PullRequestRowView>,
    group: Option<&'static str>,
    collapsed: &HashSet<StackKey>,
) -> StackLeads {
    let mut lead_rows: HashMap<StackKey, String> = HashMap::new();
    let mut stacks = StackLeads::new();
    rows.retain(|row| {
        let Some(key) = row.stack_key(group) else {
            return true;
        };
        let Some(lead) = lead_rows.get(&key).and_then(|lead| stacks.get_mut(lead)) else {
            lead_rows.insert(key.clone(), row.key.clone());
            let collapsed = collapsed.contains(&key);
            stacks.insert(row.key.clone(), StackLead { key, collapsed, followers: Vec::new() });
            return true;
        };
        lead.followers.push(row.key.clone());
        !lead.collapsed
    });
    stacks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelView {
    pub name: String,
    pub color: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowCi {
    pub pill: PillView,
    pub tone: BadgeTone,
    pub status: StatusKind,
    pub card: TooltipCard,
    pub counts: Option<CiCounts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiCounts {
    pub passed: i64,
    pub failed: i64,
    pub cancelled: Option<i64>,
    pub pending: i64,
}

pub(super) fn unsuccessful_checks(failed: i64, cancelled: Option<i64>) -> i64 {
    cancelled.into_iter().fold(failed, i64::saturating_add)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowChange {
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestRowDetail {
    pub state: Option<PrQueryState>,
    pub checks: Option<String>,
    pub comments: Option<String>,
    pub branches: Option<String>,
    pub labels: Option<Vec<LabelView>>,
    pub reviewers: Option<Vec<ReviewerView>>,
    pub assignees: Option<Vec<ReviewerView>>,
    pub created: Option<String>,
    pub created_absolute: Option<String>,
    pub mergeability: Option<PillView>,
    pub conflicts: Option<PullRequestMergeability>,
    pub decision: Option<PillView>,
    pub description: Option<String>,
    pub draft: bool,
    pub unsuccessful_checks: Option<i64>,
    pub checks_block: Option<&'static str>,
    pub stack_designation: Option<String>,
    pub stack_name: Option<String>,
    pub ci: Option<RowCi>,
    pub change: Option<RowChange>,
    pub self_reviewed: bool,
    pub author_is_bot: bool,
    pub summary: Option<Arc<ReviewSummary>>,
}

impl PullRequestRowDetail {
    pub fn refresh_mergeability(&mut self) {
        let blocked = self.draft
            || self.checks_block.is_some()
            || self
                .ci
                .as_ref()
                .is_some_and(|ci| matches!(ci.tone, BadgeTone::Danger | BadgeTone::Warning))
            || self.decision.as_ref().is_some_and(|decision| decision.tone == BadgeTone::Danger);
        self.mergeability = (self.state == Some(PrQueryState::Open))
            .then(|| mergeability_pill(self.conflicts, blocked));
    }

    pub fn is_inline_pill(&self, pill: &PillView) -> bool {
        self.ci.as_ref().is_some_and(|ci| &ci.pill == pill)
            || self
                .change
                .is_some_and(|change| *pill == change_pill(change.additions, change.deletions))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSummary {
    pub created: Option<String>,
    pub created_absolute: Option<String>,
    pub conflicts: Option<PullRequestMergeability>,
    pub labels: Option<Vec<LabelView>>,
    pub reviewers: Option<Vec<ReviewerView>>,
    pub ci: Option<RowCi>,
    pub change: Option<RowChange>,
}

impl ReviewSummary {
    pub fn from_detail(detail: &PullRequestRowDetail) -> Self {
        Self {
            created: detail.created.clone(),
            created_absolute: detail.created_absolute.clone(),
            conflicts: detail.conflicts,
            labels: detail.labels.clone(),
            reviewers: detail.reviewers.clone(),
            ci: detail.ci.clone(),
            change: detail.change,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestGroupView {
    pub bucket: PrInboxBucket,
    pub heading: &'static str,
    pub has_more: bool,
    pub rows: Vec<PullRequestRowView>,
    pub shows_empty_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCardView {
    pub filter: DashboardPullRequestFilter,
    pub state: PullRequestStateFilter,
    pub state_counts: [Option<String>; PullRequestStateFilter::PROVIDER_STATES.len()],
    pub counts: DashboardPullRequestCounts,
    pub groups: Vec<PullRequestGroupView>,
    pub chips: Vec<FilterChip>,
    pub hidden: Option<usize>,
    pub deferred: usize,
    pub deferred_shown: bool,
    pub team_lines: Vec<String>,
}

impl PullRequestCardView {
    pub fn has_filter_line(&self) -> bool {
        !self.chips.is_empty() || self.deferred > 0 || self.hidden.is_some_and(|count| count > 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestCardState {
    Loading,
    Hidden,
    Unavailable,
    Ready(PullRequestCardView),
}

impl PullRequestRowView {
    pub(super) fn set_ci(&mut self, ci: Option<RowCi>) {
        let shown = self
            .detail
            .ci
            .as_ref()
            .and_then(|previous| self.pills.iter().position(|pill| *pill == previous.pill));
        match (shown, &ci) {
            (Some(index), Some(ci)) => self.pills[index] = ci.pill.clone(),
            (Some(index), None) => {
                self.pills.remove(index);
            }
            (None, Some(ci)) => {
                let decision = self.detail.decision.as_ref();
                let leading = [copy::COMMON_DRAFT, copy::PR_YOUR_REVIEW_REQUESTED];
                let index = self
                    .pills
                    .iter()
                    .take_while(|pill| {
                        decision == Some(*pill) || leading.iter().any(|text| *text == pill.label)
                    })
                    .count();
                self.pills.insert(index, ci.pill.clone());
            }
            (None, None) => {}
        }
        self.detail.ci = ci;
    }

    pub fn apply_review_verdict(&mut self, verdict: ReviewVerdict) {
        let Some(decision) = verdict.decision() else {
            return;
        };
        let confirmed = decision_pill(decision);
        match self.detail.decision.replace(confirmed.clone()) {
            Some(previous) => {
                if let Some(pill) = self.pills.iter_mut().find(|pill| **pill == previous) {
                    *pill = confirmed;
                }
            }
            None => self.pills.insert(0, confirmed),
        }
        self.facts.review = ReviewBucket::of(Some(decision), &[]);
    }
}

pub(super) fn decision_pill(decision: PrReviewDecision) -> PillView {
    let (label, tone) = match decision {
        PrReviewDecision::Approved => (copy::COMMON_APPROVED_GENEHMIGT, BadgeTone::Neutral),
        PrReviewDecision::ChangesRequested => (copy::COMMON_CHANGES_REQUESTED, BadgeTone::Danger),
        PrReviewDecision::ReviewRequired => (copy::PR_FACET_REVIEW_REQUIRED, BadgeTone::Warning),
    };
    PillView::new(label, tone)
}

fn pills(row: &DashboardPullRequestRow) -> Vec<PillView> {
    let inbox = &row.inbox_row;
    let draft = inbox.is_draft.then(|| PillView::new(copy::COMMON_DRAFT, BadgeTone::Neutral));
    let decision = inbox.pull_request.review_decision.map(decision_pill);
    let ci = inbox.ci_status.clone().map(ci_pill);
    let size = if let Some((additions, deletions)) = inbox.additions.zip(inbox.deletions) {
        Some(change_pill(additions, deletions))
    } else if inbox.change_size_too_large {
        Some(PillView::new(copy::PR_CHANGE_SIZE_TOO_LARGE, BadgeTone::Warning))
    } else {
        inbox.changes_count.map(|count| {
            PillView::new(
                copy::common_count_one_file_changed_other_files(count),
                BadgeTone::Neutral,
            )
        })
    };
    [draft, decision, ci, size].into_iter().flatten().collect()
}

pub(super) fn row_view(
    row: &DashboardPullRequestRow,
    shows_account_login: bool,
    now_seconds: i64,
) -> PullRequestRowView {
    let (account, account_unavailable, web_url, origin) = match &row.account {
        DashboardPullRequestAccount::Connected { login, web_url } => (
            shows_account_login.then(|| login.clone()),
            false,
            Some(web_url.clone()),
            AvatarOrigin::for_connection(row.inbox_row.provider_kind, web_url),
        ),
        DashboardPullRequestAccount::Unavailable { web_url } => (
            Some(copy::COMMON_ACCOUNT_UNAVAILABLE.to_owned()),
            true,
            web_url.clone(),
            AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
        ),
    };
    let inbox = &row.inbox_row;
    let reference_urls = row
        .repository_web_url
        .as_deref()
        .map(|url| Arc::new(ReferenceUrls::new(inbox.provider_kind, url)));
    PullRequestRowView {
        provider_kind: Some(inbox.provider_kind),
        key: pull_request_key(&inbox.connection_id, &inbox.pull_request.id),
        connection_id: inbox.connection_id.clone(),
        repository_remote_id: inbox.repository_remote_id.clone(),
        title: inbox.pull_request.title.clone(),
        repository: inbox.repository_full_path.clone(),
        number: row.number,
        reference: format!("{} #{}", inbox.repository_full_path, row.number),
        pills: pills(row),
        author: Some(author_text(inbox.pull_request.author.as_deref())),
        author_picture: author_picture(&inbox.pull_request, &origin),
        account,
        account_unavailable,
        updated: row.updated_at.map(|updated| updated_ago(now_seconds, updated)),
        web_url,
        repository_web_url: row.repository_web_url.clone(),
        reference_urls,
        repository_can_write: None,
        head: row_head(&inbox.pull_request),
        facts: RowFacts::of(&inbox.pull_request, &inbox.repository_full_path),
        detail: PullRequestRowDetail {
            draft: inbox.is_draft,
            ..row_detail(&inbox.pull_request, &origin, now_seconds)
        },
        avatar_origin: origin,
        viewer: ViewerSignals::default(),
    }
}

pub(super) fn row_detail(
    pull_request: &NormalizedPullRequest,
    origin: &AvatarOrigin,
    now_seconds: i64,
) -> PullRequestRowDetail {
    let display = &pull_request.display;
    let counts = display
        .ci_success_count
        .zip(display.ci_failure_count)
        .zip(display.ci_pending_count)
        .map(|((passed, failed), pending)| CiCounts {
            passed,
            failed,
            cancelled: display.ci_cancelled_count,
            pending,
        })
        .filter(|counts| {
            counts.failed > 0
                || !display
                    .ci_rollup
                    .as_deref()
                    .is_some_and(|rollup| ci_tone(rollup) == BadgeTone::Danger)
        });
    let checks = counts.map(|CiCounts { passed, failed, cancelled, pending }| {
        copy::repo_pr_checks(passed, failed, cancelled, pending)
    });
    let branches = display
        .head_branch
        .as_ref()
        .zip(display.base_branch.as_ref())
        .map(|(head, base)| copy::repo_pr_branches(Some(head), base));
    let labels = display.labels.as_ref().map(|labels| {
        labels
            .iter()
            .map(|label| LabelView {
                name: label.name.clone(),
                color: label.color.as_deref().and_then(label_color),
            })
            .collect()
    });
    let reviewers = display.reviewers.as_ref().map(|reviewers| {
        reviewers.iter().map(|reviewer| reviewer_view(reviewer, origin)).collect()
    });
    let assignees = display.assignees.as_ref().map(|assignees| {
        assignees.iter().map(|assignee| reviewer_view(assignee, origin)).collect()
    });
    let mut detail = PullRequestRowDetail {
        author_is_bot: display.author_is_bot,
        created: display.created_at.map(|created| updated_ago(now_seconds, created)),
        created_absolute: display
            .created_at
            .and_then(|created| created.checked_mul(MILLIS_PER_SECOND))
            .and_then(absolute_label),
        mergeability: None,
        conflicts: display.mergeability,
        state: Some(pull_request.state.clone()),
        checks,
        comments: display.comment_count.map(copy::repo_pr_comments),
        branches,
        labels,
        reviewers,
        assignees,
        decision: pull_request.review_decision.map(decision_pill),
        description: display
            .description
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned),
        draft: display.draft == Some(true),
        unsuccessful_checks: display
            .ci_failure_count
            .map(|failed| unsuccessful_checks(failed, display.ci_cancelled_count)),
        checks_block: (display.ci_rollup.as_deref() == Some(FORK_PIPELINE_NOT_COUNTED))
            .then_some(copy::PR_ACTION_CHECKS_FORK.as_str()),
        stack_designation: gitvane_core::pull_requests::stack_designation(
            display.stack_name.as_deref(),
            display.stack_position,
            display.stack_size,
        ),
        stack_name: display.stack_name.clone(),
        ci: display.ci_rollup.clone().map(|rollup| row_ci(rollup, counts)),
        change: display
            .additions
            .zip(display.deletions)
            .map(|(additions, deletions)| RowChange { additions, deletions }),
        self_reviewed: is_self_reviewed(pull_request),
        summary: None,
    };
    detail.refresh_mergeability();
    detail.summary = Some(Arc::new(ReviewSummary::from_detail(&detail)));
    detail
}

fn mergeability_pill(mergeability: Option<PullRequestMergeability>, blocked: bool) -> PillView {
    let (label, tone) = match mergeability {
        Some(PullRequestMergeability::Mergeable) if blocked => {
            (copy::REPO_PR_NO_CONFLICTS, BadgeTone::Neutral)
        }
        Some(PullRequestMergeability::Mergeable) => (copy::REPO_PR_MERGEABLE, BadgeTone::Success),
        Some(PullRequestMergeability::Conflicting) => {
            (copy::REPO_PR_CONFLICTING, BadgeTone::Danger)
        }
        None => (copy::REPO_PR_MERGEABILITY_UNKNOWN, BadgeTone::Neutral),
    };
    PillView::new(label, tone)
}

fn reviewer_view(reviewer: &PullRequestReviewerDisplay, origin: &AvatarOrigin) -> ReviewerView {
    let state = reviewer.state.map(|state| {
        let (label, tone) = match state {
            PullRequestReviewerDisplayState::Requested => {
                (copy::REPO_PR_REVIEWER_REQUESTED, BadgeTone::Neutral)
            }
            PullRequestReviewerDisplayState::Pending => (copy::COMMON_PENDING, BadgeTone::Warning),
            PullRequestReviewerDisplayState::Commented => {
                (copy::REPO_PR_REVIEWER_COMMENTED, BadgeTone::Info)
            }
            PullRequestReviewerDisplayState::Approved => {
                (copy::COMMON_APPROVED_GENEHMIGT, BadgeTone::Success)
            }
            PullRequestReviewerDisplayState::ChangesRequested => {
                (copy::COMMON_CHANGES_REQUESTED, BadgeTone::Danger)
            }
            PullRequestReviewerDisplayState::Dismissed => {
                (copy::REPO_PR_REVIEWER_DISMISSED, BadgeTone::Neutral)
            }
        };
        PillView::new(label, tone)
    });
    ReviewerView {
        login: reviewer.login.clone(),
        team: reviewer.kind == Some(PullRequestReviewerDisplayKind::Team),
        removable: reviewer.kind != Some(PullRequestReviewerDisplayKind::Team)
            && matches!(reviewer.state, None | Some(PullRequestReviewerDisplayState::Requested)),
        avatar: reviewer
            .avatar_url
            .as_ref()
            .map(|url| AvatarSource { url: url.clone(), origin: origin.clone() }),
        state,
    }
}

pub(super) fn author_picture(
    pull_request: &NormalizedPullRequest,
    origin: &AvatarOrigin,
) -> Option<AvatarSource> {
    let author = pull_request.author.as_deref()?;
    if let Some(url) = &pull_request.display.author_avatar_url {
        return Some(AvatarSource { url: url.clone(), origin: origin.clone() });
    }
    let listed = pull_request
        .display
        .reviewers
        .iter()
        .chain(&pull_request.display.assignees)
        .flatten()
        .find(|person| person.login.eq_ignore_ascii_case(author));
    listed
        .and_then(|person| person.avatar_url.as_ref())
        .map(|url| AvatarSource { url: url.clone(), origin: origin.clone() })
        .or_else(|| login_picture(origin, author))
}

pub(super) fn row_head(pull_request: &NormalizedPullRequest) -> Option<PullRequestHead> {
    pull_request.display.head_branch.clone().map(|branch| PullRequestHead {
        branch: Some(branch),
        oid: pull_request.head_oid.clone(),
        from_fork: false,
    })
}

fn inbox_signals(
    row: &DashboardPullRequestRow,
    teams: &HashMap<String, ViewerTeams>,
) -> ViewerSignals {
    let inbox = &row.inbox_row;
    let viewer = match &row.account {
        DashboardPullRequestAccount::Connected { login, .. } => Some(login.as_str()),
        DashboardPullRequestAccount::Unavailable { .. } => None,
    };
    let scope = TeamScope::of(teams.get(&inbox.connection_id), &inbox.repository_full_path);
    ViewerSignals::of(&inbox.pull_request, viewer, &scope)
}

fn group_view(
    group: &DashboardPullRequestGroup,
    shows_account_login: bool,
    teams: &HashMap<String, ViewerTeams>,
    now_seconds: i64,
) -> PullRequestGroupView {
    PullRequestGroupView {
        bucket: group.bucket,
        heading: bucket_heading(group.bucket).as_str(),
        has_more: group.has_more,
        rows: group
            .rows
            .iter()
            .map(|row| PullRequestRowView {
                viewer: inbox_signals(row, teams),
                ..row_view(row, shows_account_login, now_seconds)
            })
            .collect(),
        shows_empty_line: group.shows_empty_line(),
    }
}

fn state_counts(
    counts: &PrInboxStateCounts,
) -> [Option<String>; PullRequestStateFilter::PROVIDER_STATES.len()] {
    [counts.open, counts.closed, counts.merged].map(|count| Some(count_text(count, false)))
}

impl PullRequestCardState {
    pub fn from_pull_requests(
        pull_requests: &DashboardPullRequests,
        filter: DashboardPullRequestFilter,
        teams: &HashMap<String, ViewerTeams>,
        now_seconds: i64,
    ) -> Self {
        if !pull_requests.accounts_exist {
            return Self::Hidden;
        }
        Self::Ready(PullRequestCardView {
            filter,
            state: PullRequestStateFilter::default(),
            state_counts: state_counts(&pull_requests.state_counts),
            counts: pull_requests.counts,
            groups: pull_requests
                .groups_for(filter)
                .map(|group| {
                    group_view(group, pull_requests.shows_account_login, teams, now_seconds)
                })
                .collect(),
            chips: Vec::new(),
            deferred: 0,
            deferred_shown: false,
            team_lines: collect_notices(
                pull_requests.groups_for(filter),
                |notice, _| notice.is_informational(),
                now_seconds,
            )
            .iter()
            .map(PullRequestNotice::identity)
            .collect(),
            hidden: match pull_requests.hidden_by_filter {
                HiddenByFilter::Count(count) => Some(count),
                HiddenByFilter::NotFiltered | HiddenByFilter::Unavailable(_) => None,
            },
        })
    }

    pub fn with_sort(mut self, sort: PrListSort) -> Self {
        if let Self::Ready(view) = &mut self {
            view.groups.iter_mut().for_each(|group| sort.sort_rows(&mut group.rows));
        }
        self
    }

    pub fn with_state(mut self, state: PullRequestStateFilter) -> Self {
        if let Self::Ready(view) = &mut self {
            view.state = state;
        }
        self
    }

    pub fn with_deferrals(mut self, deferrals: &Deferrals, now_ms: i64, shown: bool) -> Self {
        if let Self::Ready(view) = &mut self {
            view.deferred_shown = shown;
            let mut deferred = 0;
            for group in &mut view.groups {
                group.rows.retain_mut(|row| {
                    let Some(remaining) =
                        deferrals.get(&row.key).and_then(|found| remaining_minutes(found, now_ms))
                    else {
                        return true;
                    };
                    deferred += 1;
                    row.pills.push(PillView::new(
                        copy::pr_deferred_pill(format_defer_minutes(remaining)),
                        BadgeTone::Quiet,
                    ));
                    shown
                });
            }
            view.deferred = deferred;
        }
        self
    }

    pub fn with_chips(mut self, chips: Vec<FilterChip>) -> Self {
        if let Self::Ready(view) = &mut self {
            view.chips = chips;
        }
        self
    }
}

pub fn sync_failure_reason(code: &str) -> ::texts::Text {
    match code {
        RATE_LIMITED_CODE => copy::PR_SYNC_REASON_RATE_LIMITED,
        BACKGROUND_RESERVE_CODE => copy::PR_SYNC_REASON_BACKGROUND_RESERVE,
        ACCESS_DENIED_CODE => copy::PR_SYNC_REASON_ACCESS_DENIED,
        APP_BLOCKED_CODE => copy::PR_SYNC_REASON_APP_BLOCKED,
        SECONDARY_RATE_LIMITED_CODE => copy::PR_SYNC_REASON_SECONDARY_RATE_LIMITED,
        _ => match error_class_for_code(code) {
            Some(ErrorClass::Credential) => copy::PR_SYNC_REASON_CREDENTIAL,
            Some(ErrorClass::NotFound) => copy::PR_SYNC_REASON_NOT_FOUND,
            Some(ErrorClass::Transport) => copy::PR_SYNC_REASON_TRANSPORT,
            Some(ErrorClass::Refused) => copy::PR_SYNC_REASON_REFUSED,
            Some(ErrorClass::Busy | ErrorClass::Unavailable) => copy::PR_SYNC_REASON_UNAVAILABLE,
            Some(ErrorClass::InvalidInput) => copy::PR_SYNC_REASON_INVALID_INPUT,
            Some(ErrorClass::Conflict) => copy::PR_SYNC_REASON_CONFLICT,
            Some(ErrorClass::Internal) | None => copy::PR_SYNC_REASON_UNEXPECTED,
        },
    }
}

pub fn sync_failure_detail(
    pull_requests: Option<&DashboardPullRequests>,
    provider_account_id: &str,
    repository: Option<&str>,
    code: Option<&str>,
    reset_at: Option<i64>,
    now: i64,
) -> String {
    let account =
        match pull_requests.and_then(|loaded| loaded.account_identities.get(provider_account_id)) {
            Some(identity) => copy::pr_sync_account(identity.kind.label(), &identity.login),
            None => copy::PR_SYNC_ACCOUNT_UNKNOWN.to_owned(),
        };
    let account = match repository {
        Some(repository) => copy::pr_sync_remote(&account, repository),
        None => account,
    };
    let Some(code) = code else {
        return account;
    };
    copy::pr_sync_failure_detail(&account, &sync_reason(code, reset_at, now))
}

fn reset_label(seconds: i64, now: i64) -> Option<String> {
    if seconds <= now || seconds <= 0 {
        return None;
    }
    seconds.checked_mul(MILLIS_PER_SECOND).and_then(absolute_label)
}

fn sync_reason(code: &str, reset_at: Option<i64>, now: i64) -> String {
    let reason = sync_failure_reason(code);
    let retry = match code {
        RATE_LIMITED_CODE | SECONDARY_RATE_LIMITED_CODE | BACKGROUND_RESERVE_CODE => {
            reset_at.and_then(|seconds| reset_label(seconds, now))
        }
        _ => None,
    };
    match retry {
        Some(time) => copy::pr_sync_retry_at(reason, &time),
        None => reason.to_owned(),
    }
}

fn refusal_excerpt(detail: &str) -> String {
    detail
        .chars()
        .filter(|character| !character.is_control() && !is_bidi_control(*character))
        .take(theme::PROVIDER_REFUSAL_MAX_CHARS)
        .collect()
}

pub fn provider_failure_detail(error: &Error, now: i64) -> Option<String> {
    match error {
        Error::Dispatch { source, .. } | Error::PrimaryCleanup { primary: source, .. } => {
            provider_failure_detail(source, now)
        }
        Error::RateLimited { reset_at, .. } => Some(sync_reason(error.code(), *reset_at, now)),
        Error::ProviderRefused { detail, .. } => {
            Some(copy::pr_refused_by_provider(refusal_excerpt(detail)))
        }
        Error::Provider { .. }
        | Error::ProviderResponse { .. }
        | Error::ProviderResponseField { .. }
        | Error::ProviderPermissionDenied { .. }
        | Error::FeedbackDeliveryUncertain { .. } => {
            Some(sync_reason(sync_error_code(error), None, now))
        }
        _ => None,
    }
}

pub fn state_pill(state: &PrQueryState) -> PillView {
    let (label, tone) = match state {
        PrQueryState::Open => (copy::COMMON_OPEN, BadgeTone::Success),
        PrQueryState::Merged => (copy::COMMON_MERGED, BadgeTone::Neutral),
        PrQueryState::Closed => (copy::COMMON_CLOSED, BadgeTone::Neutral),
        PrQueryState::Locked => (copy::COMMON_LOCKED, BadgeTone::Neutral),
    };
    PillView::new(label, tone)
}
