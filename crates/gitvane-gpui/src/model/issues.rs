use std::cmp::Reverse;
use std::collections::BTreeSet;

use gitvane_core::issue_intake::{
    IssueCursor, IssueListing, IssueScope, key_prefix, work_branch_name,
};
use shared_errors::Result;
use shared_types::{
    BranchCreateRequest, JiraTransition, TrackerIssueListFailure, TrackerIssuePreview,
    TrackerSource, TrackerStateCategory,
};
use workspace_runtime::mutations::MutationOperation;

use super::{CardMove, LoadGate, cursor_target};
use crate::copy;

const BRANCH_START_POINT: &str = "HEAD";
const HOVER_KEY_SEPARATOR: char = '\u{1f}';

pub fn hover_key(connection_id: &str, issue_id: &str) -> String {
    format!("{connection_id}{HOVER_KEY_SEPARATOR}{issue_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssueStateFilter {
    #[default]
    All,
    Open,
    InProgress,
    Closed,
}

impl IssueStateFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => copy::ISSUES_FILTER_ALL,
            Self::Open => copy::ISSUES_FILTER_OPEN,
            Self::InProgress => copy::ISSUES_FILTER_IN_PROGRESS,
            Self::Closed => copy::ISSUES_FILTER_CLOSED,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::All => Self::Open,
            Self::Open => Self::InProgress,
            Self::InProgress => Self::Closed,
            Self::Closed => Self::All,
        }
    }

    fn admits(self, category: TrackerStateCategory) -> bool {
        match self {
            Self::All => true,
            Self::Open => category == TrackerStateCategory::Open,
            Self::InProgress => category == TrackerStateCategory::InProgress,
            Self::Closed => category == TrackerStateCategory::Closed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssueSort {
    #[default]
    Updated,
    Title,
    Id,
}

impl IssueSort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => copy::ISSUES_SORT_UPDATED,
            Self::Title => copy::ISSUES_SORT_TITLE,
            Self::Id => copy::ISSUES_SORT_LABEL,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Updated => Self::Title,
            Self::Title => Self::Id,
            Self::Id => Self::Updated,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssuesAction {
    Refresh,
    CycleState,
    CycleSort,
    CycleSource,
    CycleScope,
    LoadMore,
    OpenIssue(usize),
    StartWork(usize),
    Link(usize),
    SelectIssue(usize),
    CloseDetail,
    LoadTransitions,
    ApplyTransition(usize),
    PostComment,
    LinkPullRequest,
}

impl IssuesAction {
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::LoadTransitions
                | Self::ApplyTransition(_)
                | Self::PostComment
                | Self::LinkPullRequest
        )
    }
}

pub type IssueField = (&'static str, String);

#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub id: String,
    pub summary: String,
    pub fields: Vec<IssueField>,
    pub description: Option<String>,
    pub labels: Vec<String>,
    pub linked: Vec<String>,
    pub branches: Vec<String>,
    pub jira: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueRow {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(IssuesAction, &'static str)>,
    pub hover_key: Option<String>,
    pub cursor: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IssuesBody {
    Loading,
    Notice(&'static str),
    Rows(Vec<IssueRow>),
    Unlinked(Vec<IssueRow>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueTarget {
    pub connection_id: String,
    pub issue_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LoadStatus {
    #[default]
    Idle,
    Loading,
    Failed,
}

#[derive(Debug, Default)]
pub struct IssuesModel {
    draft: String,
    prefix: String,
    state: IssueStateFilter,
    sort: IssueSort,
    source: Option<TrackerSource>,
    scope: IssueScope,
    cursor: Option<IssueTarget>,
    selected: Option<IssueTarget>,
    transitions: Vec<JiraTransition>,
    comment: String,
    pull_request_url: String,
    pull_request_title: String,
    status: LoadStatus,
    write_busy: bool,
    loads: LoadGate,
    listing: Option<IssueListing>,
}

fn failure_line(failure: &TrackerIssueListFailure) -> String {
    match failure {
        TrackerIssueListFailure::SignInRequired => copy::ISSUES_FAILURE_SIGN_IN.to_owned(),
        TrackerIssueListFailure::PermissionDenied => copy::ISSUES_FAILURE_PERMISSION.to_owned(),
        TrackerIssueListFailure::Network => copy::ISSUES_FAILURE_NETWORK.to_owned(),
        TrackerIssueListFailure::RateLimited { retry_after_seconds } => {
            copy::issues_failure_rate_limited(*retry_after_seconds)
        }
        TrackerIssueListFailure::InvalidResponse => {
            copy::ISSUES_FAILURE_INVALID_RESPONSE.to_owned()
        }
        TrackerIssueListFailure::InvalidResponseField { field_path } => {
            copy::issues_failure_field(field_path)
        }
        TrackerIssueListFailure::ConnectionUnavailable => {
            copy::ISSUES_FAILURE_CONNECTION.to_owned()
        }
    }
}

pub fn failure_detail(failures: &[TrackerIssueListFailure]) -> Option<String> {
    let lines: BTreeSet<String> = failures.iter().map(failure_line).collect();
    (!lines.is_empty())
        .then(|| lines.into_iter().collect::<Vec<_>>().join(copy::ISSUES_FAILURE_SEPARATOR))
}

fn detail(issue: &TrackerIssuePreview) -> String {
    let state = match &issue.state {
        Some(state) => state.name.as_str(),
        None => copy::ISSUE_NO_STATE,
    };
    let assignee = match issue.assignees.first() {
        Some(assignee) => assignee.login.as_str(),
        None => copy::ISSUE_UNASSIGNED,
    };
    [issue.summary.as_str(), state, assignee].join(copy::ISSUE_DETAIL_SEPARATOR)
}

fn source_of(listing: &IssueListing, connection_id: &str) -> Option<TrackerSource> {
    listing
        .connections
        .iter()
        .find(|connection| connection.connection_id == connection_id)
        .map(|connection| connection.source)
}

fn is_target(issue: &TrackerIssuePreview, target: &IssueTarget) -> bool {
    issue.connection_id == target.connection_id && issue.issue_id == target.issue_id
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

fn fields(issue: &TrackerIssuePreview) -> Vec<IssueField> {
    let assignees = (!issue.assignees.is_empty()).then(|| {
        issue
            .assignees
            .iter()
            .map(|assignee| assignee.login.as_str())
            .collect::<Vec<_>>()
            .join(copy::ISSUE_LIST_SEPARATOR)
    });
    let optional = [
        (copy::ISSUE_FIELD_STATE, issue.state.as_ref().map(|field| field.name.clone())),
        (copy::ISSUE_FIELD_TYPE, issue.issue_type.as_ref().map(|field| field.name.clone())),
        (copy::ISSUE_FIELD_PRIORITY, issue.priority.as_ref().map(|field| field.name.clone())),
        (copy::ISSUE_FIELD_REPORTER, issue.reporter.as_ref().map(|user| user.login.clone())),
        (copy::ISSUE_FIELD_ASSIGNEES, assignees),
    ];
    let mut fields = vec![(copy::ISSUE_FIELD_PROJECT, issue.project.name.clone())];
    fields.extend(optional.into_iter().filter_map(|(label, value)| Some((label, value?))));
    fields
}

impl IssuesModel {
    pub fn close(&mut self) {
        self.status = LoadStatus::Idle;
        self.loads.begin();
    }

    pub fn draft(&self) -> &str {
        &self.draft
    }

    pub fn set_draft(&mut self, draft: String) {
        self.draft = draft;
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn set_prefix(&mut self, prefix: String) {
        self.prefix = prefix;
    }

    pub fn clear_prefix(&mut self) {
        self.prefix.clear();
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

    pub fn source_label(&self) -> &'static str {
        match self.source {
            None => copy::ISSUES_SOURCE_ALL,
            Some(TrackerSource::YouTrack) => copy::ISSUES_SOURCE_YOUTRACK,
            Some(TrackerSource::Jira) => copy::ISSUES_SOURCE_JIRA,
        }
    }

    pub fn scope(&self) -> IssueScope {
        self.scope
    }

    pub fn scope_label(&self) -> &'static str {
        match self.scope {
            IssueScope::Open => copy::ISSUES_SCOPE_OPEN,
            IssueScope::Assigned => copy::ISSUES_SCOPE_ASSIGNED,
        }
    }

    pub fn cycle_scope(&mut self) {
        self.scope = match self.scope {
            IssueScope::Open => IssueScope::Assigned,
            IssueScope::Assigned => IssueScope::Open,
        };
    }

    pub fn cycle_source(&mut self) {
        self.source = match self.source {
            None => Some(TrackerSource::YouTrack),
            Some(TrackerSource::YouTrack) => Some(TrackerSource::Jira),
            Some(TrackerSource::Jira) => None,
        };
    }

    pub fn cycle_state(&mut self) {
        self.state = self.state.next();
    }

    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
    }

    pub fn begin_refresh(&mut self) -> u64 {
        self.status = LoadStatus::Loading;
        self.loads.begin()
    }

    pub fn begin_more(&mut self) -> Option<(u64, IssueCursor)> {
        let cursor = self.listing.as_ref().map(|listing| listing.cursor.clone())?;
        (self.status != LoadStatus::Loading && !cursor.is_empty())
            .then(|| (self.loads.begin(), cursor))
    }

    pub fn has_more(&self) -> bool {
        self.listing.as_ref().is_some_and(|listing| !listing.cursor.is_empty())
    }

    pub fn apply_failed(&mut self, generation: u64) -> bool {
        let admitted = self.loads.admits(generation);
        if admitted {
            self.status = LoadStatus::Failed;
        }
        admitted
    }

    pub fn apply(&mut self, generation: u64, mut incoming: IssueListing, appended: bool) -> bool {
        if !self.loads.admits(generation) {
            return false;
        }
        self.status = LoadStatus::Idle;
        if let (true, Some(current)) = (appended, self.listing.as_mut()) {
            current.issues.append(&mut incoming.issues);
            current.cursor = incoming.cursor;
            current.stale = current.stale || incoming.stale;
            current.failures.append(&mut incoming.failures);
        } else {
            self.listing = Some(incoming);
        }
        true
    }

    pub fn visible(&self) -> Vec<&TrackerIssuePreview> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        let needle = self.draft.trim().to_lowercase();
        let mut shown: Vec<&TrackerIssuePreview> = listing
            .issues
            .iter()
            .filter(|issue| self.state.admits(issue.state_category))
            .filter(|issue| {
                self.source
                    .is_none_or(|wanted| source_of(listing, &issue.connection_id) == Some(wanted))
            })
            .filter(|issue| {
                needle.is_empty()
                    || issue.issue_id.to_lowercase().contains(&needle)
                    || issue.summary.to_lowercase().contains(&needle)
            })
            .collect();
        match self.sort {
            IssueSort::Updated => shown.sort_by_key(|issue| Reverse(issue.updated_at_millis)),
            IssueSort::Title => shown.sort_by_key(|issue| issue.summary.to_lowercase()),
            IssueSort::Id => shown.sort_by(|left, right| left.issue_id.cmp(&right.issue_id)),
        }
        shown
    }

    pub fn body(&self) -> IssuesBody {
        if self.status == LoadStatus::Loading {
            return IssuesBody::Loading;
        }
        let Some(listing) = &self.listing else {
            return IssuesBody::Notice(copy::ISSUES_LOAD_FAILED);
        };
        if listing.connections.is_empty() {
            return IssuesBody::Notice(copy::ISSUES_NO_CONNECTION);
        }
        if !listing.linked {
            return IssuesBody::Unlinked(
                listing
                    .connections
                    .iter()
                    .enumerate()
                    .map(|(index, connection)| IssueRow {
                        label: connection.label.clone(),
                        detail: connection.base_url.clone(),
                        actions: vec![(IssuesAction::Link(index), copy::ISSUE_LINK)],
                        hover_key: None,
                        cursor: false,
                    })
                    .collect(),
            );
        }
        let visible = self.visible();
        if visible.is_empty() {
            return IssuesBody::Notice(copy::ISSUES_NO_RESULTS);
        }
        IssuesBody::Rows(
            visible
                .into_iter()
                .enumerate()
                .map(|(index, issue)| IssueRow {
                    label: issue.issue_id.clone(),
                    detail: detail(issue),
                    actions: vec![
                        (IssuesAction::SelectIssue(index), copy::ISSUE_DETAILS),
                        (IssuesAction::OpenIssue(index), copy::ISSUE_OPEN),
                        (IssuesAction::StartWork(index), copy::ISSUE_START_WORK),
                    ],
                    hover_key: Some(hover_key(&issue.connection_id, &issue.issue_id)),
                    cursor: self.cursor.as_ref().is_some_and(|target| is_target(issue, target)),
                })
                .collect(),
        )
    }

    pub fn target(&self, index: usize) -> Option<IssueTarget> {
        self.visible().get(index).map(|issue| IssueTarget {
            connection_id: issue.connection_id.clone(),
            issue_id: issue.issue_id.clone(),
        })
    }

    pub fn start_work(&self, index: usize) -> Option<Result<MutationOperation>> {
        let issue = *self.visible().get(index)?;
        Some(work_branch_name(&issue.issue_id, &issue.summary).map(|branch_name| {
            MutationOperation::CreateBranch {
                request: BranchCreateRequest {
                    branch_name,
                    start_point: BRANCH_START_POINT.to_owned(),
                },
            }
        }))
    }

    pub fn link_target(&self, index: usize) -> Option<Result<(String, String)>> {
        let connection = self.listing.as_ref()?.connections.get(index)?;
        Some(key_prefix(&self.prefix).map(|prefix| (connection.connection_id.clone(), prefix)))
    }

    pub fn select(&mut self, index: usize) {
        self.selected = self.target(index);
        self.transitions.clear();
        self.comment.clear();
        self.pull_request_url.clear();
        self.pull_request_title.clear();
    }

    pub fn deselect(&mut self) {
        self.selected = None;
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        let (connection_id, issue_id) = key.split_once(HOVER_KEY_SEPARATOR)?;
        self.visible()
            .iter()
            .position(|issue| issue.connection_id == connection_id && issue.issue_id == issue_id)
    }

    pub fn cursor_index(&self) -> Option<usize> {
        let cursor = self.cursor.as_ref()?;
        self.visible().iter().position(|issue| is_target(issue, cursor))
    }

    pub fn move_cursor(&mut self, movement: CardMove) {
        let current = self.cursor_index();
        let visible = self.visible();
        let next = cursor_target(movement, current, visible.len())
            .and_then(|index| visible.get(index))
            .map(|issue| IssueTarget {
                connection_id: issue.connection_id.clone(),
                issue_id: issue.issue_id.clone(),
            });
        if next.is_some() {
            self.cursor = next;
        }
    }

    pub fn write_busy(&self) -> bool {
        self.write_busy
    }

    pub fn set_write_busy(&mut self, busy: bool) {
        self.write_busy = busy;
    }

    pub fn selected(&self) -> Option<&IssueTarget> {
        self.selected.as_ref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.visible().iter().position(|issue| is_target(issue, selected))
    }

    pub fn view(&self, index: usize, branches: &[String]) -> Option<IssueView> {
        let issue = *self.visible().get(index)?;
        let listing = self.listing.as_ref()?;
        Some(IssueView {
            id: issue.issue_id.clone(),
            summary: issue.summary.clone(),
            fields: fields(issue),
            description: issue.description_excerpt.clone(),
            labels: issue.labels.clone(),
            linked: issue
                .linked_issues
                .iter()
                .map(|linked| {
                    [linked.link_type.as_str(), linked.issue_id.as_str(), linked.summary.as_str()]
                        .join(copy::ISSUE_DETAIL_SEPARATOR)
                })
                .collect(),
            branches: branches
                .iter()
                .filter(|branch| mentions(branch, &issue.issue_id))
                .cloned()
                .collect(),
            jira: source_of(listing, &issue.connection_id) == Some(TrackerSource::Jira),
        })
    }

    pub fn transitions(&self) -> &[JiraTransition] {
        &self.transitions
    }

    pub fn set_transitions(&mut self, target: &IssueTarget, transitions: Vec<JiraTransition>) {
        if self.selected.as_ref() == Some(target) {
            self.transitions = transitions;
        }
    }

    pub fn transition_id(&self, index: usize) -> Option<String> {
        self.transitions.get(index).map(|transition| transition.id.clone())
    }

    pub fn comment(&self) -> &str {
        &self.comment
    }

    pub fn set_comment(&mut self, comment: String) {
        self.comment = comment;
    }

    pub fn pull_request_url(&self) -> &str {
        &self.pull_request_url
    }

    pub fn set_pull_request_url(&mut self, url: String) {
        self.pull_request_url = url;
    }

    pub fn pull_request_title(&self) -> &str {
        &self.pull_request_title
    }

    pub fn set_pull_request_title(&mut self, title: String) {
        self.pull_request_title = title;
    }

    pub fn clear_comment(&mut self) {
        self.comment.clear();
    }

    pub fn clear_pull_request(&mut self) {
        self.pull_request_url.clear();
        self.pull_request_title.clear();
    }

    pub fn clear_transitions(&mut self) {
        self.transitions.clear();
    }

    pub fn comment_body(&self) -> Option<String> {
        let body = self.comment.trim();
        (!body.is_empty()).then(|| body.to_owned())
    }

    pub fn pull_request_link(&self) -> Option<(String, String)> {
        let url = self.pull_request_url.trim();
        let title = self.pull_request_title.trim();
        (!url.is_empty() && !title.is_empty()).then(|| (url.to_owned(), title.to_owned()))
    }
}
