use shared_errors::Result;
use shared_types::provider::{ProviderIssue, ProviderKind};
use shared_types::{ConnectedIssue, IssueSource, TrackerConnection, TrackerIssuePreview};

use crate::issue_tracker::ValidatedTrackerConnection;

const OPEN_STATE: &str = "open";
const RESOLVED_STATE: &str = "resolved";

pub fn provider(issue: &ProviderIssue) -> ConnectedIssue {
    ConnectedIssue {
        id: issue.id.clone(),
        title: issue.title.clone(),
        state: OPEN_STATE.to_owned(),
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
