use shared_errors::{Error, Result};
use shared_types::outbox::{OutboxEnqueue, OutboxEntry, OutboxOperation, OutboxState};

use crate::SqlStore;
use crate::engine::{
    OUTBOX_OPERATIONS, OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, RecordKey, RecordVersion, Snapshot,
    WriteSet,
};
use crate::sql::{RecordId, store::list_review_drafts_for_pull_request};

pub const OUTBOX_TABLE: &str = "outbox_operations";
pub const OUTBOX_PER_PULL_REQUEST_LIMIT: usize = 1_000;
const EMPTY_FIELD: &str = "outbox pull request id, idempotency key and expected head must be set";
const LEGACY_KIND_ENQUEUE: &str = "review drafts enter the outbox through the draft store";
const LIMIT_REACHED: &str = "outbox holds too many operations for this pull request";
const UNKNOWN_OPERATION: &str = "no outbox operation carries this idempotency key";
const STATE_MISMATCH: &str = "outbox operation is not in the expected state";

fn pull_request_prefix(pull_request_id: &str) -> RecordKey {
    RecordKey::new().text(pull_request_id)
}

fn operation_key(pull_request_id: &str, sequence: u64) -> RecordKey {
    pull_request_prefix(pull_request_id).u64(sequence)
}

fn sequence_key(pull_request_id: &str, idempotency_key: &str) -> RecordKey {
    pull_request_prefix(pull_request_id).text(idempotency_key)
}

fn require_set(fields: &[&str]) -> Result<()> {
    if fields.iter().any(|field| field.is_empty()) {
        return Err(Error::Validation { reason: EMPTY_FIELD.to_owned() });
    }
    Ok(())
}

fn stored_entries(snapshot: &Snapshot, pull_request_id: &str) -> Result<Vec<OutboxEntry>> {
    Ok(snapshot
        .scan_prefix(&OUTBOX_OPERATIONS, &pull_request_prefix(pull_request_id))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

fn legacy_entries(snapshot: &Snapshot, pull_request_id: &str) -> Result<Vec<OutboxEntry>> {
    let mut drafts =
        list_review_drafts_for_pull_request(snapshot, &RecordId::parse(pull_request_id)?)?;
    drafts.reverse();
    Ok(drafts
        .into_iter()
        .map(|draft| OutboxEntry {
            pull_request_id: pull_request_id.to_owned(),
            idempotency_key: draft.id.as_str().to_owned(),
            expected_head: draft.head_oid.as_str().to_owned(),
            operation: OutboxOperation::ReviewDraft {
                review_draft_id: draft.id.as_str().to_owned(),
            },
            state: draft.state,
            enqueued_at: draft.updated_at,
        })
        .collect())
}

impl SqlStore {
    pub async fn enqueue_outbox(
        &self,
        pull_request_id: String,
        enqueue: OutboxEnqueue,
        enqueued_at: i64,
    ) -> Result<OutboxEntry> {
        require_set(&[&pull_request_id, &enqueue.idempotency_key, &enqueue.expected_head])?;
        if matches!(enqueue.operation, OutboxOperation::ReviewDraft { .. }) {
            return Err(Error::Validation { reason: LEGACY_KIND_ENQUEUE.to_owned() });
        }
        self.durable().commit_optimistic(|snapshot| {
            let index_key = sequence_key(&pull_request_id, &enqueue.idempotency_key);
            if snapshot.get(&OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, &index_key)?.is_some() {
                return Err(Error::OutboxDuplicateIdempotencyKey {
                    idempotency_key: enqueue.idempotency_key.clone(),
                });
            }
            let queued = stored_entries(snapshot, &pull_request_id)?.len();
            if queued >= OUTBOX_PER_PULL_REQUEST_LIMIT {
                return Err(Error::Validation { reason: LIMIT_REACHED.to_owned() });
            }
            let sequence = queued as u64;
            let entry = OutboxEntry {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: enqueue.idempotency_key.clone(),
                expected_head: enqueue.expected_head.clone(),
                operation: enqueue.operation.clone(),
                state: OutboxState::Queued,
                enqueued_at,
            };
            let mut writes = WriteSet::new();
            writes.put_if(
                &OUTBOX_OPERATIONS,
                &operation_key(&pull_request_id, sequence),
                RecordVersion::ABSENT,
                &entry,
            )?;
            writes.put_if(
                &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                &index_key,
                RecordVersion::ABSENT,
                &sequence,
            )?;
            Ok((writes, entry))
        })
    }

    pub async fn transition_outbox(
        &self,
        pull_request_id: String,
        idempotency_key: String,
        expected: OutboxState,
        next: OutboxState,
    ) -> Result<OutboxEntry> {
        require_set(&[&pull_request_id, &idempotency_key])?;
        self.durable().commit_optimistic(|snapshot| {
            let sequence = snapshot
                .get(
                    &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                    &sequence_key(&pull_request_id, &idempotency_key),
                )?
                .ok_or_else(|| Error::RecordNotFound {
                    table: OUTBOX_TABLE,
                    detail: UNKNOWN_OPERATION.to_owned(),
                })?
                .value;
            let key = operation_key(&pull_request_id, sequence);
            let stored = snapshot.get(&OUTBOX_OPERATIONS, &key)?.ok_or_else(|| {
                Error::RecordNotFound { table: OUTBOX_TABLE, detail: UNKNOWN_OPERATION.to_owned() }
            })?;
            if stored.value.state != expected {
                return Err(Error::Validation { reason: STATE_MISMATCH.to_owned() });
            }
            let entry = OutboxEntry { state: next, ..stored.value };
            let mut writes = WriteSet::new();
            writes.put_if(&OUTBOX_OPERATIONS, &key, stored.version, &entry)?;
            Ok((writes, entry))
        })
    }

    pub async fn list_outbox(&self, pull_request_id: String) -> Result<Vec<OutboxEntry>> {
        require_set(&[&pull_request_id])?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            let mut entries = legacy_entries(&snapshot, &pull_request_id)?;
            entries.extend(stored_entries(&snapshot, &pull_request_id)?);
            Ok(entries)
        })
        .await
    }
}
