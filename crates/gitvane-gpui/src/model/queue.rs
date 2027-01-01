use crate::atoms::{BadgeTone, IconName};
use crate::copy;
use gitvane_core::dashboard_pull_requests::{DashboardPullRequestCounts, DashboardPullRequests};
use shared_types::AgentRunId;
use shared_types::pull_request_inbox::PrInboxBucket;
use workspace_runtime::dashboard_actions::RecentAction;

use crate::model::{MultiplanChoice, ReviewTarget, RowBody, RowView, RunRow};

use super::pull_requests::row_view;

#[derive(Clone, Copy)]
pub enum PullRequestSummaryState {
    NotConnected,
    Loading,
    Ready(DashboardPullRequestCounts),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceState<T> {
    Idle,
    Loading,
    Failed,
    Ready(T),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QueueKind {
    PlanNeedsYou,
    AgentAsks,
    AgentNeedsYou,
    RemoteClosed,
    PathMissing,
    ReviewRequested,
    ChecksFailing,
    MergeConflicts,
    AgentFinished,
    BehindRemote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueGroup {
    All,
    Reviews,
    Plans,
    Sync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueTarget {
    Repository(String),
    Reconnect(String),
    Relocate(String),
    Inbox,
    PullRequest(Box<ReviewTarget>),
    Programme(String),
    Agents(AgentRunId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub kind: QueueKind,
    pub text: String,
    pub source: String,
    pub age: Option<String>,
    pub action: String,
    pub target: QueueTarget,
}

impl QueueKind {
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::PlanNeedsYou => copy::QUEUE_LABEL_PLAN,
            Self::AgentAsks => copy::QUEUE_LABEL_AGENT_ASKS,
            Self::AgentNeedsYou => copy::QUEUE_LABEL_AGENT_NEEDS_YOU,
            Self::RemoteClosed => copy::QUEUE_LABEL_REMOTE,
            Self::PathMissing => copy::QUEUE_LABEL_MISSING,
            Self::ReviewRequested => copy::QUEUE_LABEL_REVIEW,
            Self::ChecksFailing => copy::QUEUE_LABEL_CHECKS,
            Self::MergeConflicts => copy::QUEUE_LABEL_CONFLICTS,
            Self::AgentFinished => copy::QUEUE_LABEL_AGENT,
            Self::BehindRemote => copy::QUEUE_LABEL_BEHIND,
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::PlanNeedsYou => IconName::Layers,
            Self::RemoteClosed => IconName::Server,
            Self::PathMissing => IconName::CircleX,
            Self::ReviewRequested | Self::ChecksFailing => IconName::GitPullRequest,
            Self::MergeConflicts => IconName::GitMerge,
            Self::AgentAsks | Self::AgentNeedsYou | Self::AgentFinished => IconName::Bot,
            Self::BehindRemote => IconName::Download,
        }
    }

    pub const fn tone(self) -> BadgeTone {
        match self {
            Self::PlanNeedsYou | Self::AgentAsks | Self::AgentNeedsYou | Self::MergeConflicts => {
                BadgeTone::Warning
            }
            Self::RemoteClosed | Self::PathMissing | Self::ChecksFailing => BadgeTone::Danger,
            Self::ReviewRequested | Self::BehindRemote => BadgeTone::Info,
            Self::AgentFinished => BadgeTone::Success,
        }
    }

    pub const fn group(self) -> QueueGroup {
        match self {
            Self::ReviewRequested | Self::ChecksFailing => QueueGroup::Reviews,
            Self::PlanNeedsYou | Self::AgentAsks | Self::AgentNeedsYou | Self::AgentFinished => {
                QueueGroup::Plans
            }
            Self::RemoteClosed | Self::PathMissing | Self::MergeConflicts | Self::BehindRemote => {
                QueueGroup::Sync
            }
        }
    }
}

impl QueueGroup {
    pub const ORDERED: [Self; 4] = [Self::All, Self::Reviews, Self::Plans, Self::Sync];

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::All => copy::QUEUE_FILTER_ALL,
            Self::Reviews => copy::QUEUE_FILTER_REVIEWS,
            Self::Plans => copy::QUEUE_FILTER_PLANS,
            Self::Sync => copy::QUEUE_FILTER_SYNC,
        }
    }

    pub fn admits(self, kind: QueueKind) -> bool {
        self == Self::All || kind.group() == self
    }
}

fn row_items(row: &RowView) -> Vec<QueueItem> {
    let item = |kind, text: String, age: Option<String>, action: String, target| QueueItem {
        kind,
        text,
        source: row.title.clone(),
        age,
        action,
        target,
    };
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            let age = Some(if matches!(row.body, RowBody::Stale(_)) {
                copy::queue_stale_age(&summary.checked_at)
            } else {
                summary.checked_at.clone()
            });
            let conflicts = summary.conflicts.clone().map(|text| {
                item(
                    QueueKind::MergeConflicts,
                    text,
                    age.clone(),
                    copy::QUEUE_ACTION_REPOSITORY.to_owned(),
                    QueueTarget::Repository(row.path.clone()),
                )
            });
            let behind = summary.behind.map(|count| {
                item(
                    QueueKind::BehindRemote,
                    copy::queue_behind_text(&summary.head, count),
                    age.clone(),
                    copy::QUEUE_ACTION_REPOSITORY.to_owned(),
                    QueueTarget::Repository(row.path.clone()),
                )
            });
            conflicts.into_iter().chain(behind).collect()
        }
        RowBody::Remote { live: false } => vec![item(
            QueueKind::RemoteClosed,
            copy::REMOTE_CLOSED.to_owned(),
            None,
            copy::QUEUE_ACTION_RECONNECT.to_owned(),
            QueueTarget::Reconnect(row.path.clone()),
        )],
        RowBody::Unavailable(message) if row.actions.primary == RecentAction::Relocate => {
            vec![item(
                QueueKind::PathMissing,
                message.clone(),
                None,
                copy::RELOCATE_REPOSITORY.to_owned(),
                QueueTarget::Relocate(row.path.clone()),
            )]
        }
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { live: true } => Vec::new(),
    }
}

pub fn repository_items(rows: &[RowView]) -> Vec<QueueItem> {
    rows.iter().flat_map(row_items).collect()
}

pub fn review_item(count: usize) -> Option<QueueItem> {
    (count > 0).then(|| QueueItem {
        kind: QueueKind::ReviewRequested,
        text: copy::queue_review_text(count),
        source: copy::QUEUE_SOURCE_PULL_REQUESTS.to_owned(),
        age: None,
        action: copy::QUEUE_ACTION_INBOX.to_owned(),
        target: QueueTarget::Inbox,
    })
}

pub fn check_items(loaded: &DashboardPullRequests, now_seconds: i64) -> Vec<QueueItem> {
    let listed: Vec<_> = loaded
        .groups
        .iter()
        .flat_map(|group| &group.rows)
        .map(|row| row_view(row, false, now_seconds))
        .collect();
    loaded
        .groups
        .iter()
        .filter(|group| group.bucket == PrInboxBucket::Authored)
        .flat_map(|group| &group.rows)
        .filter_map(|row| {
            let pull_request = &row.inbox_row.pull_request;
            let failed = pull_request.display.ci_failure_count.filter(|count| *count > 0)?;
            let view = row_view(row, false, now_seconds);
            Some(QueueItem {
                kind: QueueKind::ChecksFailing,
                text: copy::queue_checks_text(&pull_request.title, failed),
                source: view.reference.clone(),
                age: view.updated.clone(),
                action: copy::QUEUE_ACTION_FAILURE.to_owned(),
                target: QueueTarget::PullRequest(Box::new(
                    ReviewTarget::from_row(&view).in_list(&listed),
                )),
            })
        })
        .collect()
}

pub fn has_review_targets(loaded: &DashboardPullRequests) -> bool {
    loaded
        .groups
        .iter()
        .any(|group| group.bucket == PrInboxBucket::ReviewRequested && !group.rows.is_empty())
}

pub fn review_targets(loaded: &DashboardPullRequests, now_seconds: i64) -> Vec<ReviewTarget> {
    loaded
        .groups
        .iter()
        .filter(|group| group.bucket == PrInboxBucket::ReviewRequested)
        .flat_map(|group| &group.rows)
        .map(|row| ReviewTarget::from_row(&row_view(row, false, now_seconds)))
        .collect()
}

pub fn plan_items(state: &SourceState<Vec<MultiplanChoice>>) -> Vec<QueueItem> {
    let SourceState::Ready(choices) = state else {
        return Vec::new();
    };
    choices
        .iter()
        .filter_map(|choice| {
            let needs_you = choice.needs_you.filter(|count| *count > 0)?;
            Some(QueueItem {
                kind: QueueKind::PlanNeedsYou,
                text: copy::queue_plan_text(&choice.title, needs_you),
                source: copy::ACTIVITY_PROGRAMMES.to_owned(),
                age: None,
                action: copy::QUEUE_ACTION_PLAN.to_owned(),
                target: QueueTarget::Programme(choice.id.clone()),
            })
        })
        .collect()
}

pub fn agent_items(state: &SourceState<Vec<RunRow>>) -> Vec<QueueItem> {
    let SourceState::Ready(runs) = state else {
        return Vec::new();
    };
    runs.iter()
        .filter_map(|run| {
            let (kind, text) = if run.waiting_calls > 0 {
                (QueueKind::AgentAsks, copy::queue_agent_asks_text(&run.title, run.waiting_calls))
            } else if run.needs_you {
                let text = copy::agent_run_event(&run.title, run.state_label);
                (QueueKind::AgentNeedsYou, text)
            } else if run.newly_completed {
                (QueueKind::AgentFinished, copy::queue_agent_text(&run.title))
            } else {
                return None;
            };
            Some(QueueItem {
                kind,
                text,
                source: run.repository.clone(),
                age: Some(run.age.clone()),
                action: copy::QUEUE_ACTION_RUNS.to_owned(),
                target: QueueTarget::Agents(run.id),
            })
        })
        .collect()
}
