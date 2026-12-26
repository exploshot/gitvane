use std::collections::HashSet;

use providers::contract::time::Clock;
use shared_errors::Error;
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState,
    ReplayReport,
};
use store::{PULL_REQUEST_TABLE, PullRequestRecord, PullRequestState, RecordId};

use crate::review_drafts::ReviewProviderFuture;

pub enum SendOutcome {
    Confirmed,
    Unconfirmed,
    Rejected,
    Invalid,
    HeadChanged,
}

pub enum DeliveryPresence {
    Delivered,
    NotDelivered,
    Undetermined,
}

pub enum AnchorFate {
    Resolvable,
    Unresolvable,
}

pub trait OutboxProvider {
    fn send<'a>(&'a self, entry: &'a OutboxEntry) -> ReviewProviderFuture<'a, SendOutcome>;

    fn delivery<'a>(&'a self, entry: &'a OutboxEntry)
    -> ReviewProviderFuture<'a, DeliveryPresence>;

    fn anchor<'a>(
        &'a self,
        entry: &'a OutboxEntry,
        current_head: &'a str,
    ) -> ReviewProviderFuture<'a, AnchorFate>;
}

const PULL_REQUEST_ABSENT: &str = "outbox replay found no synced pull request";

fn conflict_reason(
    entry: &OutboxEntry,
    record: &PullRequestRecord,
) -> Option<OutboxConflictReason> {
    if !entry.operation.is_approval() {
        return None;
    }
    if matches!(record.state, PullRequestState::Merged | PullRequestState::Closed) {
        return Some(OutboxConflictReason::Closed);
    }
    None
}

async fn move_entry(
    store: &store::SqlStore,
    clock: &dyn Clock,
    entry: &OutboxEntry,
    next: OutboxState,
) -> Result<(), Error> {
    store
        .transition_outbox(
            entry.pull_request_id.clone(),
            entry.idempotency_key.clone(),
            entry.state,
            next,
            clock.unix_seconds()?,
        )
        .await?;
    Ok(())
}

async fn advance(
    store: &store::SqlStore,
    clock: &dyn Clock,
    entry: &OutboxEntry,
    next: OutboxState,
) -> Result<(), Error> {
    if matches!(entry.operation, OutboxOperation::ReviewDraft { .. }) {
        return Ok(());
    }
    move_entry(store, clock, entry, next).await
}

fn at(entry: &OutboxEntry, state: OutboxState) -> OutboxEntry {
    OutboxEntry { state, ..entry.clone() }
}

fn hold_thread(held_threads: &mut HashSet<String>, entry: &OutboxEntry) {
    if let Some(thread) = entry.operation.thread_id() {
        held_threads.insert(thread.to_owned());
    }
}
async fn require_pull_request(
    store: &store::SqlStore,
    pull_request_id: &str,
) -> Result<store::PullRequestRecord, Error> {
    store.find_pull_request(RecordId::parse(pull_request_id)?).await?.ok_or_else(|| {
        Error::RecordNotFound {
            table: PULL_REQUEST_TABLE,
            detail: format!("{PULL_REQUEST_ABSENT}: {pull_request_id}"),
        }
    })
}
pub async fn resolve_outbox_anchor(
    store: &store::SqlStore,
    pull_request_id: &str,
    idempotency_key: &str,
    resolution: OutboxAnchorResolution,
) -> Result<OutboxEntry, Error> {
    let record = require_pull_request(store, pull_request_id).await?;
    store
        .resolve_outbox_anchor(
            pull_request_id.to_owned(),
            idempotency_key.to_owned(),
            resolution,
            record.head_oid.as_str().to_owned(),
        )
        .await
}
pub enum ReviewDelivery {
    Sent,
    Returned(Box<OutboxEntry>),
    Waiting,
}

pub struct DeliveredReview {
    pub delivery: ReviewDelivery,
    pub failure: Option<Error>,
}

pub async fn deliver_review(
    store: &store::SqlStore,
    provider: &impl OutboxProvider,
    clock: &dyn Clock,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<DeliveredReview, Error> {
    let failure = replay_outbox(store, provider, clock, pull_request_id).await.err();
    let delivery = match find_entry(store, pull_request_id, idempotency_key).await? {
        None => ReviewDelivery::Sent,
        Some(entry) => match entry.state {
            OutboxState::Conflict(_) => {
                discard(store, clock, &entry).await?;
                ReviewDelivery::Returned(Box::new(entry))
            }
            _ => ReviewDelivery::Waiting,
        },
    };
    Ok(DeliveredReview { delivery, failure })
}

pub async fn withdraw_review(
    store: &store::SqlStore,
    clock: &dyn Clock,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<Option<OutboxEntry>, Error> {
    let entry = find_entry(store, pull_request_id, idempotency_key).await?;
    if let Some(entry) = &entry {
        discard(store, clock, entry).await?;
    }
    Ok(entry)
}

async fn find_entry(
    store: &store::SqlStore,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<Option<OutboxEntry>, Error> {
    let entries = store.list_outbox(pull_request_id.to_owned()).await?;
    Ok(entries.into_iter().find(|entry| entry.idempotency_key == idempotency_key))
}

async fn discard(
    store: &store::SqlStore,
    clock: &dyn Clock,
    entry: &OutboxEntry,
) -> Result<(), Error> {
    move_entry(store, clock, entry, OutboxState::Conflict(OutboxConflictReason::Discarded)).await
}

pub async fn replay_outbox(
    store: &store::SqlStore,
    provider: &impl OutboxProvider,
    clock: &dyn Clock,
    pull_request_id: &str,
) -> Result<ReplayReport, Error> {
    let record = require_pull_request(store, pull_request_id).await?;
    let entries = store.list_outbox(pull_request_id.to_owned()).await?;
    let mut report = ReplayReport::default();
    let mut held_threads: HashSet<String> = HashSet::new();
    for entry in entries {
        let mut entry = entry;
        if entry.operation.is_scheduled_merge()
            && matches!(
                entry.state,
                OutboxState::Queued | OutboxState::Sending | OutboxState::Uncertain
            )
        {
            let reason = OutboxConflictReason::Validation;
            move_entry(store, clock, &entry, OutboxState::Conflict(reason)).await?;
            report.conflicts.push((entry.idempotency_key, reason));
            continue;
        }
        if let Some(thread) = entry.operation.thread_id() {
            if held_threads.contains(thread) {
                continue;
            }
            if matches!(entry.state, OutboxState::Conflict(_)) {
                held_threads.insert(thread.to_owned());
                continue;
            }
        }
        let is_draft = matches!(entry.operation, OutboxOperation::ReviewDraft { .. });
        if is_draft && matches!(entry.state, OutboxState::Queued | OutboxState::Sending) {
            continue;
        }
        if entry.state == OutboxState::Sending {
            move_entry(store, clock, &entry, OutboxState::Uncertain).await?;
            entry = at(&entry, OutboxState::Uncertain);
        }
        if entry.state == OutboxState::Uncertain {
            match provider.delivery(&entry).await? {
                DeliveryPresence::Delivered => {
                    advance(store, clock, &entry, OutboxState::Sent).await?;
                    report.sent.push(entry.idempotency_key);
                    continue;
                }
                DeliveryPresence::NotDelivered => {
                    advance(store, clock, &entry, OutboxState::Queued).await?;
                    entry = at(&entry, OutboxState::Queued);
                }
                DeliveryPresence::Undetermined => {
                    if is_draft {
                        continue;
                    }
                    report.uncertain.push(entry.idempotency_key);
                    break;
                }
            }
        }
        if is_draft || entry.state != OutboxState::Queued {
            continue;
        }
        let mut reason = conflict_reason(&entry, &record);
        let head_moved = entry.expected_head != record.head_oid.as_str();
        if reason.is_none() && head_moved && entry.operation.is_anchored() {
            let fate = provider.anchor(&entry, record.head_oid.as_str()).await?;
            if matches!(fate, AnchorFate::Unresolvable) {
                reason = Some(OutboxConflictReason::OutdatedAnchor);
            }
        }
        if let Some(reason) = reason {
            move_entry(store, clock, &entry, OutboxState::Conflict(reason)).await?;
            hold_thread(&mut held_threads, &entry);
            report.conflicts.push((entry.idempotency_key, reason));
            continue;
        }
        advance(store, clock, &entry, OutboxState::Sending).await?;
        let sending = at(&entry, OutboxState::Sending);
        match provider.send(&sending).await {
            Ok(SendOutcome::Confirmed) => {
                advance(store, clock, &sending, OutboxState::Sent).await?;
                report.sent.push(entry.idempotency_key);
            }
            Ok(SendOutcome::Rejected) => {
                let reason = OutboxConflictReason::Rejected;
                advance(store, clock, &sending, OutboxState::Conflict(reason)).await?;
                hold_thread(&mut held_threads, &entry);
                report.conflicts.push((entry.idempotency_key, reason));
            }
            Ok(SendOutcome::HeadChanged) => {
                let reason = OutboxConflictReason::ForcePushed;
                advance(store, clock, &sending, OutboxState::Conflict(reason)).await?;
                hold_thread(&mut held_threads, &entry);
                report.conflicts.push((entry.idempotency_key, reason));
            }
            Ok(SendOutcome::Invalid) => {
                let reason = OutboxConflictReason::Validation;
                advance(store, clock, &sending, OutboxState::Conflict(reason)).await?;
                hold_thread(&mut held_threads, &entry);
                report.conflicts.push((entry.idempotency_key, reason));
            }
            Ok(SendOutcome::Unconfirmed) => {
                advance(store, clock, &sending, OutboxState::Uncertain).await?;
                report.uncertain.push(entry.idempotency_key);
                break;
            }
            Err(failure) => {
                advance(store, clock, &sending, OutboxState::Uncertain).await?;
                return Err(failure);
            }
        }
    }
    Ok(report)
}
