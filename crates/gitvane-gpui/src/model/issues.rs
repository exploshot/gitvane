use std::cmp::Reverse;
use std::collections::BTreeSet;

use gitvane_core::issue_intake::{IssueCursor, IssueListing, key_prefix, work_branch_name};
use shared_errors::Result;
use shared_types::{
    BranchCreateRequest, TrackerIssueListFailure, TrackerIssuePreview, TrackerStateCategory,
};
use workspace_runtime::mutations::MutationOperation;

use super::LoadGate;
use crate::copy;

const BRANCH_START_POINT: &str = "HEAD";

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
    Open,
    Close,
    Refresh,
    CycleState,
    CycleSort,
    LoadMore,
    OpenIssue(usize),
    StartWork(usize),
    Link(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueRow {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(IssuesAction, &'static str)>,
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
    open: bool,
    draft: String,
    prefix: String,
    state: IssueStateFilter,
    sort: IssueSort,
    status: LoadStatus,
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

impl IssuesModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
        self.status = LoadStatus::Loading;
    }

    pub fn close(&mut self) {
        self.open = false;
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
                        (IssuesAction::OpenIssue(index), copy::ISSUE_OPEN),
                        (IssuesAction::StartWork(index), copy::ISSUE_START_WORK),
                    ],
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
}
