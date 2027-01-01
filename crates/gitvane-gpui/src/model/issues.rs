use super::WriteAction;
use crate::symbols;
use std::cell::{Cell, Ref, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::mem::{Discriminant, discriminant};
use std::path::PathBuf;

use gpui::{Pixels, Point, SharedString};

use gitvane_core::issue_intake::{
    IssueCursor, IssueListing, IssueScope, IssueSource, PROVIDER_ISSUE_PREFIX, SourceFailure,
    SourceFailureReason, WORK_BRANCH_PREFIX, work_branch_name,
};
use shared_errors::Result;
use shared_types::provider::{
    ProviderIssue, ProviderIssuePage, ProviderIssueState, ProviderIssueTransition, ProviderKind,
    ProviderRepository, ProviderRequestState,
};
use shared_types::{
    BranchCreateRequest, IssueComment, IssueTransition, JiraFieldKind, TrackerAssignee,
    TrackerConnection, TrackerField, TrackerIssueListFailure, TrackerIssuePreview, TrackerProject,
    TrackerProjectLookupFailure, TrackerSource, TrackerStateCategory,
};
use workspace_runtime::mutations::MutationOperation;

use super::agent_task_draft::IssueTicket;
use super::{CardMove, LoadGate, cursor_target};
use crate::copy;
use crate::model::times::{stored_age, stored_notice};

const BRANCH_START_POINT: &str = "HEAD";
const HOVER_KEY_SEPARATOR: char = '\u{1f}';

pub fn hover_key(connection_id: &str, issue_id: &str) -> String {
    format!("{connection_id}{HOVER_KEY_SEPARATOR}{issue_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueOrigin {
    GitHub,
    GitLab,
    Forgejo,
    YouTrack,
    Jira,
}

impl From<TrackerSource> for IssueOrigin {
    fn from(source: TrackerSource) -> Self {
        match source {
            TrackerSource::YouTrack => Self::YouTrack,
            TrackerSource::Jira => Self::Jira,
        }
    }
}

impl From<ProviderKind> for IssueOrigin {
    fn from(kind: ProviderKind) -> Self {
        match kind {
            ProviderKind::GitHub => Self::GitHub,
            ProviderKind::GitLab => Self::GitLab,
            ProviderKind::Forgejo => Self::Forgejo,
        }
    }
}

impl IssueOrigin {
    fn provider(self) -> bool {
        matches!(self, Self::GitHub | Self::GitLab | Self::Forgejo)
    }

    pub const CHOICES: [Option<Self>; 6] = [
        None,
        Some(Self::GitHub),
        Some(Self::GitLab),
        Some(Self::Forgejo),
        Some(Self::YouTrack),
        Some(Self::Jira),
    ];

    pub fn label(choice: Option<Self>) -> &'static str {
        match choice {
            None => copy::ISSUES_SOURCE_ALL.as_str(),
            Some(source) => source_name(source).as_str(),
        }
    }
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IssueFilter {
        #[default]
        Open => (copy::ISSUES_SCOPE_OPEN.as_str(), IssueScope::Open),
        Assigned => (copy::COMMON_ASSIGNED_TO_ME.as_str(), IssueScope::Assigned),
        Mentioned => (copy::ISSUES_SCOPE_MENTIONED.as_str(), IssueScope::Open),
    }
    label: &'static str = 0;
    tracker_scope: IssueScope = 1;
}

impl IssueFilter {
    pub const CHOICES: [Self; 3] = [Self::Open, Self::Assigned, Self::Mentioned];
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IssueStateFilter {
        #[default]
        Open => (copy::COMMON_OPEN.as_str(), ProviderIssueState::Open),
        InProgress => (copy::ISSUES_FILTER_IN_PROGRESS.as_str(), ProviderIssueState::Open),
        Closed => (copy::COMMON_CLOSED.as_str(), ProviderIssueState::Closed),
    }
    label: &'static str = 0;
    provider_state: ProviderIssueState = 1;
}

impl IssueStateFilter {
    const TRACKER: [Self; 2] = [Self::Open, Self::InProgress];
    const PROVIDER: [Self; 3] = [Self::Open, Self::InProgress, Self::Closed];

    fn admits(self, category: TrackerStateCategory) -> bool {
        match self {
            Self::Open => category == TrackerStateCategory::Open,
            Self::InProgress => category == TrackerStateCategory::InProgress,
            Self::Closed => category == TrackerStateCategory::Closed,
        }
    }
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IssueSort {
        #[default]
        Updated => (copy::COMMON_UPDATED.as_str(),),
        Title => (copy::COMMON_TITLE.as_str(),),
        Id => (copy::ISSUES_SORT_LABEL.as_str(),),
    }
    label: &'static str = 0;
}

impl IssueSort {
    pub const CHOICES: [Self; 3] = [Self::Updated, Self::Title, Self::Id];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssuesAction {
    Refresh,
    SavedQueries,
    ToggleReviewed,
    Review(bool),
    SetState(IssueStateFilter),
    SetSort(IssueSort),
    SetSource(Option<IssueOrigin>),
    SetScope(IssueFilter),
    OpenAccounts,
    ConnectTracker,
    OpenIssue(usize),
    OpenInBrowser(usize),
    StartWork(usize),
    GiveToAgent(usize),
    ChooseProjects(usize),
    SelectIssue(usize),
    NavigateLinked(usize),
    GoBack,
    OpenParent,
    CloseDetail,
    LoadTransitions,
    ChooseTransition(usize),
    ApplyTransition,
    OpenStatusMenu(usize),
    PickStatus(usize),
    CloseStatusMenu,
    ToggleTags(usize),
    CloseTags,
    PostComment,
    LinkPullRequest,
    ToggleCommentOrder,
    ToggleComment(usize),
    ToggleSubtasksAll,
    ToggleLinkedResolved(u64),
}

impl IssuesAction {
    pub fn write_action(&self) -> Option<WriteAction> {
        match self {
            Self::StartWork(_) => Some(WriteAction::Branch),
            Self::GiveToAgent(_) => Some(WriteAction::Agent),
            _ => None,
        }
    }

    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::LoadTransitions
                | Self::ApplyTransition
                | Self::OpenStatusMenu(_)
                | Self::PostComment
                | Self::LinkPullRequest
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentOrder {
    #[default]
    Oldest,
    Newest,
}

impl CommentOrder {
    pub fn toggled(self) -> Self {
        match self {
            Self::Oldest => Self::Newest,
            Self::Newest => Self::Oldest,
        }
    }

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Oldest => copy::ISSUE_COMMENTS_OLDEST,
            Self::Newest => copy::ISSUE_COMMENTS_NEWEST,
        }
    }
}

#[derive(Debug, Default)]
pub struct IssueDetailToggles {
    connection_id: String,
    issue_id: String,
    comment_order: CommentOrder,
    comment_expanded: BTreeSet<usize>,
    subtasks_show_all: bool,
    linked_resolved_expanded: BTreeSet<u64>,
}

impl IssueDetailToggles {
    fn matches(&self, connection_id: &str, issue_id: &str) -> bool {
        self.connection_id == connection_id && self.issue_id == issue_id
    }

    fn enter(&mut self, connection_id: &str, issue_id: &str) {
        if !self.matches(connection_id, issue_id) {
            *self = Self {
                connection_id: connection_id.to_owned(),
                issue_id: issue_id.to_owned(),
                ..Self::default()
            };
        }
    }

    pub fn comment_order(&self, connection_id: &str, issue_id: &str) -> CommentOrder {
        if self.matches(connection_id, issue_id) {
            self.comment_order
        } else {
            CommentOrder::default()
        }
    }

    pub fn toggle_comment_order(&mut self, connection_id: &str, issue_id: &str) {
        self.enter(connection_id, issue_id);
        self.comment_order = self.comment_order.toggled();
    }

    pub fn comment_expanded(&self, connection_id: &str, issue_id: &str) -> &BTreeSet<usize> {
        static EMPTY: BTreeSet<usize> = BTreeSet::new();
        if self.matches(connection_id, issue_id) { &self.comment_expanded } else { &EMPTY }
    }

    pub fn toggle_comment(&mut self, connection_id: &str, issue_id: &str, index: usize) {
        self.enter(connection_id, issue_id);
        if !self.comment_expanded.remove(&index) {
            self.comment_expanded.insert(index);
        }
    }

    pub fn subtasks_show_all(&self, connection_id: &str, issue_id: &str) -> bool {
        self.matches(connection_id, issue_id) && self.subtasks_show_all
    }

    pub fn toggle_subtasks_all(&mut self, connection_id: &str, issue_id: &str) {
        self.enter(connection_id, issue_id);
        self.subtasks_show_all = !self.subtasks_show_all;
    }

    pub fn linked_resolved_expanded(&self, connection_id: &str, issue_id: &str) -> &BTreeSet<u64> {
        static EMPTY: BTreeSet<u64> = BTreeSet::new();
        if self.matches(connection_id, issue_id) { &self.linked_resolved_expanded } else { &EMPTY }
    }

    pub fn toggle_linked_resolved(&mut self, connection_id: &str, issue_id: &str, group: u64) {
        self.enter(connection_id, issue_id);
        if !self.linked_resolved_expanded.remove(&group) {
            self.linked_resolved_expanded.insert(group);
        }
    }
}

pub fn assignee_label(assignee: &TrackerAssignee) -> &str {
    match assignee.name.as_deref() {
        Some(name) if !name.trim().is_empty() => name,
        _ => &assignee.login,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub id: String,
    pub summary: String,
    pub description: Option<String>,
    pub branches: Vec<String>,
    pub jira: bool,
}

impl IssueView {
    pub fn previewed(issue: &TrackerIssuePreview) -> Self {
        Self {
            id: issue.issue_id.clone(),
            summary: issue.summary.clone(),
            description: issue.description_excerpt.clone(),
            branches: Vec::new(),
            jira: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueRow {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(IssuesAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueEntry {
    pub id: String,
    pub hover_key: String,
    pub cursor: bool,
    pub reviewed: Option<bool>,
    pub source: Option<IssueOrigin>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IssuesBody {
    Loading,
    Withheld,
    Unavailable,
    NoIssues,
    Filtered(usize),
    Unconnected,
    Rows(Vec<IssueEntry>),
    Unlinked(Vec<IssueRow>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct IssueTarget {
    pub connection_id: String,
    pub issue_id: String,
}

#[derive(Debug, Default)]
struct Paging {
    gate: LoadGate,
    busy: bool,
    failed: bool,
    cancelled: bool,
}

impl Paging {
    fn blocked(&self) -> bool {
        self.busy || self.failed || self.cancelled
    }

    fn reset(&mut self, busy: bool) -> u64 {
        (self.busy, self.failed, self.cancelled) = (busy, false, false);
        self.gate.begin()
    }

    fn settle(&mut self, generation: u64, cancelled: bool) -> bool {
        let admitted = self.gate.admits(generation);
        if admitted {
            (self.busy, self.failed, self.cancelled) = (false, !cancelled, cancelled);
        }
        admitted
    }
}

#[derive(Debug, Default)]
enum Description {
    #[default]
    Idle,
    Loading,
    Loaded(Box<TrackerIssuePreview>),
}

fn append_new<T, K: Ord>(current: &mut Vec<T>, mut incoming: Vec<T>, key: impl Fn(&T) -> K) {
    let mut known: BTreeSet<K> = current.iter().map(&key).collect();
    incoming.retain(|item| known.insert(key(item)));
    current.append(&mut incoming);
}

#[derive(Debug)]
struct ProviderEntry {
    preview: TrackerIssuePreview,
    number: u64,
    origin: IssueOrigin,
    kind: ProviderKind,
    outdated: bool,
    stored: Option<i64>,
}

#[derive(Debug)]
struct ProviderIssues {
    repository: ProviderRepository,
    entries: Vec<ProviderEntry>,
    next: Option<String>,
}

impl ProviderIssues {
    fn serves(&self, repository: &ProviderRepository) -> bool {
        self.repository.connection_id == repository.connection_id
            && self.repository.remote_id == repository.remote_id
    }
}

#[derive(Debug, Default)]
enum ProviderListing {
    #[default]
    Unloaded,
    Unlinked,
    Linked(ProviderIssues),
}

fn provider_transition_label(transition: ProviderIssueTransition) -> ::texts::Text {
    match transition {
        ProviderIssueTransition::Reopen => copy::COMMON_OPEN,
        ProviderIssueTransition::Close => copy::COMMON_CLOSED,
        ProviderIssueTransition::CloseNotPlanned => copy::ISSUE_TRANSITION_NOT_PLANNED,
    }
}

fn details_complete(issue: &TrackerIssuePreview) -> bool {
    issue.details.as_ref().is_some_and(|details| details.linked_issues.is_some())
}

fn assignee(login: &str) -> TrackerAssignee {
    TrackerAssignee { login: login.to_owned(), name: None, avatar: None }
}

impl ProviderEntry {
    fn new(repository: &ProviderRepository, issue: &ProviderIssue) -> Self {
        let open = issue.state == ProviderRequestState::Open;
        let preview = TrackerIssuePreview {
            connection_id: repository.connection_id.clone(),
            issue_id: format!("{PROVIDER_ISSUE_PREFIX}{}", issue.number),
            summary: issue.title.clone(),
            project: TrackerProject {
                key: repository.full_path.clone(),
                name: repository.full_path.clone(),
                icon: None,
            },
            issue_type: None,
            state: Some(TrackerField {
                name: if open { copy::COMMON_OPEN } else { copy::COMMON_CLOSED }.to_owned(),
                color: None,
            }),
            state_category: if open {
                TrackerStateCategory::Open
            } else {
                TrackerStateCategory::Closed
            },
            priority: None,
            assignees: issue.assignees.iter().map(|login| assignee(login)).collect(),
            labels: issue.labels.clone(),
            more_assignees: issue.more_assignees,
            more_labels: issue.more_labels,
            due_date_millis: None,
            resolved_at_millis: None,
            description_excerpt: issue.description.clone(),
            reporter: Some(assignee(&issue.author)),
            created_at_millis: None,
            updated_at_millis: issue.updated_at_millis,
            linked_issues: Vec::new(),
            subtask_progress: None,
            estimate_minutes: None,
            spent_minutes: None,
            comment_count: issue.comment_count,
            latest_comment: None,
            details: issue.details.clone(),
        };
        Self {
            preview,
            number: issue.number,
            origin: issue.source.into(),
            kind: issue.source,
            outdated: false,
            stored: None,
        }
    }

    fn keep_details(&mut self, earlier: &mut Self) {
        if self.preview.details.is_some() {
            return;
        }
        self.preview.details = earlier.preview.details.take();
        self.stored = earlier.stored;
        self.outdated = earlier.outdated
            || self.preview.updated_at_millis != earlier.preview.updated_at_millis
            || self.preview.comment_count != earlier.preview.comment_count;
    }
}

#[derive(Debug, Clone, Copy)]
enum Slot {
    Tracker(usize),
    Provider(usize),
}

#[derive(Debug, Default)]
pub struct IssuesModel {
    requested: Option<String>,
    marks: BTreeMap<(String, String), i64>,
    marks_generation: u64,
    hide_reviewed: bool,
    order: RefCell<Vec<Slot>>,
    order_fresh: Cell<bool>,
    entries: RefCell<Option<Vec<IssueEntry>>>,
    pub cached_tracker: bool,
    pub cached_provider: bool,
    provider_refresh: bool,
    draft: String,
    state: IssueStateFilter,
    sort: IssueSort,
    source: Option<IssueOrigin>,
    filter: IssueFilter,
    list_filters: Option<ListFilters>,
    branches: Vec<String>,
    provider: ProviderListing,
    provider_paging: Paging,
    provider_failure_reported: bool,
    unavailable: bool,
    provider_seen: BTreeSet<String>,
    tracker_sent: BTreeSet<IssueSource>,
    stale_reported: bool,
    description: Description,
    description_loads: LoadGate,
    provider_detail_loads: LoadGate,
    provider_stored: Option<i64>,
    sign_in: bool,
    failures_reported:
        HashSet<(String, std::result::Result<Discriminant<TrackerIssueListFailure>, String>)>,
    provider_origin: Option<IssueOrigin>,
    cursor: Option<IssueTarget>,
    selected: Option<IssueTarget>,
    transitions: Vec<IssueTransition>,
    transition_choice: usize,
    status_menu: bool,
    tags_card: Option<String>,
    detail_expanded: bool,
    comments: BTreeMap<IssueTarget, String>,
    pub pull_request_url: String,
    pub pull_request_title: String,
    pub write_busy: bool,
    tracker_paging: Paging,
    listing: Option<IssueListing>,
    toggles: IssueDetailToggles,
    trail: Vec<(IssueTarget, Point<Pixels>)>,
    saved_query_suspended: bool,
    pending_scroll_restore: Option<Point<Pixels>>,
    linkify_cache: RefCell<BTreeMap<String, LinkifiedText>>,
}

#[derive(Debug)]
struct LinkifiedText {
    source: String,
    prefixes: Vec<String>,
    provider_path: Option<String>,
    result: SharedString,
}

#[derive(Debug)]
struct ListFilters {
    draft: String,
    source: Option<IssueOrigin>,
    state: IssueStateFilter,
    filter: IssueFilter,
    hide_reviewed: bool,
}

pub fn failure_line(failure: &TrackerIssueListFailure) -> String {
    let label = match failure {
        TrackerIssueListFailure::SignInRequired => copy::ISSUES_FAILURE_SIGN_IN,
        TrackerIssueListFailure::PermissionDenied => copy::ISSUES_FAILURE_PERMISSION,
        TrackerIssueListFailure::Network => copy::ISSUES_FAILURE_NETWORK,
        TrackerIssueListFailure::RateLimited { retry_after_seconds } => {
            return copy::issues_failure_rate_limited(*retry_after_seconds);
        }
        TrackerIssueListFailure::InvalidSetting { reason } => {
            return copy::issues_failure_setting(reason);
        }
        TrackerIssueListFailure::InvalidResponse => copy::ISSUES_FAILURE_INVALID_RESPONSE,
        TrackerIssueListFailure::InvalidResponseField { field_path } => {
            return copy::issues_failure_field(field_path);
        }
        TrackerIssueListFailure::ConnectionUnavailable => copy::ISSUES_FAILURE_CONNECTION,
    };
    label.to_owned()
}

fn connection_label_in<'a>(
    connections: &'a [TrackerConnection],
    connection_id: &str,
) -> Option<&'a str> {
    connections
        .iter()
        .find(|connection| connection.connection_id == connection_id)
        .map(|connection| connection.label.as_str())
}

fn source_failure_line(failure: &SourceFailure, connections: &[TrackerConnection]) -> String {
    let source = match connection_label_in(connections, &failure.connection_id) {
        Some(label) => label,
        None => copy::ISSUES_FAILURE_UNKNOWN_SOURCE.as_str(),
    };
    let reason = match &failure.reason {
        SourceFailureReason::Tracker(reason) => failure_line(reason),
        SourceFailureReason::Read(cause) => copy::issues_failure_read(cause),
    };
    format!("{source}: {reason}")
}

fn joined_lines(lines: impl Iterator<Item = String>) -> Option<String> {
    let lines: BTreeSet<String> = lines.collect();
    (!lines.is_empty())
        .then(|| lines.into_iter().collect::<Vec<_>>().join(symbols::ISSUES_FAILURE_SEPARATOR))
}

pub fn failure_detail(
    failures: &[SourceFailure],
    connections: &[TrackerConnection],
) -> Option<String> {
    joined_lines(failures.iter().map(|failure| source_failure_line(failure, connections)))
}

pub(super) fn lookup_failure_detail(failures: &[TrackerProjectLookupFailure]) -> Option<String> {
    joined_lines(
        failures
            .iter()
            .map(|failure| format!("{}: {}", failure.project_key, failure_line(&failure.reason))),
    )
}

pub fn source_name(source: IssueOrigin) -> ::texts::Text {
    match source {
        IssueOrigin::GitHub => copy::COMMON_GITHUB,
        IssueOrigin::GitLab => copy::COMMON_GITLAB,
        IssueOrigin::Forgejo => copy::COMMON_FORGEJO,
        IssueOrigin::YouTrack => copy::COMMON_YOUTRACK,
        IssueOrigin::Jira => copy::ISSUES_SOURCE_JIRA,
    }
}

fn source_of(listing: &IssueListing, connection_id: &str) -> Option<TrackerSource> {
    listing
        .connections
        .iter()
        .find(|connection| connection.connection_id == connection_id)
        .map(|connection| connection.source)
}

pub fn full_description(issue: &TrackerIssuePreview) -> Option<String> {
    issue.details.as_ref().and_then(|details| details.description.clone())
}

fn is_target(issue: &TrackerIssuePreview, target: &IssueTarget) -> bool {
    issue.connection_id == target.connection_id && issue.issue_id == target.issue_id
}

pub fn is_parent_for_relation(link_type: &str) -> bool {
    link_type.eq_ignore_ascii_case("parent for")
}

pub fn is_subtask_of_relation(link_type: &str) -> bool {
    link_type.eq_ignore_ascii_case("subtask of")
}

pub fn parent_key(issue: &TrackerIssuePreview) -> Option<String> {
    if let Some(link) =
        issue.linked_issues.iter().find(|link| is_subtask_of_relation(&link.link_type))
    {
        return Some(link.issue_id.clone());
    }
    let more_fields = &issue.details.as_ref()?.jira.as_ref()?.more_fields;
    let (_, value) = more_fields.iter().find(|(kind, _)| *kind == JiraFieldKind::Parent)?;
    value.split(symbols::DETAIL_SEPARATOR).next().map(str::to_owned)
}

fn mentions_provider_work_branch(branch: &str, number: &str) -> bool {
    branch
        .strip_prefix(WORK_BRANCH_PREFIX)
        .and_then(|rest| rest.strip_prefix(number))
        .is_some_and(|after| !after.starts_with(|next: char| next.is_ascii_digit()))
}

fn mentioning_branches(branches: &[String], issue_id: &str) -> Vec<String> {
    branches.iter().filter(|branch| mentions_issue(branch, issue_id)).cloned().collect()
}

fn mentions_issue(branch: &str, issue_id: &str) -> bool {
    match issue_id.strip_prefix(PROVIDER_ISSUE_PREFIX) {
        Some(number) => mentions(branch, issue_id) || mentions_provider_work_branch(branch, number),
        None => mentions(branch, issue_id),
    }
}

fn mentions(branch: &str, key: &str) -> bool {
    let branch = branch.to_ascii_uppercase();
    let key = key.to_ascii_uppercase();
    branch.match_indices(&key).any(|(start, found)| {
        let before = branch[..start].chars().next_back();
        let after = branch[start + found.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

impl IssuesModel {
    pub fn close(&mut self) {
        self.tracker_paging.reset(false);
        self.provider_paging.reset(false);
        self.reset_paging_run();
    }

    pub fn draft(&self) -> &str {
        &self.draft
    }

    pub fn set_draft(&mut self, draft: String) {
        self.list_filters = None;
        self.draft = draft;
        self.stale();
        self.unlatch();
    }

    pub fn linked(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| listing.linked)
    }

    pub fn state(&self) -> IssueStateFilter {
        self.state
    }

    pub fn sort(&self) -> IssueSort {
        self.sort
    }

    pub fn source(&self) -> Option<IssueOrigin> {
        self.source
    }

    pub fn multiple_sources(&self) -> bool {
        let mut origins = self.origins().filter_map(|(_, origin)| origin);
        self.source.is_some()
            || origins.next().is_some_and(|first| origins.any(|origin| origin != first))
    }

    fn indexed(&self) -> impl Iterator<Item = (Slot, &TrackerIssuePreview, Option<IssueOrigin>)> {
        let tracker = self.listing.iter().flat_map(|listing| {
            listing.issues.iter().enumerate().map(move |(index, issue)| {
                (
                    Slot::Tracker(index),
                    issue,
                    source_of(listing, &issue.connection_id).map(IssueOrigin::from),
                )
            })
        });
        let provider = self
            .provider_entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| (Slot::Provider(index), &entry.preview, Some(entry.origin)));
        tracker.chain(provider)
    }

    fn origins(&self) -> impl Iterator<Item = (&TrackerIssuePreview, Option<IssueOrigin>)> {
        self.indexed().map(|(_, issue, origin)| (issue, origin))
    }

    fn stale(&self) {
        self.order_fresh.set(false);
        self.entries.take();
    }

    pub fn hide_reviewed(&self) -> bool {
        self.hide_reviewed
    }

    pub fn set_hide_reviewed(&mut self, hide: bool) {
        self.list_filters = None;
        self.hide_reviewed = hide;
        self.stale();
    }

    fn resolve(&self, slot: Slot) -> Option<(&TrackerIssuePreview, Option<IssueOrigin>)> {
        match slot {
            Slot::Tracker(index) => {
                let listing = self.listing.as_ref()?;
                let issue = listing.issues.get(index)?;
                Some((issue, source_of(listing, &issue.connection_id).map(IssueOrigin::from)))
            }
            Slot::Provider(index) => {
                let entry = self.provider_entries().get(index)?;
                Some((&entry.preview, Some(entry.origin)))
            }
        }
    }

    fn order(&self) -> Ref<'_, Vec<Slot>> {
        if !self.order_fresh.get() {
            let mut shown: Vec<_> = self.admitted().collect();
            match self.sort {
                IssueSort::Updated => {
                    shown.sort_by_key(|(_, issue, _)| Reverse(issue.updated_at_millis))
                }
                IssueSort::Title => {
                    shown.sort_by_cached_key(|(_, issue, _)| issue.summary.to_lowercase())
                }
                IssueSort::Id => {
                    shown.sort_by(|left, right| left.1.issue_id.cmp(&right.1.issue_id))
                }
            }
            *self.order.borrow_mut() = shown.into_iter().map(|(slot, ..)| slot).collect();
            self.order_fresh.set(true);
        }
        self.order.borrow()
    }

    pub fn scope(&self) -> IssueScope {
        self.filter.tracker_scope()
    }

    pub fn filter(&self) -> IssueFilter {
        self.filter
    }

    pub fn set_scope(&mut self, filter: IssueFilter) {
        self.list_filters = None;
        self.filter = filter;
        self.listing = None;
        self.stale();
    }

    pub fn set_source(&mut self, source: Option<IssueOrigin>) {
        self.list_filters = None;
        self.source = source;
        self.stale();
        if self.state == IssueStateFilter::Closed && !self.source.is_some_and(IssueOrigin::provider)
        {
            self.state = IssueStateFilter::Open;
            self.provider_refresh = true;
        }
        self.clear_cancelled();
    }

    pub fn offered_states(&self) -> &'static [IssueStateFilter] {
        if self.source.is_some_and(IssueOrigin::provider) {
            &IssueStateFilter::PROVIDER
        } else {
            &IssueStateFilter::TRACKER
        }
    }

    pub fn provider_state(&self) -> ProviderIssueState {
        self.state.provider_state()
    }

    pub fn begin_provider_detail(
        &mut self,
        index: usize,
    ) -> Option<(u64, ProviderRepository, u64)> {
        let issue = *self.visible().get(index)?;
        if details_complete(issue) {
            let entry = self.provider_entry(issue)?;
            if !entry.outdated && entry.stored.is_none() {
                return None;
            }
        }
        let (repository, number) = self.provider_target(index)?;
        Some((self.provider_detail_loads.begin(), repository, number))
    }

    pub fn outdated_provider_detail(&self) -> Option<usize> {
        let index = self.selected_index()?;
        let issue = *self.visible().get(index)?;
        self.provider_entry(issue)?.outdated.then_some(index)
    }

    pub fn apply_provider_detail(&mut self, generation: u64, issue: &ProviderIssue) {
        if !self.provider_detail_loads.admits(generation) {
            return;
        }
        if let Some(repository) = self.provider_repository() {
            self.include_provider_reference(repository, issue);
        }
        self.sign_in = false;
    }

    pub fn apply_stored_detail(&mut self, generation: u64, issue: &ProviderIssue, fetched: i64) {
        if !self.provider_detail_loads.admits(generation) {
            return;
        }
        let ProviderListing::Linked(linked) = &mut self.provider else { return };
        let stored = ProviderEntry::new(&linked.repository, issue);
        let Some(entry) = linked.entries.iter_mut().find(|entry| entry.number == issue.number)
        else {
            return;
        };
        if details_complete(&entry.preview) {
            return;
        }
        entry.preview.details = stored.preview.details;
        entry.stored = Some(fetched);
        self.stale();
    }

    pub fn seed_provider_age(&mut self, fetched: Option<i64>) {
        if self.cached_provider {
            self.provider_stored = fetched;
        }
    }

    pub fn require_sign_in(&mut self, generation: u64) {
        if self.provider_current(generation) {
            self.sign_in = true;
        }
    }

    pub fn require_detail_sign_in(&mut self, generation: u64) {
        if self.provider_detail_loads.admits(generation) {
            self.sign_in = true;
        }
    }

    pub fn stored_notice(&self, now_seconds: i64) -> Option<String> {
        let detail = self
            .selected_index()
            .and_then(|index| self.provider_entry(self.visible().get(index)?))
            .and_then(|entry| entry.stored);
        let age = detail.or(self.provider_stored).map(|fetched| stored_age(fetched, now_seconds));
        let local =
            (self.cached_provider || self.cached_tracker).then(|| copy::ISSUES_CACHED.to_owned());
        stored_notice(self.sign_in, age.or(local))
    }

    pub fn apply_provider_comment_page(&mut self, generation: u64, issue: &ProviderIssue) {
        let complete = match &self.provider {
            ProviderListing::Linked(linked) => linked
                .entries
                .iter()
                .any(|entry| entry.number == issue.number && details_complete(&entry.preview)),
            ProviderListing::Unloaded | ProviderListing::Unlinked => false,
        };
        if !complete {
            self.apply_provider_detail(generation, issue);
        }
    }

    pub fn append_provider_comment(
        &mut self,
        repository: &ProviderRepository,
        number: u64,
        comment: IssueComment,
    ) {
        let ProviderListing::Linked(linked) = &mut self.provider else { return };
        if !linked.serves(repository) {
            return;
        }
        let Some(entry) = linked.entries.iter_mut().find(|entry| entry.number == number) else {
            return;
        };
        if let Some(count) = entry.preview.comment_count.as_mut() {
            *count += 1;
        }
        self.provider_detail_loads.begin();
        if details_complete(&entry.preview)
            && let Some(comments) =
                entry.preview.details.as_mut().and_then(|details| details.comments.as_mut())
        {
            comments.push(comment);
        }
        self.stale();
    }

    pub fn include_provider_reference(
        &mut self,
        repository: ProviderRepository,
        issue: &ProviderIssue,
    ) {
        if !matches!(self.provider, ProviderListing::Linked(_)) {
            self.provider = ProviderListing::Linked(ProviderIssues {
                repository,
                entries: Vec::new(),
                next: None,
            });
        }
        if let ProviderListing::Linked(linked) = &mut self.provider {
            let incoming = ProviderEntry::new(&linked.repository, issue);
            match linked.entries.iter_mut().find(|entry| entry.number == issue.number) {
                Some(entry) => *entry = incoming,
                None => linked.entries.push(incoming),
            }
        }
        self.stale();
    }

    fn unlatch(&mut self) {
        self.tracker_paging.cancelled = false;
        self.provider_paging.cancelled = false;
    }

    fn clear_cancelled(&mut self) {
        self.unlatch();
        self.reset_paging_run();
    }

    fn reset_paging_run(&mut self) {
        self.provider_seen.clear();
        self.stale_reported = false;
        self.failures_reported.clear();
    }

    pub fn unreported(
        &mut self,
        stale: bool,
        failures: Vec<SourceFailure>,
    ) -> (bool, Vec<SourceFailure>) {
        let stale = stale && !std::mem::replace(&mut self.stale_reported, true);
        let fresh = failures
            .into_iter()
            .filter(|failure| {
                let kind = match &failure.reason {
                    SourceFailureReason::Tracker(reason) => Ok(discriminant(reason)),
                    SourceFailureReason::Read(text) => Err(text.clone()),
                };
                self.failures_reported.insert((failure.connection_id.clone(), kind))
            })
            .collect();
        (stale, fresh)
    }

    pub fn set_branches(&mut self, branches: Vec<String>) {
        self.branches = branches;
        self.stale();
    }

    fn provider_shown(&self) -> bool {
        self.provider_origin.is_none_or(|origin| self.source.is_none_or(|wanted| wanted == origin))
    }

    fn wants_provider(&self) -> bool {
        self.filter != IssueFilter::Assigned && self.source.is_none_or(IssueOrigin::provider)
    }

    fn provider_entries(&self) -> &[ProviderEntry] {
        match (&self.provider, self.filter) {
            (ProviderListing::Linked(linked), IssueFilter::Open | IssueFilter::Mentioned) => {
                linked.entries.as_slice()
            }
            _ => &[],
        }
    }

    fn provider_entry(&self, issue: &TrackerIssuePreview) -> Option<&ProviderEntry> {
        self.provider_entries().iter().find(|entry| std::ptr::eq(&entry.preview, issue))
    }

    fn origin_of(&self, issue: &TrackerIssuePreview) -> Option<IssueOrigin> {
        self.provider_entry(issue).map(|entry| entry.origin).or_else(|| {
            let listing = self.listing.as_ref()?;
            source_of(listing, &issue.connection_id).map(IssueOrigin::from)
        })
    }

    pub fn tracker_connection(&self, id: &str) -> Option<&TrackerConnection> {
        self.listing.as_ref()?.connections.iter().find(|c| c.connection_id == id)
    }

    pub fn connection_label(&self, connection_id: &str) -> Option<String> {
        connection_label_in(&self.listing.as_ref()?.connections, connection_id).map(str::to_owned)
    }

    pub fn branches_mentioning(&self, issue_id: &str) -> Vec<String> {
        mentioning_branches(&self.branches, issue_id)
    }

    fn is_mentioned(&self, issue: &TrackerIssuePreview) -> bool {
        self.branches.iter().any(|branch| mentions_issue(branch, &issue.issue_id))
    }

    pub fn provider_transitions(&self, index: usize) -> Option<Vec<IssueTransition>> {
        let issue = *self.visible().get(index)?;
        let kind = self.provider_entry(issue)?.kind;
        Some(
            ProviderIssueTransition::offered(kind)
                .iter()
                .map(|transition| IssueTransition {
                    id: transition.id().to_owned(),
                    name: provider_transition_label(*transition).to_owned(),
                })
                .collect(),
        )
    }

    pub fn provider_target(&self, index: usize) -> Option<(ProviderRepository, u64)> {
        let issue = *self.visible().get(index)?;
        Some((self.provider_repository()?, self.provider_entry(issue)?.number))
    }

    pub fn begin_provider(&mut self) -> Option<(u64, Option<String>)> {
        (self.wants_provider()
            && !self.provider_paging.busy
            && (self.provider_refresh || matches!(self.provider, ProviderListing::Unloaded)))
        .then(|| {
            self.provider_refresh = false;
            self.provider_seen.clear();
            self.start_provider(None)
        })
    }

    pub fn next_provider_page(&mut self) -> Option<(u64, Option<String>)> {
        let ProviderListing::Linked(linked) = &self.provider else {
            return None;
        };
        let cursor = linked.next.clone()?;
        self.provider_can_page().then(|| self.start_provider(Some(cursor)))
    }

    fn tracker_can_page(&self) -> bool {
        self.tracker_shown() && !self.tracker_paging.blocked()
    }

    fn provider_can_page(&self) -> bool {
        self.wants_provider() && self.provider_shown() && !self.provider_paging.blocked()
    }

    fn start_provider(&mut self, cursor: Option<String>) -> (u64, Option<String>) {
        (self.provider_paging.reset(true), cursor)
    }

    pub fn set_provider_origin(&mut self, kind: ProviderKind) {
        self.provider_origin = Some(kind.into());
    }

    pub fn provider_repository(&self) -> Option<ProviderRepository> {
        match &self.provider {
            ProviderListing::Linked(linked) => Some(linked.repository.clone()),
            _ => None,
        }
    }

    pub fn provider_current(&self, generation: u64) -> bool {
        self.provider_paging.gate.admits(generation)
    }

    pub fn mark_unavailable(&mut self) {
        self.unavailable = true;
    }

    pub fn apply_provider_failed(&mut self, generation: u64, cancelled: bool) -> bool {
        let admitted = self.provider_paging.settle(generation, cancelled);
        admitted && !cancelled && !std::mem::replace(&mut self.provider_failure_reported, true)
    }

    pub fn apply_provider(
        &mut self,
        generation: u64,
        outcome: Option<(ProviderRepository, ProviderIssuePage)>,
        appended: bool,
    ) -> bool {
        if !self.provider_paging.gate.admits(generation) {
            return false;
        }
        self.cached_provider = false;
        self.provider_stored = None;
        self.sign_in = false;
        self.provider_paging.busy = false;
        self.provider_failure_reported = false;
        let Some((repository, page)) = outcome else {
            self.provider_detail_loads.begin();
            self.provider = ProviderListing::Unlinked;
            self.stale();
            return false;
        };
        let repeated = page
            .next_cursor
            .as_ref()
            .is_some_and(|cursor| !self.provider_seen.insert(cursor.clone()));
        let next = page.next_cursor.filter(|_| !repeated);
        let mut incoming: Vec<_> =
            page.items.iter().map(|issue| ProviderEntry::new(&repository, issue)).collect();
        let mut entries = Vec::new();
        match std::mem::take(&mut self.provider) {
            ProviderListing::Linked(current) if appended => entries = current.entries,
            ProviderListing::Linked(mut current) if current.serves(&repository) => {
                for entry in &mut incoming {
                    if let Some(earlier) =
                        current.entries.iter_mut().find(|earlier| earlier.number == entry.number)
                    {
                        entry.keep_details(earlier);
                    }
                }
            }
            _ => {
                self.provider_detail_loads.begin();
            }
        }
        append_new(&mut entries, incoming, |entry| entry.preview.issue_id.clone());
        self.provider = ProviderListing::Linked(ProviderIssues { repository, entries, next });
        self.stale();
        repeated
    }

    pub fn set_state(&mut self, state: IssueStateFilter) {
        let crossing =
            (state == IssueStateFilter::Closed) != (self.state == IssueStateFilter::Closed);
        self.provider_refresh |= crossing;
        self.list_filters = None;
        self.state = state;
        self.stale();
        self.clear_cancelled();
    }

    pub fn set_sort(&mut self, sort: IssueSort) {
        self.sort = sort;
        self.stale();
    }

    pub fn tracker_current(&self, generation: u64) -> bool {
        self.tracker_paging.gate.admits(generation)
    }

    pub fn refresh_depth(&self) -> IssueCursor {
        let mut depth = IssueCursor::new();
        if let Some(listing) = &self.listing {
            for issue in &listing.issues {
                let key = (issue.connection_id.clone(), issue.project.key.clone());
                *depth.entry(key).or_default() += 1;
            }
            for (key, offset) in &listing.cursor {
                let target = depth.entry(key.clone()).or_default();
                *target = (*target).max(*offset);
            }
        }
        depth
    }

    pub fn seed_tracker(&mut self, generation: u64, listing: IssueListing) -> bool {
        if !self.tracker_paging.busy || !self.tracker_paging.gate.admits(generation) {
            return false;
        }
        if self.listing.as_ref().is_some_and(|old| {
            old.connections == listing.connections
                && old.linked == listing.linked
                && !old.issues.is_empty()
        }) {
            return false;
        }
        self.listing = Some(listing);
        self.stale();
        self.cached_tracker = true;
        true
    }

    pub fn seed_provider(
        &mut self,
        generation: u64,
        repository: ProviderRepository,
        page: ProviderIssuePage,
        kind: ProviderKind,
    ) {
        if !self.provider_paging.busy || !self.provider_current(generation) {
            return;
        }
        self.set_provider_origin(kind);
        self.apply_provider(generation, Some((repository, page)), false);
        self.provider_seen.clear();
        self.provider_paging.busy = true;
        self.cached_provider = true;
    }

    pub fn begin_marks(&mut self) -> u64 {
        self.marks_generation = self.marks_generation.wrapping_add(1);
        self.marks_generation
    }

    pub fn apply_marks(&mut self, generation: u64, marks: BTreeMap<(String, String), i64>) {
        if self.marks_generation == generation {
            self.marks = marks;
            self.stale();
        }
    }

    pub fn reviewed(&self, issue: &TrackerIssuePreview) -> Option<bool> {
        self.marks
            .get(&(issue.connection_id.clone(), issue.issue_id.clone()))
            .map(|stamp| issue.updated_at_millis.is_none_or(|updated| updated <= *stamp))
    }

    pub fn apply_mark(&mut self, target: IssueTarget, stamp: Option<i64>) {
        self.begin_marks();
        self.stale();
        let key = (target.connection_id, target.issue_id);
        if let Some(value) = stamp {
            self.marks.insert(key, value);
        } else {
            self.marks.remove(&key);
        }
    }

    pub fn begin_refresh(&mut self) -> u64 {
        self.provider_refresh = true;
        self.reset_paging_run();
        self.provider_paging.reset(false);
        self.tracker_paging.reset(true)
    }

    pub fn can_load_more(&self) -> bool {
        let tracker = self.tracker_can_page() && self.shown_cursor().next().is_some();
        let provider = self.provider_more() && self.provider_can_page();
        tracker || provider
    }

    pub fn begin_more(&mut self) -> Option<(u64, IssueCursor)> {
        let cursor: IssueCursor =
            self.shown_cursor().map(|(source, offset)| (source.clone(), *offset)).collect();
        (self.tracker_can_page() && !cursor.is_empty()).then(|| {
            self.tracker_sent = cursor.keys().cloned().collect();
            (self.tracker_paging.reset(true), cursor)
        })
    }

    fn shown_cursor(&self) -> impl Iterator<Item = (&IssueSource, &u32)> {
        let wanted = self.source;
        self.listing.iter().flat_map(move |listing| {
            listing.cursor.iter().filter(move |((connection_id, _), _)| {
                wanted.is_none_or(|origin| {
                    source_of(listing, connection_id).map(IssueOrigin::from) == Some(origin)
                })
            })
        })
    }

    fn provider_more(&self) -> bool {
        matches!(&self.provider, ProviderListing::Linked(linked) if linked.next.is_some())
    }

    pub fn apply_failed(&mut self, generation: u64, cancelled: bool) -> bool {
        self.tracker_paging.settle(generation, cancelled) && !cancelled
    }

    pub fn apply(&mut self, generation: u64, mut incoming: IssueListing, appended: bool) -> bool {
        if !self.tracker_paging.gate.admits(generation) {
            return false;
        }
        self.cached_tracker = incoming.stale;
        self.tracker_paging.busy = false;
        self.stale();
        let sent = std::mem::take(&mut self.tracker_sent);
        if let (true, Some(current)) = (appended, self.listing.as_mut()) {
            append_new(&mut current.issues, incoming.issues, |issue| {
                (issue.connection_id.clone(), issue.issue_id.clone())
            });
            current.cursor.retain(|source, _| !sent.contains(source));
            current.cursor.append(&mut incoming.cursor);
        } else {
            self.listing = Some(incoming);
        }
        true
    }

    pub fn visible(&self) -> Vec<&TrackerIssuePreview> {
        self.tagged().into_iter().map(|(issue, _)| issue).collect()
    }

    pub fn visible_count(&self) -> usize {
        self.order().len()
    }

    fn admitted(&self) -> impl Iterator<Item = (Slot, &TrackerIssuePreview, Option<IssueOrigin>)> {
        let needle = self.draft.trim().to_lowercase();
        self.indexed()
            .filter(|(_, issue, _)| !self.hide_reviewed || self.reviewed(issue) != Some(true))
            .filter(|(_, issue, _)| self.state.admits(issue.state_category))
            .filter(|(_, _, origin)| self.source.is_none_or(|wanted| *origin == Some(wanted)))
            .filter(|(_, issue, _)| {
                self.filter != IssueFilter::Mentioned || self.is_mentioned(issue)
            })
            .filter(move |(_, issue, _)| {
                needle.is_empty() || super::triage::searchable(issue).contains(&needle)
            })
    }

    fn tagged(&self) -> Vec<(&TrackerIssuePreview, Option<IssueOrigin>)> {
        self.order().iter().filter_map(|slot| self.resolve(*slot)).collect()
    }

    fn tracker_shown(&self) -> bool {
        self.source.is_none_or(|source| !source.provider())
    }

    fn provider_pending(&self) -> bool {
        self.wants_provider() && self.provider_paging.busy
    }

    fn unsettled(&self) -> bool {
        let tracker = self.tracker_shown()
            && (self.tracker_paging.failed
                || !self.tracker_paging.cancelled && self.shown_cursor().next().is_some());
        let provider = self.wants_provider()
            && self.provider_shown()
            && (self.provider_paging.failed
                || !self.provider_paging.cancelled && self.provider_more());
        self.provider_pending() || tracker || provider
    }

    fn withheld(&self) -> IssuesBody {
        if self.provider_pending() { IssuesBody::Loading } else { IssuesBody::Withheld }
    }

    fn loaded_total(&self) -> usize {
        let tracker = self.listing.iter().map(|listing| listing.issues.len()).sum::<usize>();
        tracker + self.provider_entries().len()
    }

    fn empty(&self) -> IssuesBody {
        match self.loaded_total() {
            0 => IssuesBody::NoIssues,
            total => IssuesBody::Filtered(total),
        }
    }

    fn unconnected(&self) -> IssuesBody {
        if !self.wants_provider() {
            return IssuesBody::Unconnected;
        }
        match &self.provider {
            ProviderListing::Linked(_) => self.empty(),
            _ if self.provider_paging.failed => IssuesBody::Withheld,
            _ if self.provider_paging.cancelled => self.empty(),
            _ => IssuesBody::Unconnected,
        }
    }

    pub fn presentation(&self) -> (IssuesBody, Vec<&TrackerIssuePreview>) {
        let visible = self.tagged();
        (self.body_for(&visible), visible.into_iter().map(|(issue, _)| issue).collect())
    }

    pub fn body(&self) -> IssuesBody {
        self.body_for(&self.tagged())
    }

    fn body_for(&self, visible: &[(&TrackerIssuePreview, Option<IssueOrigin>)]) -> IssuesBody {
        if self.unavailable && self.loaded_total() == 0 {
            return IssuesBody::Unavailable;
        }
        let first_load = self.listing.is_none() && self.tracker_paging.busy
            || self.provider_pending() && matches!(self.provider, ProviderListing::Unloaded);
        if first_load && visible.is_empty() {
            return IssuesBody::Loading;
        }
        let provider_rows = !self.provider_entries().is_empty();
        match &self.listing {
            None if !provider_rows => return self.withheld(),
            Some(listing) if listing.connections.is_empty() && !provider_rows => {
                return self.unconnected();
            }
            Some(listing) if !listing.linked && !provider_rows => {
                return IssuesBody::Unlinked(
                    listing
                        .connections
                        .iter()
                        .enumerate()
                        .map(|(index, connection)| IssueRow {
                            label: connection.label.clone(),
                            detail: connection.base_url.clone(),
                            actions: vec![(
                                IssuesAction::ChooseProjects(index),
                                copy::PROJECTS_CHOOSE.as_str(),
                            )],
                        })
                        .collect(),
                );
            }
            _ => {}
        }
        if visible.is_empty() {
            return if self.unsettled() { self.withheld() } else { self.empty() };
        }
        IssuesBody::Rows(
            self.entries
                .borrow_mut()
                .get_or_insert_with(|| {
                    visible
                        .iter()
                        .copied()
                        .map(|(issue, source)| IssueEntry {
                            source,
                            id: issue.issue_id.clone(),
                            hover_key: hover_key(&issue.connection_id, &issue.issue_id),
                            reviewed: self.reviewed(issue),
                            cursor: self
                                .cursor
                                .as_ref()
                                .is_some_and(|target| is_target(issue, target)),
                        })
                        .collect()
                })
                .clone(),
        )
    }

    pub fn request(&mut self, key: &str) {
        self.requested = Some(key.to_owned());
        if self.list_filters.is_none() {
            self.list_filters = Some(ListFilters {
                draft: self.draft.clone(),
                source: self.source,
                state: self.state,
                filter: self.filter,
                hide_reviewed: self.hide_reviewed,
            });
        }
        self.filter = IssueFilter::Open;
        self.stale();
    }

    pub fn requested(&self, key: &str) -> bool {
        self.requested.as_deref() == Some(key)
    }

    pub fn clear_request(&mut self) -> Option<String> {
        self.requested.take()
    }

    pub fn reference_index(&mut self, key: &str, connection: Option<&str>) -> Option<usize> {
        let named = |issue: &TrackerIssuePreview| {
            connection.is_none_or(|id| issue.connection_id == id)
                && issue
                    .issue_id
                    .trim_start_matches('#')
                    .eq_ignore_ascii_case(key.trim_start_matches('#'))
        };
        let mut shown = self.visible().iter().position(|issue| named(issue));
        if shown.is_none() && self.origins().any(|(issue, _)| named(issue)) {
            let list_filters = self.list_filters.take();
            self.set_draft(String::new());
            self.set_hide_reviewed(false);
            self.set_source(None);
            self.list_filters = list_filters;
            let category = self
                .origins()
                .find(|(issue, _)| named(issue))
                .map(|(issue, _)| issue.state_category);
            if let Some(category) = category {
                self.state = match category {
                    TrackerStateCategory::Open => IssueStateFilter::Open,
                    TrackerStateCategory::InProgress => IssueStateFilter::InProgress,
                    TrackerStateCategory::Closed => IssueStateFilter::Closed,
                };
                self.stale();
            }
            shown = self.visible().iter().position(|issue| named(issue));
        }
        shown
    }

    pub fn include_reference(&mut self, issue: TrackerIssuePreview) -> bool {
        let Some(listing) = &mut self.listing else { return false };
        if source_of(listing, &issue.connection_id).is_none() {
            return false;
        }
        append_new(&mut listing.issues, vec![issue], |issue| {
            (issue.connection_id.clone(), issue.issue_id.clone())
        });
        self.stale();
        true
    }

    pub fn target(&self, index: usize) -> Option<IssueTarget> {
        self.visible().get(index).map(|issue| IssueTarget {
            connection_id: issue.connection_id.clone(),
            issue_id: issue.issue_id.clone(),
        })
    }

    pub fn start_work(&self, index: usize) -> Option<Result<MutationOperation>> {
        let issue = *self.visible().get(index)?;
        Some(Self::branch_for(issue))
    }

    pub fn branch_for(issue: &TrackerIssuePreview) -> Result<MutationOperation> {
        work_branch_name(&issue.issue_id, &issue.summary).map(|branch_name| {
            MutationOperation::CreateBranch {
                request: BranchCreateRequest {
                    branch_name,
                    start_point: BRANCH_START_POINT.to_owned(),
                },
            }
        })
    }

    pub fn ticket_of(&self, issue: &TrackerIssuePreview, repository: PathBuf) -> IssueTicket {
        let target = IssueTarget {
            connection_id: issue.connection_id.clone(),
            issue_id: issue.issue_id.clone(),
        };
        let from_tracker = self.origins().any(|(listed, origin)| {
            is_target(listed, &target)
                && !matches!(origin, Some(IssueOrigin::YouTrack | IssueOrigin::Jira))
        });
        let (description, describing) = match self.loaded_detail(issue) {
            Some(detail) => (full_description(detail), false),
            None if from_tracker => (issue.description_excerpt.clone(), false),
            None => (None, true),
        };
        IssueTicket {
            repository,
            issue: target,
            summary: issue.summary.clone(),
            description,
            describing,
        }
    }

    pub fn connection_id(&self, index: usize) -> Option<&str> {
        Some(&self.listing.as_ref()?.connections.get(index)?.connection_id)
    }

    pub fn can_follow_cursor(&self) -> bool {
        self.comment().is_empty()
            && self.pull_request_url.is_empty()
            && self.pull_request_title.is_empty()
            && !self.write_busy
    }

    pub fn select(&mut self, index: usize) -> Option<(u64, IssueTarget)> {
        self.trail.clear();
        self.saved_query_suspended = false;
        self.navigate_to(index)
    }

    pub fn navigate_to(&mut self, index: usize) -> Option<(u64, IssueTarget)> {
        self.detail_expanded = false;
        let target = self.target(index);
        self.cursor.clone_from(&target);
        self.entries.take();
        if target == self.selected {
            return if matches!(self.description, Description::Idle) {
                self.describe()
            } else {
                None
            };
        }
        self.selected = target;
        self.clear_transitions();
        self.clear_pull_request();
        self.queue_scroll_restore(Point::default());
        self.describe()
    }

    pub fn push_trail_entry(&mut self, target: IssueTarget, offset: Point<Pixels>) {
        self.trail.push((target, offset));
    }

    pub fn pop_trail(&mut self) -> Option<(IssueTarget, Point<Pixels>)> {
        self.trail.pop()
    }

    pub fn trail_head(&self) -> Option<&IssueTarget> {
        self.trail.last().map(|(target, _)| target)
    }

    pub fn suspend_saved_query(&mut self) {
        self.saved_query_suspended = true;
    }

    pub fn resume_saved_query(&mut self) -> bool {
        std::mem::take(&mut self.saved_query_suspended)
    }

    pub fn saved_query_suspended(&self) -> bool {
        self.saved_query_suspended
    }

    pub fn queue_scroll_restore(&mut self, offset: Point<Pixels>) {
        self.pending_scroll_restore = Some(offset);
    }

    pub fn peek_scroll_restore(&self) -> Option<Point<Pixels>> {
        self.pending_scroll_restore
    }

    pub fn take_scroll_restore(&mut self) -> Option<Point<Pixels>> {
        self.pending_scroll_restore.take()
    }

    fn selected_key(&self) -> (&str, &str) {
        match &self.selected {
            Some(target) => (target.connection_id.as_str(), target.issue_id.as_str()),
            None => ("", ""),
        }
    }

    pub fn comment_order(&self) -> CommentOrder {
        let (connection_id, issue_id) = self.selected_key();
        self.toggles.comment_order(connection_id, issue_id)
    }

    pub fn toggle_comment_order(&mut self) {
        if let Some(target) = self.selected.clone() {
            self.toggles.toggle_comment_order(&target.connection_id, &target.issue_id);
        }
    }

    pub fn comment_expanded(&self) -> &BTreeSet<usize> {
        let (connection_id, issue_id) = self.selected_key();
        self.toggles.comment_expanded(connection_id, issue_id)
    }

    pub fn toggle_comment(&mut self, index: usize) {
        if let Some(target) = self.selected.clone() {
            self.toggles.toggle_comment(&target.connection_id, &target.issue_id, index);
        }
    }

    pub fn subtasks_show_all(&self) -> bool {
        let (connection_id, issue_id) = self.selected_key();
        self.toggles.subtasks_show_all(connection_id, issue_id)
    }

    pub fn toggle_subtasks_all(&mut self) {
        if let Some(target) = self.selected.clone() {
            self.toggles.toggle_subtasks_all(&target.connection_id, &target.issue_id);
        }
    }

    pub fn linked_resolved_expanded(&self) -> &BTreeSet<u64> {
        let (connection_id, issue_id) = self.selected_key();
        self.toggles.linked_resolved_expanded(connection_id, issue_id)
    }

    pub fn toggle_linked_resolved(&mut self, group: u64) {
        if let Some(target) = self.selected.clone() {
            self.toggles.toggle_linked_resolved(&target.connection_id, &target.issue_id, group);
        }
    }

    fn restore_list_filters(&mut self) -> bool {
        let Some(kept) = self.list_filters.take() else { return false };
        let ListFilters { draft, source, state, filter, hide_reviewed } = kept;
        let reload = self.filter != filter || self.state != state;
        self.draft = draft;
        self.source = source;
        self.state = state;
        self.filter = filter;
        self.hide_reviewed = hide_reviewed;
        self.stale();
        reload
    }

    pub fn abandon_reference(&mut self) -> bool {
        self.requested.is_none() && self.selected.is_none() && self.restore_list_filters()
    }

    pub fn linkify(
        &self,
        id: &str,
        text: &str,
        binding: gitvane_core::issue_references::ReferenceBinding,
    ) -> SharedString {
        if let Some(cached) = self.linkify_cache.borrow().get(id)
            && cached.source == text
            && cached.prefixes == binding.prefixes
            && cached.provider_path.as_deref() == binding.provider_path
        {
            return cached.result.clone();
        }
        let result = SharedString::from(super::linkify_issue_references(text, binding));
        self.linkify_cache.borrow_mut().insert(
            id.to_owned(),
            LinkifiedText {
                source: text.to_owned(),
                prefixes: binding.prefixes.to_vec(),
                provider_path: binding.provider_path.map(str::to_owned),
                result: result.clone(),
            },
        );
        result
    }

    pub fn deselect(&mut self) -> bool {
        self.selected = None;
        self.trail.clear();
        self.detail_expanded = false;
        self.status_menu = false;
        self.saved_query_suspended = false;
        self.describe();
        self.restore_list_filters()
    }

    fn describe(&mut self) -> Option<(u64, IssueTarget)> {
        let generation = self.description_loads.begin();
        let target = self.selected.clone().filter(|target| {
            self.origins().any(|(issue, origin)| {
                is_target(issue, target)
                    && (origin == Some(IssueOrigin::YouTrack)
                        || self.detail_expanded && origin == Some(IssueOrigin::Jira))
            })
        });
        self.description = if target.is_some() { Description::Loading } else { Description::Idle };
        target.map(|target| (generation, target))
    }

    pub fn settle_description(
        &mut self,
        generation: u64,
        issue: Option<Box<TrackerIssuePreview>>,
    ) -> bool {
        let admitted = self.description_loads.admits(generation);
        if admitted {
            self.description = issue.map_or(Description::Idle, Description::Loaded);
        }
        admitted
    }

    pub fn detail_issue<'a>(&'a self, issue: &'a TrackerIssuePreview) -> &'a TrackerIssuePreview {
        match self.loaded_detail(issue) {
            Some(detail) => detail,
            None => issue,
        }
    }

    fn loaded_detail(&self, issue: &TrackerIssuePreview) -> Option<&TrackerIssuePreview> {
        match &self.description {
            Description::Loaded(detail)
                if detail.connection_id == issue.connection_id
                    && detail.issue_id == issue.issue_id =>
            {
                Some(detail)
            }
            _ => None,
        }
    }

    pub fn description_loading(&self) -> bool {
        matches!(self.description, Description::Loading)
    }

    pub fn awaits_description(&self, target: &IssueTarget) -> bool {
        self.description_loading() && self.selected.as_ref() == Some(target)
    }

    pub fn detail_expanded(&self) -> bool {
        self.detail_expanded
    }

    pub fn expand_detail(&mut self) -> Option<(u64, IssueTarget)> {
        self.detail_expanded = self.selected.is_some();
        if matches!(self.description, Description::Idle) { self.describe() } else { None }
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        let (connection_id, issue_id) = key.split_once(HOVER_KEY_SEPARATOR)?;
        self.visible()
            .iter()
            .position(|issue| issue.connection_id == connection_id && issue.issue_id == issue_id)
    }

    pub fn position_of(&self, target: &IssueTarget) -> Option<usize> {
        self.visible().iter().position(|issue| is_target(issue, target))
    }

    pub fn cursor_index(&self) -> Option<usize> {
        self.position_of(self.cursor.as_ref()?)
    }

    pub fn move_cursor(&mut self, movement: CardMove) {
        let total = self.visible().len();
        let next = cursor_target(movement, self.cursor_index(), total)
            .and_then(|index| self.target(index));
        if next.is_some() {
            self.cursor = next;
            self.entries.take();
        }
    }

    pub fn selected(&self) -> Option<&IssueTarget> {
        self.selected.as_ref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.position_of(selected)
    }

    pub fn view(&self, index: usize, branches: &[String]) -> Option<IssueView> {
        let issue = *self.visible().get(index)?;
        Some(self.view_for(issue, branches))
    }

    pub fn view_for(&self, issue: &TrackerIssuePreview, branches: &[String]) -> IssueView {
        IssueView {
            description: self.detail_issue(issue).description_excerpt.clone(),
            branches: mentioning_branches(branches, &issue.issue_id),
            jira: self.origin_of(issue) == Some(IssueOrigin::Jira),
            ..IssueView::previewed(issue)
        }
    }

    pub fn transitions(&self) -> &[IssueTransition] {
        &self.transitions
    }

    pub fn set_transitions(&mut self, target: &IssueTarget, transitions: Vec<IssueTransition>) {
        if self.selected.as_ref() == Some(target) {
            self.transitions = transitions;
            self.transition_choice = 0;
        }
    }

    pub fn transition_choice(&self) -> usize {
        self.transition_choice
    }

    pub fn choose_transition(&mut self, index: usize) {
        if index < self.transitions.len() {
            self.transition_choice = index;
        }
    }

    pub fn chosen_transition_id(&self) -> Option<String> {
        self.transitions.get(self.transition_choice).map(|transition| transition.id.clone())
    }

    pub fn comment(&self) -> &str {
        self.selected
            .as_ref()
            .and_then(|target| self.comments.get(target))
            .map_or("", String::as_str)
    }

    pub fn set_comment(&mut self, comment: String) {
        if let Some(target) = &self.selected {
            self.comments.insert(target.clone(), comment);
        }
    }

    pub fn holds_comment_draft(&self) -> bool {
        self.comments.values().any(|comment| !comment.trim().is_empty())
    }

    pub fn discard_comment_drafts(&mut self) {
        self.comments.clear();
    }

    pub fn settle_comment(&mut self, target: &IssueTarget, posted: &str) {
        let Some(added) =
            self.comments.get(target).and_then(|draft| draft.trim_start().strip_prefix(posted))
        else {
            return;
        };
        let added = added.trim_start().to_owned();
        self.comments.insert(target.clone(), added);
    }

    pub fn settle_pull_request(&mut self, target: &IssueTarget) {
        if self.selected.as_ref() == Some(target) {
            self.clear_pull_request();
        }
    }

    pub fn settle_transitions(&mut self, target: &IssueTarget) {
        if self.selected.as_ref() == Some(target) {
            self.clear_transitions();
        }
    }

    pub fn clear_pull_request(&mut self) {
        self.pull_request_url.clear();
        self.pull_request_title.clear();
    }

    pub fn clear_transitions(&mut self) {
        self.transitions.clear();
        self.transition_choice = 0;
        self.status_menu = false;
    }

    pub fn status_menu_open(&self) -> bool {
        self.status_menu
    }

    pub fn set_status_menu(&mut self, open: bool) {
        self.status_menu = open;
    }

    pub fn tags_card(&self) -> Option<&str> {
        self.tags_card.as_deref()
    }

    pub fn toggle_tags(&mut self, index: usize) {
        let key =
            self.visible().get(index).map(|issue| hover_key(&issue.connection_id, &issue.issue_id));
        self.tags_card = key.filter(|key| self.tags_card.as_ref() != Some(key));
    }

    pub fn close_tags(&mut self) -> bool {
        self.tags_card.take().is_some()
    }

    pub fn comment_body(&self) -> Option<String> {
        let body = self.comment().trim();
        (!body.is_empty()).then(|| body.to_owned())
    }

    pub fn pull_request_link(&self) -> Option<(String, String)> {
        let url = self.pull_request_url.trim();
        let title = self.pull_request_title.trim();
        (!url.is_empty() && !title.is_empty()).then(|| (url.to_owned(), title.to_owned()))
    }
}
