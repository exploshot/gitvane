use std::sync::Arc;

use providers::issue_tracker::ValidatedTrackerConnection;
use providers::jira::JiraClient;
use shared_errors::{Error, Result};
use shared_types::{IssueTransition, TrackerConnection, TrackerSource};
use store::jira_triage::{self, DEFAULT_ISSUE_LIMIT, IssueWindow, Snapshot};

use super::{
    CONNECTION_NOT_CONFIGURED, JIRA_CONNECTION_REQUIRED, TrackerService, blocking_store, invalid,
    previous_connection_at_origin, require_connection_impl,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriageAction {
    Load,
    Sync(String),
    SetLimit { jql: String, limit: usize },
    Mark { jql: String, key: String, observed_update: Option<i64>, selected: Option<String> },
}

impl TrackerService {
    pub(super) async fn triage_connection(
        &self,
        connection: &TrackerConnection,
    ) -> Result<TrackerConnection> {
        if connection.source != TrackerSource::Jira {
            return Err(invalid(JIRA_CONNECTION_REQUIRED));
        }
        let validated = ValidatedTrackerConnection::new(connection)?;
        previous_connection_at_origin(self, validated.connection())
            .await?
            .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))
    }

    pub(super) async fn triage_client(&self, connection: &TrackerConnection) -> Result<JiraClient> {
        let credentials = Arc::clone(&self.jira_credentials);
        let validated = ValidatedTrackerConnection::new(connection)?;
        let credential =
            blocking_store(move || credentials.load(&validated)).await?.ok_or_else(|| {
                Error::MissingCredential { host: connection.base_url.clone(), username: None }
            })?;
        (self.jira_preview_factory)(connection, credential)?.trusting(self.trust_roots()?)
    }

    pub(crate) async fn jira_attachment(
        &self,
        connection: TrackerConnection,
        id: String,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let connection = self.triage_connection(&connection).await?;
        self.triage_client(&connection).await?.attachment_content(&id, limit).await
    }

    pub(crate) async fn issue_transitions(
        &self,
        connection: TrackerConnection,
        key: String,
    ) -> Result<Vec<IssueTransition>> {
        match connection.source {
            TrackerSource::Jira => {
                let connection = self.triage_connection(&connection).await?;
                self.triage_client(&connection).await?.transitions(&key).await
            }
            TrackerSource::YouTrack => Ok(self
                .youtrack_client(&connection)?
                .state_options(&key)
                .await?
                .into_iter()
                .map(|(transition, _)| transition)
                .collect()),
        }
    }

    pub(crate) async fn issue_transition(
        &self,
        connection: TrackerConnection,
        key: String,
        transition_id: String,
    ) -> Result<()> {
        match connection.source {
            TrackerSource::Jira => {
                let connection = self.triage_connection(&connection).await?;
                self.triage_client(&connection).await?.transition(&key, &transition_id).await
            }
            TrackerSource::YouTrack => {
                self.youtrack_client(&connection)?.transition_issue(&key, &transition_id).await
            }
        }
    }

    pub(crate) async fn attachment_image(
        &self,
        connection_id: &str,
        issue_id: &str,
        name: &str,
    ) -> Result<Vec<u8>> {
        let connection = require_connection_impl(self, connection_id).await?;
        self.youtrack_client(&connection)?.attachment_image(issue_id, name).await
    }

    fn youtrack_client(
        &self,
        connection: &TrackerConnection,
    ) -> Result<providers::issue_tracker::TrackerClient> {
        self.client(connection)?.ok_or_else(|| Error::MissingCredential {
            host: connection.base_url.clone(),
            username: None,
        })
    }

    pub(crate) async fn triage(
        &self,
        connection: TrackerConnection,
        action: TriageAction,
    ) -> Result<Vec<Snapshot>> {
        let connection = self.triage_connection(&connection).await?;
        let store = Arc::clone(&self.store);
        let requested = match &action {
            TriageAction::SetLimit { limit, .. } if IssueWindow::valid_limit(*limit) => {
                Some(*limit)
            }
            TriageAction::SetLimit { .. } => return Err(Error::JiraIssueLimitInvalid),
            _ => None,
        };
        match action {
            TriageAction::Load => jira_triage::load(store, connection).await,
            TriageAction::Mark { jql, key, observed_update, selected } => {
                jira_triage::mark(store, connection, jql, key, observed_update, selected).await?;
                Ok(Vec::new())
            }
            TriageAction::Sync(jql) | TriageAction::SetLimit { jql, .. } => {
                let version_for_sync = || {
                    let id = connection.connection_id.clone();
                    let db = Arc::clone(&store);
                    blocking_store(move || store::tracker_preview_version(&db, &id))
                };
                let version = version_for_sync().await?.ok_or(Error::JiraAccountChanged)?;
                let lock = self.store.provider_refresh_lock();
                let scope = format!("jira-sync:{}", connection.connection_id);
                let _sync = blocking_store(move || lock.acquire(&scope)).await?;
                let previous = jira_triage::load(Arc::clone(&store), connection.clone())
                    .await?
                    .into_iter()
                    .find(|snapshot| snapshot.jql == jql);
                let client = self.triage_client(&connection).await?;
                if version_for_sync().await? != Some(version) {
                    return Err(Error::JiraAccountChanged);
                }
                let cached = match &previous {
                    Some(view) => view.issues.as_slice(),
                    None => &[],
                };
                let limit = match (requested, &previous) {
                    (Some(limit), _) => limit,
                    (None, Some(view)) => view.window.limit,
                    (None, None) => DEFAULT_ISSUE_LIMIT,
                };
                let (issues, has_more) = client.triage_window(&jql, cached, limit).await?;
                Ok(vec![
                    jira_triage::sync_window(
                        store,
                        connection,
                        jql,
                        issues,
                        version,
                        IssueWindow { limit, has_more },
                    )
                    .await?,
                ])
            }
        }
    }
}
