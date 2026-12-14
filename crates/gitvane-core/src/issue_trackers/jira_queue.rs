use std::sync::Arc;

use providers::issue_tracker::validate_issue_id;
use providers::jira::JiraClient;
use shared_errors::{Error, Result};
use shared_types::jira_outbox::{
    ASSIGNEE_SELF, JiraEdit, JiraEntry, JiraEntryError, JiraField, JiraQueue, JiraQueueAction,
};
use shared_types::outbox::{OutboxConflictReason as Conflict, OutboxState};
use shared_types::{TrackerConnection, TrackerIssueOutcome, TrackerUnavailableReason};
use store::jira_triage;

use super::{TrackerService, blocking_store, invalid};

const INVALID_EDIT: &str = "invalid pending Jira change";
const FIELD_LIMIT: usize = 8192;
const COMMENT_LIMIT: usize = 262144;
const MAX_QUEUE_ENTRIES: usize = 128;

#[derive(Debug)]
pub struct JiraQueueRun {
    pub queue: JiraQueue,
    pub interrupted: Option<Error>,
}

impl From<JiraQueue> for JiraQueueRun {
    fn from(queue: JiraQueue) -> Self {
        Self { queue, interrupted: None }
    }
}

fn predecessor(left: &JiraEdit, right: &JiraEdit) -> bool {
    left.field != JiraField::Comment && left.field == right.field && left.key == right.key
}

fn position(queue: &JiraQueue, id: u64) -> Result<usize> {
    queue.entries.iter().position(|entry| entry.id == id).ok_or_else(|| invalid(INVALID_EDIT))
}

fn enqueue(queue: &mut JiraQueue, mut edit: JiraEdit) -> Result<()> {
    validate_issue_id(&edit.key)?;
    if queue.entries.len() >= MAX_QUEUE_ENTRIES {
        return Err(Error::JiraQueueFull);
    }
    if edit.base.len() > FIELD_LIMIT
        || (edit.field != JiraField::Assignee && edit.value.trim().is_empty())
        || (edit.field == JiraField::Comment && edit.value.len() > COMMENT_LIMIT)
        || (edit.field != JiraField::Comment
            && (edit.value.len() > FIELD_LIMIT
                || edit.value.trim() != edit.value
                || edit.value.chars().any(char::is_control)))
    {
        return Err(invalid(INVALID_EDIT));
    }
    if let Some(prior) = queue.entries.iter().rev().find(|entry| predecessor(&entry.edit, &edit)) {
        if edit.field == JiraField::Status
            || (edit.field == JiraField::Assignee && prior.edit.value == ASSIGNEE_SELF)
        {
            return Err(Error::JiraQueuePending);
        }
        edit.base.clone_from(&prior.edit.value);
    }
    let id = queue.revision.checked_add(1).ok_or_else(|| invalid(INVALID_EDIT))?;
    queue.entries.push(JiraEntry {
        id,
        edit,
        state: OutboxState::Queued,
        remote: None,
        error: None,
    });
    Ok(())
}

fn discard(queue: &mut JiraQueue, id: u64) -> Result<()> {
    let index = position(queue, id)?;
    let removed = queue.entries.remove(index);
    if let Some(next) =
        queue.entries[index..].iter_mut().find(|next| predecessor(&removed.edit, &next.edit))
    {
        next.edit.base = removed.edit.base;
    }
    Ok(())
}

fn requeue(queue: &mut JiraQueue, id: u64, keep_mine: bool) -> Result<()> {
    let index = position(queue, id)?;
    let entry = &mut queue.entries[index];
    if entry.state == OutboxState::Uncertain && entry.edit.field == JiraField::Comment {
        return Err(Error::JiraCommentUnconfirmed);
    }
    match (entry.state, keep_mine) {
        (OutboxState::Conflict(Conflict::HeadMoved), true) => {
            entry.edit.base = entry.remote.take().ok_or_else(|| invalid(INVALID_EDIT))?;
        }
        (
            OutboxState::Uncertain
            | OutboxState::Conflict(Conflict::Rejected | Conflict::Validation),
            false,
        ) => {}
        _ => return Err(invalid(INVALID_EDIT)),
    }
    entry.state = OutboxState::Queued;
    entry.error = None;
    Ok(())
}

fn resend_unconfirmed(queue: &mut JiraQueue, id: u64) -> Result<()> {
    let index = position(queue, id)?;
    let entry = &mut queue.entries[index];
    if entry.state != OutboxState::Uncertain || entry.edit.field != JiraField::Comment {
        return Err(invalid(INVALID_EDIT));
    }
    entry.state = OutboxState::Queued;
    entry.error = None;
    Ok(())
}

fn failed(entry: &mut JiraEntry, state: OutboxState, reason: JiraEntryError) {
    entry.state = state;
    entry.error = Some(reason);
}

async fn preflight(client: &JiraClient, entry: &mut JiraEntry, publish: bool) -> Result<()> {
    let edit = &entry.edit;
    let issue = match client.issue_preview(&edit.key).await? {
        TrackerIssueOutcome::Found { issue } => issue,
        TrackerIssueOutcome::NotFound { .. }
        | TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::PermissionDenied,
            ..
        } => {
            failed(entry, OutboxState::Conflict(Conflict::Rejected), JiraEntryError::CheckFailed);
            return Ok(());
        }
        TrackerIssueOutcome::Unavailable {
            reason:
                TrackerUnavailableReason::InvalidResponse
                | TrackerUnavailableReason::InvalidResponseField { .. },
            ..
        } => {
            failed(
                entry,
                OutboxState::Conflict(Conflict::Rejected),
                JiraEntryError::PreviewUnavailable,
            );
            return Ok(());
        }
        TrackerIssueOutcome::SignInRequired { .. } => return Err(Error::JiraSignInRequired),
        TrackerIssueOutcome::Unavailable { .. } => return Err(Error::JiraUnavailable),
    };
    if edit.field != JiraField::Comment {
        let wanted = match (edit.field, edit.value.as_str()) {
            (JiraField::Assignee, ASSIGNEE_SELF) => client.myself_account_id().await?,
            _ => edit.value.clone(),
        };
        let current = edit.field.current(&issue);
        if current == wanted {
            entry.state = OutboxState::Sent;
            return Ok(());
        }
        if current != edit.base {
            entry.remote = Some(current);
            failed(entry, OutboxState::Conflict(Conflict::HeadMoved), JiraEntryError::FieldChanged);
            return Ok(());
        }
    }
    if publish {
        entry.state = OutboxState::Sending;
    }
    Ok(())
}

async fn transition_id(client: &JiraClient, edit: &JiraEdit) -> Result<Option<String>> {
    let options = client.transitions(&edit.key).await?;
    let mut matching = options
        .into_iter()
        .filter(|option| option.id == edit.value || option.name.eq_ignore_ascii_case(&edit.value));
    let first = matching.next();
    if matching.next().is_some() {
        return Ok(None);
    }
    Ok(first.map(|option| option.id))
}

async fn send(client: &JiraClient, edit: &JiraEdit, transition: Option<String>) -> Result<()> {
    match edit.field {
        JiraField::Priority => client.set_priority(&edit.key, &edit.value).await,
        JiraField::Assignee => client.set_assignee(&edit.key, &edit.value).await,
        JiraField::Comment => client.comment(&edit.key, &edit.value).await,
        JiraField::Status => {
            client.transition(&edit.key, &transition.ok_or_else(|| invalid(INVALID_EDIT))?).await
        }
    }
}

fn record_failure(entry: &mut JiraEntry, error: Error) {
    match error {
        Error::Authentication { .. }
        | Error::ProviderPermissionDenied { .. }
        | Error::RateLimited { .. }
        | Error::ProviderResponse { status_code: 400..=407 | 409..=451, .. } => {
            failed(entry, OutboxState::Conflict(Conflict::Rejected), JiraEntryError::Rejected)
        }
        Error::Validation { .. } | Error::ProviderResponseField { .. } => {
            failed(entry, OutboxState::Conflict(Conflict::Validation), JiraEntryError::InvalidEdit)
        }
        _ => failed(entry, OutboxState::Uncertain, JiraEntryError::Unconfirmed),
    }
}

impl TrackerService {
    pub(crate) async fn jira_queue(
        &self,
        connection: TrackerConnection,
        action: JiraQueueAction,
    ) -> Result<JiraQueueRun> {
        let id = connection.connection_id.clone();
        let lock = self.store.provider_refresh_lock();
        let _guard = blocking_store(move || lock.acquire(&id)).await?;
        let connection = self.triage_connection(&connection).await?;
        let mut queue = jira_triage::queue(Arc::clone(&self.store), connection.clone()).await?;
        if queue.entries.iter().any(|entry| entry.state == OutboxState::Sending) {
            for entry in &mut queue.entries {
                if entry.state == OutboxState::Sending {
                    failed(entry, OutboxState::Uncertain, JiraEntryError::Interrupted);
                }
            }
            queue =
                jira_triage::save_queue(Arc::clone(&self.store), connection.clone(), queue).await?;
        }
        match action {
            JiraQueueAction::Load => return Ok(queue.into()),
            JiraQueueAction::Enqueue(edit) => enqueue(&mut queue, edit)?,
            JiraQueueAction::Publish(revision) | JiraQueueAction::Automatic(_, revision)
                if revision != queue.revision =>
            {
                return Err(Error::JiraQueueChanged);
            }
            JiraQueueAction::Automatic(enabled, _) => queue.automatic = enabled,
            JiraQueueAction::Discard(id) => discard(&mut queue, id)?,
            JiraQueueAction::Retry(id) => requeue(&mut queue, id, false)?,
            JiraQueueAction::KeepMine(id) => requeue(&mut queue, id, true)?,
            JiraQueueAction::ResendUnconfirmed(id) => resend_unconfirmed(&mut queue, id)?,
            JiraQueueAction::Check | JiraQueueAction::Publish(_) => {
                let publish = queue.automatic || matches!(action, JiraQueueAction::Publish(_));
                return self.process_queue(connection, queue, publish).await;
            }
        }
        jira_triage::save_queue(Arc::clone(&self.store), connection, queue).await.map(Into::into)
    }

    async fn process_queue(
        &self,
        connection: TrackerConnection,
        mut queue: JiraQueue,
        publish: bool,
    ) -> Result<JiraQueueRun> {
        if !queue.entries.iter().any(|entry| entry.state == OutboxState::Queued) {
            return Ok(queue.into());
        }
        let Some(cause) = self.run_queue(&connection, &mut queue, publish).await.err() else {
            return Ok(queue.into());
        };
        match jira_triage::queue(Arc::clone(&self.store), connection).await {
            Ok(stored) => Ok(JiraQueueRun { queue: stored, interrupted: Some(cause) }),
            Err(source) => Ok(JiraQueueRun {
                queue,
                interrupted: Some(Error::JiraQueueReloadFailed {
                    interrupted: Box::new(cause),
                    source: Box::new(source),
                }),
            }),
        }
    }

    async fn run_queue(
        &self,
        connection: &TrackerConnection,
        queue: &mut JiraQueue,
        publish: bool,
    ) -> Result<()> {
        let client = &self.triage_client(connection).await.map_err(|error| match error {
            Error::MissingCredential { .. } => Error::JiraSignInRequired,
            other => other,
        })?;
        let save =
            |queue| jira_triage::save_queue(Arc::clone(&self.store), connection.clone(), queue);
        let mut index = 0;
        while index < queue.entries.len() {
            let (prior, remaining) = queue.entries.split_at_mut(index);
            let entry = &mut remaining[0];
            if entry.state != OutboxState::Queued
                || prior.iter().any(|earlier| predecessor(&earlier.edit, &entry.edit))
            {
                index += 1;
                continue;
            }
            preflight(client, entry, publish).await?;
            let mut transition = None;
            if entry.state == OutboxState::Sending && entry.edit.field == JiraField::Status {
                transition = transition_id(client, &entry.edit).await?;
                if transition.is_none() {
                    failed(
                        entry,
                        OutboxState::Conflict(Conflict::Validation),
                        JiraEntryError::TransitionUnavailable,
                    );
                }
            }
            if entry.state == OutboxState::Queued {
                index += 1;
                continue;
            }
            if entry.state == OutboxState::Sending {
                *queue = save(queue.clone()).await?;
                let entry = &mut queue.entries[index];
                match send(client, &entry.edit, transition).await {
                    Ok(()) => entry.state = OutboxState::Sent,
                    Err(error) => record_failure(entry, error),
                }
            }
            let sent = queue.entries[index].state == OutboxState::Sent;
            if sent {
                queue.entries.remove(index);
            } else {
                index += 1;
            }
            *queue = save(queue.clone()).await?;
            if sent {
                self.invalidate_connection(&connection.connection_id).await?;
            }
        }
        Ok(())
    }
}
