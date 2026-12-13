use std::sync::Arc;

use providers::issue_tracker::ValidatedTrackerConnection;
use providers::jira::JiraClient;
use shared_errors::{Error, Result};
use shared_types::{JiraTransition, TrackerConnection, TrackerSource};
use store::jira_triage::{self, Snapshot};

use super::{
    CONNECTION_NOT_CONFIGURED, JIRA_CONNECTION_REQUIRED, TrackerService, blocking_store, invalid,
    previous_connection_at_origin,
};

const ACCOUNT_CHANGING: &str = "Jira account changed during synchronization";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriageAction {
    Load,
    Sync(String),
    Mark { jql: String, key: String, observed_update: Option<i64>, selected: Option<String> },
    Comment { key: String, body: String },
    Priority { key: String, name: String },
    Assign { key: String, account_id: String },
    Transition { key: String, id: String },
}

impl TrackerService {
    async fn triage_connection(&self, connection: &TrackerConnection) -> Result<TrackerConnection> {
        if connection.source != TrackerSource::Jira {
            return Err(invalid(JIRA_CONNECTION_REQUIRED));
        }
        let validated = ValidatedTrackerConnection::new(connection)?;
        previous_connection_at_origin(self, validated.connection())
            .await?
            .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))
    }

    async fn triage_client(&self, connection: &TrackerConnection) -> Result<JiraClient> {
        let credentials = Arc::clone(&self.jira_credentials);
        let validated = ValidatedTrackerConnection::new(connection)?;
        let credential =
            blocking_store(move || credentials.load(&validated)).await?.ok_or_else(|| {
                Error::MissingCredential { host: connection.base_url.clone(), username: None }
            })?;
        (self.jira_preview_factory)(connection, credential)
    }

    pub(crate) async fn triage_transitions(
        &self,
        connection: TrackerConnection,
        key: String,
    ) -> Result<Vec<JiraTransition>> {
        let connection = self.triage_connection(&connection).await?;
        self.triage_client(&connection).await?.transitions(&key).await
    }

    pub(crate) async fn triage(
        &self,
        connection: TrackerConnection,
        action: TriageAction,
    ) -> Result<Vec<Snapshot>> {
        let _connection_lock = match &action {
            TriageAction::Load | TriageAction::Mark { .. } => None,
            _ => {
                let id = connection.connection_id.clone();
                let lock = self.store.provider_refresh_lock();
                Some(blocking_store(move || lock.acquire(&id)).await?)
            }
        };
        let connection = self.triage_connection(&connection).await?;
        let store = Arc::clone(&self.store);
        match action {
            TriageAction::Load => return jira_triage::load(store, connection).await,
            TriageAction::Mark { jql, key, observed_update, selected } => {
                jira_triage::mark(store, connection, jql, key, observed_update, selected).await?;
                return Ok(Vec::new());
            }
            TriageAction::Sync(jql) => {
                let id = connection.connection_id.clone();
                let db = Arc::clone(&store);
                let version = blocking_store(move || store::tracker_preview_version(&db, &id))
                    .await?
                    .ok_or_else(|| invalid(ACCOUNT_CHANGING))?;
                let previous = jira_triage::load(Arc::clone(&store), connection.clone())
                    .await?
                    .into_iter()
                    .find(|snapshot| snapshot.jql == jql);
                let client = self.triage_client(&connection).await?;
                let cached = previous.as_ref().map_or(&[][..], |view| view.issues.as_slice());
                let issues = client.triage_sync(&jql, cached).await?;
                return Ok(vec![jira_triage::sync(store, connection, jql, issues, version).await?]);
            }
            TriageAction::Comment { key, body } => {
                self.triage_client(&connection).await?.comment(&key, &body).await?;
            }
            TriageAction::Priority { key, name } => {
                self.triage_client(&connection).await?.set_priority(&key, &name).await?;
            }
            TriageAction::Assign { key, account_id } => {
                self.triage_client(&connection).await?.set_assignee(&key, &account_id).await?;
            }
            TriageAction::Transition { key, id } => {
                self.triage_client(&connection).await?.transition(&key, &id).await?;
            }
        }
        self.invalidate_connection(&connection.connection_id).await?;
        Ok(Vec::new())
    }
}
