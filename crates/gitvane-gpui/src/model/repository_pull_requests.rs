use crate::symbols;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use git_engine::{LocalPullRequest, LocalPullRequestState};
use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_core::pull_request_teams::ConnectionViewerTeams;
use gitvane_core::remote_stacks::pull_request_parents;
use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, NotLinkedReason, REPOSITORY_PULL_REQUEST_PAGE_SIZE,
    RepositoryPullRequests,
};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_errors::{Error, Result};
use shared_types::durable::SurfaceDensity;
use shared_types::outbox::ReplayReport;
use shared_types::pr_query::PrQueryState;
use shared_types::preview::DeployedPreview;
use shared_types::provider::{ProviderAccount, ProviderKind, ProviderRepository};
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrCacheFreshness, PrPageResponse, PrStaleReason, PrSyncStatus,
    PrSyncSummary,
};
use shared_types::saved_pr_view_ipc::SavedPrViewInput;
use shared_types::{StaleRemoteUrl, ViewerTeams};

use super::ci_insights::CiInsightsBody;
use super::commit_card::{CardMove, cursor_target};
use super::conversation::ConversationComment;
use super::issue_ranges::LinkedIssueKeys;
use super::local_pull_request_form::{LocalPullRequestField, LocalPullRequestForm};
use super::menu_highlight::HighlightStep;
use super::pr_list_query::{
    FacetKey, FacetOption, FacetRefusal, PrFacet, PrListQuery, RowFacts, Suggestion, TermKey,
    splice_token, suggestions,
};
use super::pr_saved_views::{AccountViews, OpenRepository, PrSavedViews, ViewChipView, ViewScope};
use super::preview_comparison::ComparisonAction;
use super::provider_review::{ReviewLookup, ReviewTarget};
use super::pull_request_actions::PullRequestBarState;
use super::pull_request_preview::{PreviewAction, PreviewSide, preview_inputs};
use super::pull_requests::{
    OfflineMarks, PillView, PullRequestBarAction, PullRequestRowView, RepositoryOfflineMarks,
    StackKey, StackLeads, TeamScope, ViewerSignals, author_picture, author_text, change_pill,
    collapse_stacks, open_offline_synced_at, row_detail, row_head, stack_lead_of, updated_ago,
};
use super::repository::LoadGate;
use super::review_actions::ReviewVerdict;
use super::reviewer_suggestions::ReviewerPool;
use super::times::relative_short;
use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::REPO_PR_ROW_PREFIX;
use crate::theme;

pub const SEARCH_WALK_MAX_PAGES: u32 = 8;

fn search_budget(query: &PrListQuery) -> u32 {
    if query.narrows_beyond_state() { SEARCH_WALK_MAX_PAGES } else { 0 }
}

pub(super) fn count_text(count: usize, partial: bool) -> String {
    if partial {
        format!("{count}{}", symbols::REPO_PR_COUNT_PARTIAL_SUFFIX)
    } else {
        count.to_string()
    }
}

pub fn not_linked_line(reason: NotLinkedReason) -> &'static str {
    match reason {
        NotLinkedReason::Unavailable => copy::REPO_PR_NOT_LINKED_UNAVAILABLE,
        NotLinkedReason::Superseded => copy::REPO_PR_NOT_LINKED_SUPERSEDED,
        NotLinkedReason::RemoteSession => copy::REPO_PR_NOT_LINKED_REMOTE_SESSION,
        NotLinkedReason::UnrecognizedRemotes => copy::REPO_PR_NOT_LINKED_UNRECOGNIZED,
        NotLinkedReason::UnconnectedHost => copy::REPO_PR_NOT_LINKED_HOST,
        NotLinkedReason::UnconnectedAccount => copy::REPO_PR_NOT_LINKED_ACCOUNT,
        NotLinkedReason::UnverifiedCandidate => copy::REPO_PR_NOT_LINKED_UNVERIFIED,
        NotLinkedReason::SignInRequired => copy::REPO_PR_NOT_LINKED_SIGN_IN,
        NotLinkedReason::CredentialStoreUnavailable => copy::REPO_PR_NOT_LINKED_CREDENTIAL_STORE,
    }
}

pub fn local_listing_error(loaded: &RepositoryPullRequests) -> Option<Error> {
    match loaded.local_listing_problem()? {
        LocalListing::Refused(reason) => Some(Error::LocalReviewRefused { reason: reason.clone() }),
        LocalListing::Unavailable(reason) => {
            Some(Error::Validation { reason: not_linked_line(*reason).to_owned() })
        }
        LocalListing::Listed(_) | LocalListing::RemoteEndpoint => None,
    }
}

fn stale_remote_line(stale: &StaleRemoteUrl) -> String {
    format!(
        "{}{}{}{}{}",
        copy::REPO_PR_STALE_REMOTE_PREFIX,
        stale.remote_full_path,
        copy::REPO_PR_STALE_REMOTE_TO,
        stale.current_full_path,
        copy::REPO_PR_STALE_REMOTE_SUFFIX
    )
}

fn loaded_state_views<'a>(
    body: &'a Option<RepositoryPullRequestsBody>,
    state_views: &'a HashMap<PullRequestStateFilter, LinkedView>,
    active: PullRequestStateFilter,
) -> Vec<(PullRequestStateFilter, &'a LinkedView)> {
    let Some(RepositoryPullRequestsBody::Linked(view)) = body else {
        return Vec::new();
    };
    PullRequestStateFilter::ORDERED
        .iter()
        .filter_map(|option| {
            let source = if *option == active { Some(view) } else { state_views.get(option) };
            source
                .filter(|source| !source.loading || !source.rows.is_empty())
                .map(|source| (*option, source))
        })
        .collect()
}

fn segment_counts(
    loaded: &[(PullRequestStateFilter, &LinkedView)],
    query: &PrListQuery,
) -> StateCounts {
    let segment_query = query.without_state();
    PullRequestStateFilter::ORDERED.map(|option| {
        loaded.iter().find(|(state, _)| *state == option).map(|(_, source)| {
            let count = source.rows.iter().filter(|row| segment_query.admits(row)).count();
            count_text(count, source.is_partial())
        })
    })
}

fn stacked_on_parents(
    mut row: PullRequestRowView,
    pull_request: &NormalizedPullRequest,
    open_pull_requests: &[NormalizedPullRequest],
    viewer: Option<&str>,
) -> PullRequestRowView {
    let parents: Vec<String> = pull_request_parents(pull_request, open_pull_requests)
        .filter_map(|parent| parent.author.as_deref())
        .map(str::to_lowercase)
        .collect();
    row.viewer.stacked_on = viewer.is_some_and(|viewer| parents.contains(&viewer.to_lowercase()));
    row.facts.stacked_on = parents;
    row
}

#[derive(Default)]
struct AccountMaps {
    viewers: HashMap<String, String>,
    viewer_teams: HashMap<String, ViewerTeams>,
    provider_kinds: HashMap<String, ProviderKind>,
}

impl AccountMaps {
    fn context<'a>(
        &'a self,
        repository: &'a ProviderRepository,
        open_pull_requests: &'a [NormalizedPullRequest],
        now_seconds: i64,
    ) -> RowContext<'a> {
        let kind = self.provider_kinds.get(&repository.connection_id).copied();
        RowContext {
            repository,
            viewer: self.viewers.get(&repository.connection_id).map(String::as_str),
            scope: TeamScope::of(
                self.viewer_teams.get(&repository.connection_id),
                &repository.full_path,
            ),
            origin: match kind {
                Some(kind) => AvatarOrigin::for_connection(kind, &repository.web_url),
                None => AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
            },
            kind,
            open_pull_requests,
            now_seconds,
        }
    }
}

struct RowContext<'a> {
    repository: &'a ProviderRepository,
    viewer: Option<&'a str>,
    scope: TeamScope<'a>,
    origin: AvatarOrigin,
    kind: Option<ProviderKind>,
    open_pull_requests: &'a [NormalizedPullRequest],
    now_seconds: i64,
}

impl RowContext<'_> {
    fn rows<'i>(
        &self,
        items: impl IntoIterator<Item = &'i NormalizedPullRequest>,
    ) -> Result<Vec<PullRequestRowView>> {
        items
            .into_iter()
            .map(|item| {
                self.row(item)
                    .map(|row| stacked_on_parents(row, item, self.open_pull_requests, self.viewer))
            })
            .collect()
    }

    fn row(&self, pull_request: &NormalizedPullRequest) -> Result<PullRequestRowView> {
        let Self { repository, viewer, scope, origin, kind, now_seconds, .. } = self;
        let number = u64::try_from(pull_request.number)
            .ok()
            .filter(|number| *number > 0)
            .ok_or_else(|| Error::Validation { reason: copy::REPO_PR_NUMBER_INVALID.to_owned() })?;
        let signals = ViewerSignals::of(pull_request, *viewer, scope);
        let requested = (pull_request.state == PrQueryState::Open && signals.review_requested)
            .then(|| PillView::new(copy::PR_YOUR_REVIEW_REQUESTED, BadgeTone::Accent));
        let reference_urls =
            kind.map(|kind| Arc::new(ReferenceUrls::new(kind, &repository.web_url)));
        let detail = row_detail(pull_request, origin, *now_seconds);
        let draft = detail.draft.then(|| PillView::new(copy::PR_DRAFT, BadgeTone::Neutral));
        let decision = detail.decision.clone();
        let ci = detail.ci.as_ref().map(|ci| ci.pill.clone());
        let size = detail.change.map(|change| change_pill(change.additions, change.deletions));
        Ok(PullRequestRowView {
            provider_kind: *kind,
            key: format!("{REPO_PR_ROW_PREFIX}{number}"),
            connection_id: repository.connection_id.clone(),
            repository_remote_id: repository.remote_id.clone(),
            title: pull_request.title.clone(),
            repository: repository.full_path.clone(),
            number,
            reference: format!("{} #{number}", repository.full_path),
            pills: [requested, draft, decision, ci, size].into_iter().flatten().collect(),
            author: Some(author_text(pull_request.author.as_deref())),
            author_picture: author_picture(pull_request, origin),
            avatar_origin: origin.clone(),
            account: None,
            account_unavailable: false,
            updated: pull_request
                .provider_updated_at
                .map(|updated| updated_ago(*now_seconds, updated)),
            web_url: None,
            repository_web_url: Some(repository.web_url.clone()),
            reference_urls,
            repository_can_write: Some(repository.can_write),
            head: row_head(pull_request),
            detail,
            viewer: signals,
            facts: RowFacts::of(pull_request, &repository.full_path),
        })
    }
}

pub fn local_rows(records: &[LocalPullRequest], now_seconds: i64) -> Vec<LocalRowView> {
    records.iter().map(|record| local_row(record, now_seconds)).collect()
}

fn local_row(record: &LocalPullRequest, now_seconds: i64) -> LocalRowView {
    let state = match record.state {
        LocalPullRequestState::Open => copy::REPO_PR_LOCAL_OPEN,
        LocalPullRequestState::Merged => copy::REPO_PR_LOCAL_MERGED,
    };
    LocalRowView {
        merged: record.state == LocalPullRequestState::Merged,
        id: record.id.as_str().to_owned(),
        title: record.title.clone(),
        reference: record
            .head_branch
            .iter()
            .cloned()
            .chain(record.head_committed_at.map(|at| relative_short(at, now_seconds)))
            .chain([state.to_owned()])
            .collect::<Vec<_>>()
            .join(symbols::DOT_SEPARATOR),
        committed_at: record.head_committed_at,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRowView {
    pub merged: bool,
    pub id: String,
    pub title: String,
    pub reference: String,
    pub committed_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrDensity {
    Comfortable,
    Compact,
}

impl PrDensity {
    pub fn current() -> Self {
        match theme::palette().density {
            SurfaceDensity::Compact => Self::Compact,
            SurfaceDensity::Comfortable | SurfaceDensity::Spacious => Self::Comfortable,
        }
    }

    pub fn row_height_px(self) -> f32 {
        match self {
            Self::Comfortable => theme::sized(theme::ROW_H_THREE_PX),
            Self::Compact => theme::sized(theme::ROW_H_PX),
        }
    }
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum PullRequestStateFilter {
        #[default]
        Open => (copy::REPO_PR_STATE_OPEN, Some(PrQueryState::Open)),
        Closed => (copy::REPO_PR_STATE_CLOSED, Some(PrQueryState::Closed)),
        Merged => (copy::REPO_PR_STATE_MERGED, Some(PrQueryState::Merged)),
        All => (copy::REPO_PR_STATE_ALL, None),
    }
    label: &'static str = 0;
    query_state: Option<PrQueryState> = 1;
}

pub const STATE_FILTER_COUNT: usize = 4;

pub type StateCounts = [Option<String>; STATE_FILTER_COUNT];

const UNDATED: i64 = 0;
const NO_COUNT: Option<String> = None;

pub const NO_COUNTS: StateCounts = [NO_COUNT; STATE_FILTER_COUNT];

impl PullRequestStateFilter {
    pub const ORDERED: [Self; STATE_FILTER_COUNT] =
        [Self::Open, Self::Closed, Self::Merged, Self::All];
    pub const PROVIDER_STATES: [Self; 3] = [Self::Open, Self::Closed, Self::Merged];

    pub fn empty_detail(self) -> String {
        match self {
            Self::All => copy::REPO_PR_EMPTY_ALL.to_owned(),
            _ => copy::repo_pr_empty(self.label()),
        }
    }

    pub fn admits_local(self, row: &LocalRowView) -> bool {
        match self {
            Self::Open => !row.merged,
            Self::Merged => row.merged,
            Self::Closed => false,
            Self::All => true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestFilter {
    pub query: String,
    pub parsed: PrListQuery,
    pub state: PullRequestStateFilter,
}

impl PullRequestFilter {
    fn matches(&self, row: &PullRequestRowView) -> bool {
        self.parsed.admits(row)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncIndicator {
    Stale,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshnessView {
    pub indicator: Option<SyncIndicator>,
    pub fetched_at: Option<i64>,
}

fn freshness_view(freshness: &PrCacheFreshness) -> FreshnessView {
    let (indicator, fetched_at) = match freshness {
        PrCacheFreshness::Fresh { fetched_at } => (None, Some(*fetched_at)),
        PrCacheFreshness::Stale {
            fetched_at,
            reason:
                PrStaleReason::RefreshInProgress
                | PrStaleReason::RefreshStalled
                | PrStaleReason::Expired,
        } => (Some(SyncIndicator::Stale), *fetched_at),
        PrCacheFreshness::Stale { fetched_at, .. } => (Some(SyncIndicator::Failed), *fetched_at),
        PrCacheFreshness::Offline => (Some(SyncIndicator::Failed), None),
    };
    FreshnessView { indicator, fetched_at }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedView {
    pub rows: Vec<PullRequestRowView>,
    pub local: Vec<LocalRowView>,
    pub freshness: FreshnessView,
    pub stale_remote: Option<String>,
    pub loading: bool,
    pub page: u32,
    pub has_more: bool,
    pub truncated: bool,
    pub paging: bool,
    pub counts: StateCounts,
}

impl LinkedView {
    pub fn is_partial(&self) -> bool {
        self.has_more || self.truncated
    }

    pub fn row(&self, number: u64) -> Option<&PullRequestRowView> {
        self.rows.iter().find(|row| row.number == number)
    }

    pub fn visible(&self, filter: &PullRequestFilter) -> Vec<&PullRequestRowView> {
        let mut rows: Vec<&PullRequestRowView> =
            self.rows.iter().filter(|row| filter.matches(row)).collect();
        filter.parsed.sort(&mut rows);
        rows
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryPullRequestsBody {
    Notice { line: &'static str, detail: Option<String> },
    Local(Vec<LocalRowView>),
    Linked(LinkedView),
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeploymentLookup {
    pub row_key: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryPullRequestsAction {
    Sync,
    ContinueSearch,
    Select(u64),
    Show(u64),
    PlanStack,
    ToggleMark(u64),
    ToggleStack(StackKey),
    TakeMarkedOffline,
    TakeRepositoryOffline,
    AskReleaseRepositoryOffline,
    CancelReleaseRepositoryOffline,
    ReleaseRepositoryOffline,
    RefreshCi,
    EditLocal(LocalPullRequestField, String),
    SetStateFilter(PullRequestStateFilter),
    StartViewNaming,
    EditViewName(String),
    SubmitViewName,
    CancelViewName,
    RemoveView(String),
    StartLocal,
    EscapeLocal,
    CreateLocal,
    CancelLocal,
    SetLocalMenu(Option<LocalPullRequestField>),
    PickLocal(LocalPullRequestField, String),
    OpenLocal(String),
    Bar(Box<PullRequestBarAction>),
    PickSuggestion(String),
    CloseSuggestions,
    ReplaceToken { span: Range<usize>, original: String, fix: String },
    SetQuery(String),
    SelectView(String, ViewScope),
    SetFacetMenu(Option<PrFacet>),
    ToggleFacet(FacetKey, String),
    Preview(PreviewSide, PreviewAction),
    OpenDeployedPreview(String),
    Comparison(ComparisonAction),
}

impl RepositoryPullRequestsAction {
    pub fn bar(action: PullRequestBarAction) -> Self {
        Self::Bar(Box::new(action))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOutcome {
    pub notice: Option<&'static str>,
    pub reload: bool,
    pub failed: bool,
    pub skipped: usize,
}

pub fn sync_outcome(summary: &PrSyncSummary) -> SyncOutcome {
    let (notice, reload, failed) = match summary {
        PrSyncSummary::Synced { status: PrSyncStatus::Complete, .. } => (None, true, false),
        PrSyncSummary::Synced { status: PrSyncStatus::Partial, .. } => {
            (Some(copy::REPO_PR_SYNC_PARTIAL), true, false)
        }
        PrSyncSummary::Synced { status: PrSyncStatus::Failed, .. } => {
            (Some(copy::REPO_PR_SYNC_FAILED_STATUS), true, true)
        }
        PrSyncSummary::Unsupported => (Some(copy::REPO_PR_SYNC_UNSUPPORTED), false, false),
    };
    let skipped = match summary {
        PrSyncSummary::Synced { skipped, .. } => *skipped,
        PrSyncSummary::Unsupported => 0,
    };
    SyncOutcome { notice, reload, failed, skipped }
}

pub fn unsent_review(report: &ReplayReport, key: &str) -> Option<&'static str> {
    let ours = |other: &String| other == key;
    if report.sent.iter().any(ours) {
        None
    } else if report.uncertain.iter().any(ours) {
        Some(copy::REVIEW_UNKNOWN)
    } else if report.conflicts.iter().any(|(other, _)| ours(other)) || !report.uncertain.is_empty()
    {
        Some(copy::REVIEW_KEPT)
    } else {
        Some(copy::REVIEW_UNCONFIRMED)
    }
}

pub fn replay_held(report: ReplayReport) -> Result<()> {
    if report.conflicts.is_empty() && report.uncertain.is_empty() {
        Ok(())
    } else {
        Err(Error::Validation { reason: copy::OUTBOX_REPLAY_HELD.to_owned() })
    }
}

fn needs_sync(freshness: &PrCacheFreshness) -> bool {
    match freshness {
        PrCacheFreshness::Fresh { .. } => false,
        PrCacheFreshness::Offline => true,
        PrCacheFreshness::Stale { reason: PrStaleReason::Expired, .. } => true,
        PrCacheFreshness::Stale { fetched_at, reason } => {
            fetched_at.is_none() && *reason != PrStaleReason::RefreshInProgress
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenCount {
    Loading,
    Known(String),
    Unknown,
}

#[derive(Debug, Clone, Copy, Default)]
enum OpenListing {
    Complete,
    CutOff,
    #[default]
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPullRequest {
    Unknown,
    Unreachable,
    Gone,
    Open { head: String, updated_at: Option<i64> },
}

#[derive(Default)]
pub struct RepositoryPullRequestsModel {
    offline: OfflineMarks,
    pub release_confirming: bool,
    offline_owner: Option<(String, String)>,
    gate: LoadGate,
    loading: bool,
    confirming: bool,
    body: Option<RepositoryPullRequestsBody>,
    repository: Option<ProviderRepository>,
    syncing: bool,
    sync_refresh_failed: bool,
    sync_wanted: bool,
    sync_backoff: bool,
    automatic_sync_off: bool,
    search_pages_left: u32,
    page_failed: bool,
    resync: bool,
    selected: Option<u64>,
    requested: Option<u64>,
    marked: BTreeSet<u64>,
    collapsed_stacks: HashSet<StackKey>,
    stacks: StackLeads,
    ci: Option<CiInsightsBody>,
    deployed: Option<DeployedPreview>,
    looked_up_deployments: HashMap<DeploymentLookup, DeployedPreview>,
    conversation: Option<Vec<ConversationComment>>,
    pub linked_issues: LinkedIssueKeys,
    pub bar: PullRequestBarState,
    pub local_form: LocalPullRequestForm,
    preview_inputs: super::pull_request_preview::PreviewInputs,
    filter: PullRequestFilter,
    visible_order: Vec<usize>,
    shown_order: Vec<usize>,
    suggestions: Vec<Suggestion>,
    suggestions_open: bool,
    highlighted: Option<String>,
    query_cursor: usize,
    caret_request: Option<usize>,
    facet_open: Option<PrFacet>,
    facet_filter: String,
    facet_options: Vec<FacetOption>,
    state_views: HashMap<PullRequestStateFilter, LinkedView>,
    open_backfill: bool,
    open_pull_requests: Vec<NormalizedPullRequest>,
    complete_open_numbers: Vec<u64>,
    open_listing: OpenListing,
    views: PrSavedViews,
    accounts: AccountMaps,
    viewer_teams_loaded: bool,
}

impl RepositoryPullRequestsModel {
    pub fn filter(&self) -> &PullRequestFilter {
        &self.filter
    }

    pub fn matched_count(&self) -> usize {
        self.visible_order.len()
    }

    pub fn listed_count(&self) -> usize {
        match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => {
                let local = view.local.iter().filter(|row| self.filter.state.admits_local(row));
                self.visible_order.len() + local.count()
            }
            Some(RepositoryPullRequestsBody::Local(rows)) => rows.len(),
            _ => 0,
        }
    }

    pub fn visible_rows(&self) -> Vec<&PullRequestRowView> {
        match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => {
                self.visible_order.iter().filter_map(|index| view.rows.get(*index)).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn shown_rows(&self) -> Vec<&PullRequestRowView> {
        match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => {
                self.shown_order.iter().filter_map(|index| view.rows.get(*index)).collect()
            }
            _ => Vec::new(),
        }
    }

    fn refresh_visible_order(&mut self) {
        (self.visible_order, self.shown_order, self.stacks) = match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => {
                let positions: HashMap<u64, usize> =
                    view.rows.iter().enumerate().map(|(index, row)| (row.number, index)).collect();
                let ordered = |rows: &[&PullRequestRowView]| -> Vec<usize> {
                    rows.iter().filter_map(|row| positions.get(&row.number).copied()).collect()
                };
                let mut rows = view.visible(&self.filter);
                let visible = ordered(&rows);
                let stacks = collapse_stacks(&mut rows, None, &self.collapsed_stacks);
                (visible, ordered(&rows), stacks)
            }
            _ => (Vec::new(), Vec::new(), StackLeads::new()),
        };
    }

    pub fn set_query(&mut self, query: String) {
        self.query_cursor = query.len();
        self.apply_query(query);
        self.close_suggestions();
    }

    fn apply_query(&mut self, query: String) {
        self.filter.parsed = PrListQuery::parse(&query);
        self.search_pages_left = search_budget(&self.filter.parsed);
        self.page_failed = false;
        self.filter.query = query;
        self.refresh_visible_order();
        self.retain_selection();
        self.recount_segments();
        self.refresh_facet();
    }

    pub fn select_view(&mut self, query: String, scope: ViewScope) -> bool {
        self.set_query(query);
        match scope {
            ViewScope::KeepSegment => false,
            ViewScope::Set(state) => self.set_state_filter(state),
        }
    }

    pub fn edit_query(&mut self, query: String, cursor: Option<usize>) {
        self.apply_query(query);
        match cursor {
            Some(cursor) => {
                self.query_cursor = cursor;
                self.suggestions_open = true;
                self.refresh_suggestions();
            }
            None => self.close_suggestions(),
        }
    }

    pub fn move_caret(&mut self, query: &str, cursor: usize) -> bool {
        let moved =
            self.suggestions_open && self.query_cursor != cursor && self.filter.query == query;
        if moved {
            self.query_cursor = cursor;
            self.refresh_suggestions();
        }
        moved
    }

    pub fn suggestions(&self) -> &[Suggestion] {
        &self.suggestions
    }

    pub fn suggestions_open(&self) -> bool {
        self.suggestions_open && !self.suggestions.is_empty()
    }

    pub fn highlighted_suggestion(&self) -> Option<usize> {
        let first = (!self.suggestions.is_empty()).then_some(0);
        self.highlighted
            .as_ref()
            .and_then(|label| self.suggestions.iter().position(|item| item.label == *label))
            .or(first)
    }

    pub fn close_suggestions(&mut self) {
        self.suggestions_open = false;
        self.suggestions.clear();
        self.highlighted = None;
    }

    pub fn step_suggestion(&mut self, step: HighlightStep) {
        let count = self.suggestions.len();
        let Some(current) = self.highlighted_suggestion() else {
            return;
        };
        let target = match step {
            HighlightStep::First => 0,
            HighlightStep::Last => count - 1,
            HighlightStep::Next => (current + 1) % count,
            HighlightStep::Previous => (current + count - 1) % count,
        };
        self.highlighted = self.suggestions.get(target).map(|item| item.label.clone());
    }

    pub fn replace_token(&mut self, span: Range<usize>, original: &str, fix: &str) -> Result<()> {
        let query = &self.filter.query;
        let stale = || Error::Validation { reason: copy::PR_QUERY_EDIT_STALE.to_owned() };
        if query.get(span.clone()) != Some(original) {
            return Err(stale());
        }
        let edit = splice_token(query, span, fix).ok_or_else(stale)?;
        self.edit_query(edit.query, None);
        self.caret_request = Some(edit.caret);
        Ok(())
    }

    pub fn accept_suggestion(&mut self, label: &str) -> bool {
        let Some(item) = self.suggestions.iter().find(|item| item.label == label) else {
            return false;
        };
        let (applied, caret, completes_term) =
            (item.applied.clone(), item.caret, item.completes_term);
        self.edit_query(applied, Some(caret));
        self.caret_request = Some(caret);
        if completes_term {
            self.close_suggestions();
        }
        true
    }

    pub fn accept_highlighted_suggestion(&mut self) -> bool {
        let label = self
            .highlighted_suggestion()
            .and_then(|index| self.suggestions.get(index))
            .map(|item| item.label.clone());
        label.is_some_and(|label| self.accept_suggestion(&label))
    }

    pub fn take_caret_request(&mut self) -> Option<usize> {
        self.caret_request.take()
    }

    fn refresh_suggestions(&mut self) {
        if !self.suggestions_open {
            return;
        }
        let rows = loaded_rows(self.body.as_ref());
        match suggestions(&self.filter.query, self.query_cursor, &rows) {
            Some(items) if !items.is_empty() => self.suggestions = items,
            _ => self.close_suggestions(),
        }
    }

    pub fn facet_open(&self) -> Option<PrFacet> {
        self.facet_open
    }

    pub fn facet_filter(&self) -> &str {
        &self.facet_filter
    }

    pub fn facet_options(&self) -> &[FacetOption] {
        &self.facet_options
    }

    pub fn set_facet_menu(&mut self, facet: Option<PrFacet>) {
        self.facet_open = facet;
        self.facet_filter.clear();
        self.refresh_facet();
    }

    pub fn edit_facet_filter(&mut self, text: String) {
        self.facet_filter = text;
        self.refresh_facet();
    }

    pub fn toggle_facet(
        &mut self,
        option: FacetKey,
        value: &str,
    ) -> std::result::Result<(), FacetRefusal> {
        let applied = self.filter.parsed.toggled(&self.filter.query, option, value)?;
        self.set_query(applied);
        if option.key == TermKey::Sort {
            self.set_facet_menu(None);
        }
        Ok(())
    }

    fn refresh_facet(&mut self) {
        self.facet_options = match self.facet_open {
            Some(facet) => {
                let rows = loaded_rows(self.body.as_ref());
                self.filter.parsed.facet_options(facet, &self.facet_filter, &rows)
            }
            None => Vec::new(),
        };
    }

    pub fn set_state_filter(&mut self, state: PullRequestStateFilter) -> bool {
        let previous_state = self.filter.state;
        let changed = previous_state != state;
        self.filter.state = state;
        if let (true, Some(RepositoryPullRequestsBody::Linked(view))) = (changed, &mut self.body) {
            let mut next = match self.state_views.remove(&state) {
                Some(cached) => cached,
                None => LinkedView {
                    rows: Vec::new(),
                    local: view.local.clone(),
                    freshness: view.freshness.clone(),
                    stale_remote: view.stale_remote.clone(),
                    loading: true,
                    page: 0,
                    has_more: false,
                    truncated: false,
                    paging: false,
                    counts: NO_COUNTS,
                },
            };
            next.local.clone_from(&view.local);
            next.loading = true;
            next.paging = false;
            let previous = std::mem::replace(view, next);
            self.state_views.insert(previous_state, previous);
            self.selected = None;
            self.marked.clear();
            self.ci = None;
            self.conversation = None;
            self.deployed = None;
            self.page_failed = false;
        }
        self.search_pages_left = search_budget(&self.filter.parsed);
        self.page_failed = false;
        self.refresh_counts();
        if !changed {
            self.retain_selection();
        }
        changed
    }

    fn refresh_counts(&mut self) {
        let loaded = loaded_state_views(&self.body, &self.state_views, self.filter.state);
        self.views.recount(self.filter.state, &loaded);
        self.recount_segments();
        self.refresh_suggestions();
        self.refresh_facet();
        self.refresh_visible_order();
    }

    fn recount_segments(&mut self) {
        let loaded = loaded_state_views(&self.body, &self.state_views, self.filter.state);
        let counts = segment_counts(&loaded, &self.filter.parsed);
        if let Some(RepositoryPullRequestsBody::Linked(view)) = &mut self.body {
            view.counts = counts;
        }
    }

    pub fn open_count(&self) -> OpenCount {
        if self.loading && !self.confirming {
            return OpenCount::Loading;
        }
        let Some(RepositoryPullRequestsBody::Linked(active)) = &self.body else {
            return OpenCount::Unknown;
        };
        let source = match self.filter.state {
            PullRequestStateFilter::Open => Some(active),
            _ => self.state_views.get(&PullRequestStateFilter::Open),
        };
        match source {
            Some(source) if source.loading => OpenCount::Loading,
            Some(source) => {
                let open = |row: &&PullRequestRowView| row.detail.state == Some(PrQueryState::Open);
                OpenCount::Known(count_text(
                    source.rows.iter().filter(open).count(),
                    source.is_partial(),
                ))
            }
            None if self.open_backfill => OpenCount::Loading,
            None => OpenCount::Unknown,
        }
    }

    pub fn view_chips(&self) -> Vec<ViewChipView> {
        self.views.chips(&self.filter.query, self.filter.state, self.teams_unknown())
    }

    fn teams_unknown(&self) -> bool {
        self.viewer_teams_loaded
            && self.repository.as_ref().is_some_and(|repository| {
                self.accounts.provider_kinds.get(&repository.connection_id)
                    == Some(&ProviderKind::GitHub)
                    && !self.accounts.viewer_teams.contains_key(&repository.connection_id)
            })
    }

    pub fn view_naming(&self) -> Option<&str> {
        self.views.naming()
    }

    pub fn begin_view_naming(&mut self) -> Result<()> {
        self.views.begin_naming(&self.filter.parsed)
    }

    pub fn edit_view_name(&mut self, text: String) {
        self.views.edit_name(text);
    }

    pub fn cancel_view_naming(&mut self) {
        self.views.cancel_naming();
    }

    pub fn prepare_view_save(&self) -> Result<(String, SavedPrViewInput)> {
        self.views.prepare_save(&self.filter.parsed)
    }

    pub fn view_account(&self) -> Result<String> {
        self.views.account()
    }

    pub fn views_request(&self) -> Option<(u64, String)> {
        let repository = self.repository.as_ref()?;
        Some((self.gate.current(), repository.connection_id.clone()))
    }

    pub fn apply_account_views(&mut self, loaded: Option<AccountViews>) -> Vec<Error> {
        let repository_id = match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => {
                view.rows.first().map(|row| row.facts.repository_id.as_str())
            }
            _ => None,
        };
        let open = self
            .repository
            .as_ref()
            .map(|repository| OpenRepository { full_path: &repository.full_path, repository_id });
        let refusals = self.views.apply(loaded, open.as_ref());
        self.refresh_counts();
        refusals
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn repository(&self) -> Option<&ProviderRepository> {
        self.repository.as_ref()
    }

    pub fn reference_urls(&self) -> Option<ReferenceUrls> {
        let repository = self.repository.as_ref()?;
        let kind = self.accounts.provider_kinds.get(&repository.connection_id)?;
        Some(ReferenceUrls::new(*kind, &repository.web_url))
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn set_viewer_teams(&mut self, stored: Vec<ConnectionViewerTeams>) {
        self.accounts.viewer_teams =
            stored.into_iter().map(|record| (record.connection_id, record.teams)).collect();
        self.viewer_teams_loaded = true;
    }

    pub fn set_viewers(&mut self, accounts: &[ProviderAccount]) {
        self.accounts.viewers = accounts
            .iter()
            .map(|account| (account.connection_id.clone(), account.login.clone()))
            .collect();
        self.accounts.provider_kinds =
            accounts.iter().map(|account| (account.connection_id.clone(), account.kind)).collect();
    }

    pub fn deselect(&mut self) {
        self.selected = None;
        self.ci = None;
        self.conversation = None;
        self.deployed = None;
        self.bar.reset();
    }

    pub fn preview_inputs(&self) -> Option<super::pull_request_preview::PreviewInputs> {
        self.repository.as_ref().map(|_| self.preview_inputs.clone())
    }

    pub fn close(&mut self) {
        self.cancel_view_naming();
        self.gate.begin();
        self.loading = false;
    }

    pub fn body(&self) -> Option<&RepositoryPullRequestsBody> {
        self.body.as_ref()
    }

    pub fn ci(&self) -> Option<&CiInsightsBody> {
        self.ci.as_ref()
    }

    pub fn deployed_preview(&self) -> Option<&DeployedPreview> {
        self.deployed.as_ref()
    }

    pub fn recall_deployed_preview(&mut self, lookup: &DeploymentLookup) -> bool {
        let Some(found) = self.looked_up_deployments.get(lookup) else { return false };
        self.deployed = Some(found.clone());
        true
    }

    pub fn apply_deployed_preview(
        &mut self,
        repository: &ProviderRepository,
        number: u64,
        lookup: Option<DeploymentLookup>,
        found: Option<DeployedPreview>,
    ) {
        if let (Some(lookup), Some(found)) = (lookup, &found) {
            self.looked_up_deployments.insert(lookup, found.clone());
        }
        if self.selected == Some(number) && self.repository.as_ref() == Some(repository) {
            self.deployed = found;
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn confirming(&self) -> bool {
        self.confirming
    }

    pub fn first_load_failed(&self) -> bool {
        matches!(self.body, Some(RepositoryPullRequestsBody::Unavailable))
    }

    pub fn review_for(&self, head_branch: &str, head_oid: &str) -> ReviewLookup {
        let Some(RepositoryPullRequestsBody::Linked(view)) = &self.body else {
            return ReviewLookup::Unavailable;
        };
        view.rows
            .iter()
            .find(|row| {
                row.detail.state == Some(PrQueryState::Open)
                    && row.head.as_ref().is_some_and(|head| {
                        head.branch.as_deref() == Some(head_branch) && head.oid == head_oid
                    })
            })
            .map_or(ReviewLookup::Absent, |row| {
                ReviewLookup::Open(Box::new(ReviewTarget::from_row(row)))
            })
    }

    pub fn reviewer_pool(&self, current: &PullRequestRowView) -> ReviewerPool {
        match &self.body {
            Some(RepositoryPullRequestsBody::Linked(view)) => ReviewerPool::of(&view.rows, current),
            Some(_) | None => ReviewerPool::of([current], current),
        }
    }

    pub fn selected_row(&self) -> Option<&PullRequestRowView> {
        let Some(RepositoryPullRequestsBody::Linked(view)) = &self.body else {
            return None;
        };
        view.row(self.selected?)
    }

    pub fn selected_review_target(&self) -> Option<ReviewTarget> {
        let Some(RepositoryPullRequestsBody::Linked(view)) = &self.body else {
            return None;
        };
        let target = ReviewTarget::from_row(view.row(self.selected?)?);
        Some(target.in_list(self.visible_rows()))
    }

    pub fn syncing(&self) -> bool {
        self.syncing
    }

    pub fn settled_unlinked(&self) -> bool {
        !self.loading && self.repository.is_none() && self.body.is_some()
    }

    fn clear_unavailable(&mut self) {
        if matches!(self.body, Some(RepositoryPullRequestsBody::Unavailable)) {
            self.body = None;
        }
    }

    pub fn begin_load(&mut self) -> u64 {
        self.clear_unavailable();
        self.confirming = false;
        self.sync_wanted = false;
        self.state_views.clear();
        self.open_backfill = false;
        self.deselect();
        self.marked.clear();
        self.loading = true;
        self.gate.begin()
    }

    pub fn begin_subview_load(&mut self) -> (u64, bool) {
        if self.selected_row().is_some() {
            (self.begin_reload(), false)
        } else {
            (self.begin_load(), true)
        }
    }

    pub fn begin_reload(&mut self) -> u64 {
        self.clear_unavailable();
        self.confirming = false;
        self.open_backfill = false;
        self.sync_wanted = false;
        self.loading = true;
        self.gate.begin()
    }

    pub fn sync_refresh_target(&self) -> Option<(u64, ProviderRepository)> {
        match &self.body {
            Some(RepositoryPullRequestsBody::Linked(_)) if !self.loading => {
                Some((self.gate.current(), self.repository.clone()?))
            }
            _ => None,
        }
    }

    pub fn first_sync_refresh_failure(&mut self, generation: u64) -> bool {
        self.gate.admits(generation) && !std::mem::replace(&mut self.sync_refresh_failed, true)
    }

    pub fn apply_sync_refresh(
        &mut self,
        generation: u64,
        page: &PrPageResponse,
        now_seconds: i64,
    ) -> Result<()> {
        let (true, false, Some(repository), Some(RepositoryPullRequestsBody::Linked(view))) =
            (self.gate.admits(generation), self.loading, &self.repository, &mut self.body)
        else {
            return Ok(());
        };
        let rows = self
            .accounts
            .context(repository, &self.open_pull_requests, now_seconds)
            .rows(&page.items)?;
        let (targets, bases) = preview_inputs(&page.items)?;
        let mut fresh = Vec::new();
        for (item, row) in page.items.iter().zip(rows) {
            match view.rows.iter().position(|held| i32::try_from(held.number) == Ok(item.number)) {
                Some(index) => view.rows[index] = row,
                None => fresh.push(row),
            }
        }
        view.rows.splice(0..0, fresh);
        view.freshness = freshness_view(&page.freshness);
        self.preview_inputs.0.extend(targets);
        self.preview_inputs.1.extend(bases);
        self.refresh_counts();
        Ok(())
    }

    pub fn begin_focus_reload(&mut self) -> Option<(u64, bool)> {
        if self.loading
            || !matches!(self.body, Some(RepositoryPullRequestsBody::Linked(_)))
            || self.selected.is_some()
        {
            return None;
        }
        let auto_sync = !self.sync_backoff;
        Some((self.begin_reload(), auto_sync))
    }

    pub fn apply_review_verdict(&mut self, number: u64, verdict: ReviewVerdict) {
        if let Some(RepositoryPullRequestsBody::Linked(view)) = &mut self.body
            && let Some(row) = view.rows.iter_mut().find(|row| row.number == number)
        {
            row.apply_review_verdict(verdict);
            self.refresh_visible_order();
        }
    }

    pub fn is_linked_to(&self, repository: &ProviderRepository) -> bool {
        self.is_linked_to_remote(&repository.connection_id, &repository.remote_id)
    }

    pub fn is_linked_to_remote(&self, connection_id: &str, remote_id: &str) -> bool {
        self.repository.as_ref().is_some_and(|linked| {
            linked.connection_id == connection_id && linked.remote_id == remote_id
        })
    }

    pub fn record_sync(&mut self, failed: bool) {
        self.sync_backoff = failed;
    }

    pub fn begin_sync(&mut self) -> Option<ProviderRepository> {
        if self.syncing {
            return None;
        }
        let repository = self.repository.clone()?;
        self.syncing = true;
        Some(repository)
    }

    pub fn set_automatic_sync(&mut self, enabled: Option<bool>) {
        self.automatic_sync_off = enabled == Some(false);
    }

    pub fn begin_periodic_sync(&mut self) -> Option<ProviderRepository> {
        if self.sync_backoff || self.automatic_sync_off {
            return None;
        }
        self.begin_sync()
    }

    pub fn begin_auto_sync(&mut self) -> Option<ProviderRepository> {
        if !std::mem::take(&mut self.sync_wanted) || self.automatic_sync_off {
            return None;
        }
        if self.syncing {
            self.resync = true;
            return None;
        }
        self.begin_sync()
    }

    pub fn finish_sync(&mut self) -> Option<ProviderRepository> {
        self.syncing = false;
        self.sync_refresh_failed = false;
        if !std::mem::take(&mut self.resync) {
            return None;
        }
        self.begin_sync()
    }

    pub fn fail_load(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        if admitted {
            self.loading = false;
            self.confirming = false;
            match &mut self.body {
                Some(RepositoryPullRequestsBody::Linked(view)) => view.loading = false,
                Some(_) => {}
                None => self.body = Some(RepositoryPullRequestsBody::Unavailable),
            }
            self.refresh_counts();
            self.retain_selection();
        }
        admitted
    }

    pub fn open_pull_request(&self, number: u64) -> OpenPullRequest {
        let listed = self
            .open_pull_requests
            .iter()
            .find(|pull_request| u64::try_from(pull_request.number) == Ok(number));
        match listed {
            Some(pull_request) => OpenPullRequest::Open {
                head: pull_request.head_oid.clone(),
                updated_at: pull_request.provider_updated_at,
            },
            None => match self.open_listing {
                OpenListing::Complete => OpenPullRequest::Gone,
                OpenListing::CutOff => OpenPullRequest::Unknown,
                OpenListing::Unreachable => OpenPullRequest::Unreachable,
            },
        }
    }

    pub fn apply_stored(
        &mut self,
        generation: u64,
        stored: &RepositoryPullRequests,
        now_seconds: i64,
    ) -> Result<bool> {
        let empty = matches!(self.body, None | Some(RepositoryPullRequestsBody::Unavailable));
        if !empty || !self.gate.admits(generation) {
            return Ok(false);
        }
        let running = self.loading;
        self.apply_loaded(generation, stored, now_seconds)?;
        self.loading = running;
        self.confirming = running;
        Ok(true)
    }

    pub fn deny_access(&mut self, generation: u64) -> Result<()> {
        let denied = RepositoryPullRequests::NotLinked(NotLinkedReason::UnverifiedCandidate);
        self.apply_loaded(generation, &denied, UNDATED)
    }

    pub fn apply_loaded(
        &mut self,
        generation: u64,
        loaded: &RepositoryPullRequests,
        now_seconds: i64,
    ) -> Result<()> {
        if !self.gate.admits(generation) {
            return Ok(());
        }
        let held = self.selected_row().cloned();
        let (mut targets, mut bases) = self.preview_inputs.clone();
        self.loading = false;
        self.confirming = false;
        self.page_failed = false;
        self.sync_wanted = false;
        if !matches!(loaded, RepositoryPullRequests::Linked(_)) {
            self.repository = None;
            self.open_pull_requests.clear();
            self.complete_open_numbers.clear();
            self.open_listing = OpenListing::Unreachable;
            self.offline.clear();
            self.offline_owner = None;
            self.state_views.clear();
            self.preview_inputs = Default::default();
            self.views.apply(None, None);
        }
        self.body = Some(match loaded {
            RepositoryPullRequests::NotLinked(reason) => RepositoryPullRequestsBody::Notice {
                line: copy::REPO_PR_NOT_LINKED,
                detail: Some(not_linked_line(*reason).to_owned()),
            },
            RepositoryPullRequests::Ambiguous(candidates) => RepositoryPullRequestsBody::Notice {
                line: copy::REPO_PR_AMBIGUOUS,
                detail: Some(format!(
                    "{}{}",
                    copy::REPO_PR_AMBIGUOUS_PREFIX,
                    candidates.join(symbols::LIST_SEPARATOR)
                )),
            },
            RepositoryPullRequests::Local(records) => {
                RepositoryPullRequestsBody::Local(local_rows(records, now_seconds))
            }
            RepositoryPullRequests::Linked(linked) => self.apply_linked(linked, now_seconds)?,
        });
        if let (Some(held), Some(RepositoryPullRequestsBody::Linked(view))) = (held, &mut self.body)
            && view.is_partial()
            && view.row(held.number).is_none()
        {
            self.preview_inputs.0.extend(targets.remove_entry(&held.number));
            self.preview_inputs.1.extend(bases.remove_entry(&held.number));
            view.rows.push(held);
        }
        self.search_pages_left = search_budget(&self.filter.parsed);
        self.refresh_counts();
        self.retain_selection();
        Ok(())
    }

    fn retain_selection(&mut self) {
        let present = self
            .selected
            .is_some_and(|number| self.visible_rows().iter().any(|row| row.number == number));
        if !present {
            self.deselect();
        }
        self.retain_marks();
    }

    fn retain_marks(&mut self) {
        let visible: BTreeSet<u64> = self.visible_rows().iter().map(|row| row.number).collect();
        self.marked.retain(|number| visible.contains(number));
    }

    pub fn stacks(&self) -> &StackLeads {
        &self.stacks
    }

    pub fn toggle_stack(&mut self, key: StackKey) {
        if !self.collapsed_stacks.remove(&key) {
            self.collapsed_stacks.insert(key);
        }
        self.refresh_visible_order();
    }

    pub fn toggle_mark(&mut self, number: u64) {
        if !self.marked.remove(&number) {
            self.marked.insert(number);
        }
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
    }

    pub fn marked(&self) -> &BTreeSet<u64> {
        &self.marked
    }

    pub fn marked_targets(&self) -> Vec<ReviewTarget> {
        let Some(RepositoryPullRequestsBody::Linked(view)) = &self.body else {
            return Vec::new();
        };
        self.marked
            .iter()
            .filter_map(|number| view.row(*number))
            .map(ReviewTarget::from_row)
            .collect()
    }

    fn apply_linked(
        &mut self,
        linked: &LinkedPullRequests,
        now_seconds: i64,
    ) -> Result<RepositoryPullRequestsBody> {
        let view = self.linked_view(linked, now_seconds)?;
        let (targets, bases) = preview_inputs(&linked.page.items)?;
        self.preview_inputs = (targets, bases);
        let owner = (linked.repository.connection_id.clone(), linked.repository.remote_id.clone());
        if self.offline_owner.as_ref() != Some(&owner) {
            self.offline.clear();
            self.offline_owner = Some(owner);
        }
        self.repository = Some(linked.repository.clone());
        self.open_listing = match freshness_view(&linked.page.freshness).indicator {
            Some(SyncIndicator::Failed) => OpenListing::Unreachable,
            _ if linked.page.truncated => OpenListing::CutOff,
            _ => OpenListing::Complete,
        };
        self.complete_open_numbers = if linked.page.truncated {
            Vec::new()
        } else {
            linked
                .open_pull_requests
                .iter()
                .map(|pull_request| {
                    u64::try_from(pull_request.number).map_err(|_| Error::Validation {
                        reason: copy::REPO_PR_NUMBER_INVALID.to_owned(),
                    })
                })
                .collect::<Result<_>>()?
        };
        self.open_pull_requests.clone_from(&linked.open_pull_requests);
        self.sync_wanted = needs_sync(&linked.page.freshness);
        Ok(RepositoryPullRequestsBody::Linked(view))
    }

    fn linked_view(&self, linked: &LinkedPullRequests, now_seconds: i64) -> Result<LinkedView> {
        let rows = self
            .accounts
            .context(&linked.repository, &linked.open_pull_requests, now_seconds)
            .rows(&linked.page.items)?;
        let local = match &linked.local {
            LocalListing::Listed(records) => local_rows(records, now_seconds),
            LocalListing::RemoteEndpoint
            | LocalListing::Unavailable(_)
            | LocalListing::Refused(_) => Vec::new(),
        };
        Ok(LinkedView {
            rows,
            local,
            freshness: freshness_view(&linked.page.freshness),
            stale_remote: linked.stale_remote_url.as_ref().map(stale_remote_line),
            loading: false,
            page: linked.page.page,
            has_more: linked.page.has_more,
            truncated: linked.page.truncated,
            paging: false,
            counts: NO_COUNTS,
        })
    }

    pub fn set_offline(&mut self, target: &ProviderRepository, mut marks: RepositoryOfflineMarks) {
        if self.is_linked_to(target) {
            let remotes = marks.remove(&target.connection_id);
            self.offline = remotes
                .and_then(|mut m| m.remove(&target.remote_id))
                .into_iter()
                .flatten()
                .collect();
        }
    }

    pub fn repository_offline_synced_at(&self) -> Option<Option<i64>> {
        open_offline_synced_at(&self.offline, self.complete_open_numbers.iter().copied())
    }

    pub fn offline(&self) -> &OfflineMarks {
        &self.offline
    }

    pub fn begin_open_backfill(&mut self) -> Option<u64> {
        let backfill = matches!(self.body, Some(RepositoryPullRequestsBody::Linked(_)))
            && self.filter.state != PullRequestStateFilter::Open
            && !self.state_views.contains_key(&PullRequestStateFilter::Open)
            && !self.open_backfill;
        if backfill {
            self.open_backfill = true;
            return Some(self.gate.current());
        }
        None
    }

    pub fn apply_open_backfill(
        &mut self,
        generation: u64,
        loaded: &RepositoryPullRequests,
        now_seconds: i64,
    ) -> Result<()> {
        if !self.gate.admits(generation) {
            return Ok(());
        }
        self.open_backfill = false;
        if let RepositoryPullRequests::Linked(linked) = loaded {
            let view = self.linked_view(linked, now_seconds)?;
            self.state_views.insert(PullRequestStateFilter::Open, view);
            self.refresh_counts();
        }
        Ok(())
    }

    pub fn fail_open_backfill(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        if admitted {
            self.open_backfill = false;
        }
        admitted
    }

    pub fn begin_load_more(&mut self) -> Option<(u64, ProviderRepository, u32)> {
        let Some(RepositoryPullRequestsBody::Linked(view)) = &mut self.body else {
            return None;
        };
        if !view.has_more || view.paging || view.loading || self.page_failed {
            return None;
        }
        view.paging = true;
        Some((self.gate.current(), self.repository.clone()?, view.page + 1))
    }

    pub fn begin_search_walk(&mut self) -> Option<(u64, ProviderRepository, u32)> {
        let Some(RepositoryPullRequestsBody::Linked(_)) = &self.body else {
            return None;
        };
        let matched = self.visible_order.len();
        if self.search_pages_left == 0 || matched >= REPOSITORY_PULL_REQUEST_PAGE_SIZE as usize {
            return None;
        }
        self.begin_scroll_page()
    }

    pub fn fail_page(&mut self, generation: u64) {
        if let (true, Some(RepositoryPullRequestsBody::Linked(view))) =
            (self.gate.admits(generation), &mut self.body)
        {
            view.paging = false;
            self.page_failed = true;
        }
    }

    pub fn begin_scroll_page(&mut self) -> Option<(u64, ProviderRepository, u32)> {
        if self.filter.parsed.narrows_beyond_state() && self.search_pages_left == 0 {
            return None;
        }
        let next = self.begin_load_more()?;
        self.search_pages_left = self.search_pages_left.saturating_sub(1);
        Some(next)
    }

    pub fn rearm_search_on_scroll(&mut self) {
        if self.search_pages_left == 0
            && matches!(&self.body, Some(RepositoryPullRequestsBody::Linked(view))
                if !view.loading && !view.paging && view.has_more)
            && !self.page_failed
        {
            self.search_pages_left = search_budget(&self.filter.parsed);
        }
    }

    pub fn apply_page(
        &mut self,
        generation: u64,
        page: &PrPageResponse,
        now_seconds: i64,
    ) -> Result<()> {
        let (true, Some(repository), Some(RepositoryPullRequestsBody::Linked(view))) =
            (self.gate.admits(generation), &self.repository, &mut self.body)
        else {
            return Ok(());
        };
        view.paging = false;
        if page.page != view.page + 1 {
            return Ok(());
        }
        let context = self.accounts.context(repository, &self.open_pull_requests, now_seconds);
        let rows = context.rows(&page.items)?;
        let (targets, bases) = preview_inputs(&page.items)?;
        self.preview_inputs.0.extend(targets);
        self.preview_inputs.1.extend(bases);
        view.rows.retain(|held| rows.iter().all(|row| row.number != held.number));
        view.rows.extend(rows);
        view.page = page.page;
        view.has_more = page.has_more;
        self.refresh_counts();
        Ok(())
    }

    pub fn select(&mut self, number: u64) -> Option<(ProviderRepository, u64)> {
        let repository = self.repository.clone()?;
        self.requested = None;
        self.selected = Some(number);
        self.bar.reset();
        self.ci = Some(CiInsightsBody::Loading);
        self.conversation = None;
        self.deployed = None;
        Some((repository, number))
    }

    pub fn request_selection(&mut self, number: u64) -> Option<(ProviderRepository, u64)> {
        let selection = self.select(number);
        self.requested = Some(number);
        selection
    }

    pub fn lists(&self, number: u64) -> bool {
        self.visible_rows().iter().any(|row| row.number == number)
    }

    pub fn take_requested_selection(&mut self) -> Option<(ProviderRepository, u64)> {
        let number = self.requested.take()?;
        if !self.lists(number) && self.holds(number) {
            self.set_query(String::new());
        }
        if self.lists(number) { self.select(number) } else { None }
    }

    fn holds(&self, number: u64) -> bool {
        matches!(&self.body, Some(RepositoryPullRequestsBody::Linked(view)) if view.row(number).is_some())
    }

    pub fn unloaded_request(&self) -> Option<(ProviderRepository, u64)> {
        let number = self.requested.filter(|number| !self.holds(*number))?;
        self.repository.clone().map(|repository| (repository, number))
    }

    pub fn apply_requested(
        &mut self,
        generation: u64,
        pull_request: &NormalizedPullRequest,
        now_seconds: i64,
    ) -> Result<Option<(ProviderRepository, u64)>> {
        let requested = self.requested.and_then(|number| i32::try_from(number).ok());
        let (true, Some(repository), Some(RepositoryPullRequestsBody::Linked(view))) = (
            self.gate.admits(generation) && requested == Some(pull_request.number),
            &self.repository,
            &mut self.body,
        ) else {
            return Ok(None);
        };
        if view.rows.iter().all(|row| i32::try_from(row.number) != Ok(pull_request.number)) {
            let context = self.accounts.context(repository, &self.open_pull_requests, now_seconds);
            view.rows.extend(context.rows([pull_request])?);
            let (targets, bases) = preview_inputs(std::slice::from_ref(pull_request))?;
            self.preview_inputs.0.extend(targets);
            self.preview_inputs.1.extend(bases);
            self.refresh_counts();
        }
        Ok(self.take_requested_selection())
    }

    pub fn clear_selection(&mut self) {
        self.requested = None;
        self.selected = None;
        self.ci = None;
        self.conversation = None;
        self.deployed = None;
    }

    pub fn select_cursor(&mut self, movement: CardMove) -> Option<(ProviderRepository, u64)> {
        let Some(RepositoryPullRequestsBody::Linked(_)) = &self.body else {
            return None;
        };
        let rows = self.shown_rows();
        let position = |key: &str| rows.iter().position(|row| row.key == key);
        let current = self.selected_row().and_then(|row| {
            position(&row.key).or_else(|| position(stack_lead_of(&self.stacks, &row.key)?))
        });
        let target = match (movement, current) {
            (CardMove::Previous, None) => rows.len().checked_sub(1)?,
            _ => cursor_target(movement, current, rows.len())?,
        };
        let number = rows.get(target)?.number;
        self.select(number)
    }

    pub fn refresh_ci(&mut self) -> Option<(ProviderRepository, u64)> {
        let number = self.selected?;
        self.select(number)
    }

    pub fn apply_ci(&mut self, number: u64, body: CiInsightsBody) {
        if self.selected == Some(number) {
            self.ci = Some(body);
        }
    }

    pub fn conversation(&self) -> Option<&[ConversationComment]> {
        self.conversation.as_deref()
    }

    pub fn conversation_slot(
        &mut self,
        number: u64,
    ) -> Option<&mut Option<Vec<ConversationComment>>> {
        (self.selected == Some(number)).then_some(&mut self.conversation)
    }

    pub fn fail_ci(&mut self, number: u64) {
        if self.selected == Some(number) {
            self.ci = None;
        }
    }
}

fn loaded_rows(body: Option<&RepositoryPullRequestsBody>) -> Vec<&PullRequestRowView> {
    match body {
        Some(RepositoryPullRequestsBody::Linked(view)) => view.rows.iter().collect(),
        _ => Vec::new(),
    }
}
