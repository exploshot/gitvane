use shared_errors::Result;
use shared_types::provider::{ProviderIssue, ProviderKind, ProviderRequestState};
use shared_types::{ConnectedIssue, IssueSource, TrackerConnection, TrackerIssuePreview};

use crate::issue_tracker::ValidatedTrackerConnection;

const OPEN_STATE: &str = "open";
const CLOSED_STATE: &str = "closed";
const MERGED_STATE: &str = "merged";
const LOCKED_STATE: &str = "locked";
const RESOLVED_STATE: &str = "resolved";

pub fn provider(issue: &ProviderIssue) -> ConnectedIssue {
    ConnectedIssue {
        id: issue.id.clone(),
        title: issue.title.clone(),
        state: match issue.state {
            ProviderRequestState::Open => OPEN_STATE,
            ProviderRequestState::Closed => CLOSED_STATE,
            ProviderRequestState::Merged => MERGED_STATE,
            ProviderRequestState::Locked => LOCKED_STATE,
        }
        .to_owned(),
        assignee: issue.assignee.clone(),
        labels: issue.labels.clone(),
        url: issue.web_url.clone(),
        source: match issue.source {
            ProviderKind::GitHub => IssueSource::GitHub,
            ProviderKind::GitLab => IssueSource::GitLab,
        },
    }
}

pub fn youtrack(
    connection: &TrackerConnection,
    issue: &TrackerIssuePreview,
) -> Result<ConnectedIssue> {
    Ok(ConnectedIssue {
        id: issue.issue_id.clone(),
        title: issue.summary.clone(),
        state: match &issue.state {
            Some(state) => state.name.clone(),
            None if issue.resolved_at_millis.is_some() => RESOLVED_STATE.to_owned(),
            None => OPEN_STATE.to_owned(),
        },
        assignee: issue.assignees.first().map(|assignee| assignee.login.clone()),
        labels: issue.labels.clone(),
        url: ValidatedTrackerConnection::new(connection)?.issue_url(&issue.issue_id)?,
        source: IssueSource::YouTrack,
    })
}
