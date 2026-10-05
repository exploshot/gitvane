use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::collections::BTreeSet;

use crate::sql::error::{SqlTransactionError, sql_err, sql_failure, unwrap_transaction};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const SEND_OPERATION: &str = "store_insert_bus_outbox";
const CLAIM_OPERATION: &str = "store_claim_bus_delivery";
const ACK_OPERATION: &str = "store_ack_bus_delivery";
const EXPIRE_OPERATION: &str = "store_expire_bus_leases";
const INVALID_TIMESTAMP: &str = "bus timestamp or lease is invalid";
const ONE: i64 = 1;
const ABSENT_PARENT_LENGTH: u64 = u64::MAX;
pub const BUS_DELIVERY_MAX_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRecipient {
    pub principal_id: String,
    pub state: String,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSend {
    pub id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender_id: String,
    pub provenance: BusProvenance,
    pub kind: BusMessageKind,
    pub body: String,
    pub idempotency_key: String,
    pub parent_message_id: Option<BusMessageId>,
    pub hop_count: u32,
    pub sent_at_ms: i64,
    pub recipients: Vec<StoredBusRecipient>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSendOutcome {
    pub message_id: BusMessageId,
    pub seq: i64,
    pub duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusClaim {
    pub recipient_id: String,
    pub delivery_id: Option<String>,
    pub owner_instance: String,
    pub fence: u64,
    pub now_ms: i64,
    pub lease_ms: u64,
    pub max_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusDelivery {
    pub delivery_id: String,
    pub message_id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender_id: String,
    pub provenance: BusProvenance,
    pub kind: BusMessageKind,
    pub body: String,
    pub sent_at_ms: i64,
    pub recipient_id: String,
    pub state: String,
    pub attempts: u32,
    pub claim_generation: u64,
    pub leased_until_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusAck {
    pub delivery_id: String,
    pub recipient_id: String,
    pub owner_instance: String,
    pub fence: u64,
    pub claim_generation: u64,
    pub now_ms: i64,
}

#[derive(QueryableByName)]
struct MessageKey {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = Text)]
    body_digest: String,
    #[diesel(sql_type = Nullable<Text>)]
    parent_message_id: Option<String>,
}

#[derive(QueryableByName)]
struct ClaimRow {
    #[diesel(sql_type = Text)]
    delivery_id: String,
    #[diesel(sql_type = Text)]
    message_id: String,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    sender_id: String,
    #[diesel(sql_type = Text)]
    provenance: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = BigInt)]
    attempts: i64,
    #[diesel(sql_type = BigInt)]
    claim_generation: i64,
}

pub fn insert_bus_outbox(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    let outcome = connection.immediate_transaction::<_, SqlTransactionError, _>(|connection| {
        let digest = digest(&send);
        let existing = diesel::sql_query(
            "SELECT id, seq, thread_id, kind, body, body_digest, parent_message_id FROM bus_messages WHERE sender_id = ? AND idempotency_key = ?",
        )
        .bind::<Text, _>(&send.sender_id)
        .bind::<Text, _>(&send.idempotency_key)
        .get_result::<MessageKey>(connection)
        .optional()?;
        if let Some(message) = existing {
            if message.thread_id != send.thread_id.0
                || message.kind != message_kind(&send.kind)
                || message.body != send.body
                || message.body_digest != digest
                || message.parent_message_id != send.parent_message_id.map(|id| id.0)
            {
                return Err(Error::AgentBus { reason: AgentBusRejection::DuplicateKeyConflict }.into());
            }
            return Ok(StoredBusSendOutcome {
                message_id: BusMessageId(message.id),
                seq: message.seq,
                duplicate: true,
            });
        }
        diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, parent_message_id, hop_count, sent_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind::<Text, _>(&send.id.0)
            .bind::<Text, _>(&send.thread_id.0)
            .bind::<Text, _>(&send.sender_id)
            .bind::<Text, _>(provenance(&send.provenance))
            .bind::<Text, _>(message_kind(&send.kind))
            .bind::<Text, _>(&send.body)
            .bind::<Text, _>(&digest)
            .bind::<Text, _>(&send.idempotency_key)
            .bind::<Nullable<Text>, _>(send.parent_message_id.map(|id| id.0))
            .bind::<BigInt, _>(i64::from(send.hop_count))
            .bind::<BigInt, _>(send.sent_at_ms)
            .execute(connection)?;
        let distinct_recipients: BTreeSet<&str> =
            send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
        for recipient_id in distinct_recipients {
            let recipient = send.recipients.iter().find(|row| row.principal_id == recipient_id)
                .ok_or_else(|| SqlTransactionError::Domain(bus_storage_error("recipient disappeared during outbox insert")))?;
            diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, recipient_id, state, refusal_reason) VALUES (?, ?, ?, ?, ?)")
                .bind::<Text, _>(new_id().map_err(SqlTransactionError::Domain)?)
                .bind::<Text, _>(&send.id.0)
                .bind::<Text, _>(&recipient.principal_id)
                .bind::<Text, _>(&recipient.state)
                .bind::<Nullable<Text>, _>(&recipient.refusal_reason)
                .execute(connection)?;
        }
        let row = diesel::sql_query("SELECT id, seq, thread_id, kind, body, body_digest, parent_message_id FROM bus_messages WHERE id = ?")
            .bind::<Text, _>(&send.id.0)
            .get_result::<MessageKey>(connection)?;
        Ok(StoredBusSendOutcome { message_id: BusMessageId(row.id), seq: row.seq, duplicate: false })
    });
    unwrap_transaction(SEND_OPERATION, SQL_DATABASE_SUBJECT, outcome)
}

pub fn claim_bus_delivery(
    connection: &mut SqliteConnection,
    claim: StoredBusClaim,
) -> Result<Option<StoredBusDelivery>> {
    let lease_ms =
        i64::try_from(claim.lease_ms).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let leased_until_ms =
        claim.now_ms.checked_add(lease_ms).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    let max_attempts = i64::from(claim.max_attempts.min(BUS_DELIVERY_MAX_ATTEMPTS));
    connection.immediate_transaction::<_, SqlTransactionError, _>(|connection| {
        expire_in_transaction(connection, claim.now_ms, max_attempts, None)?;
        let row = diesel::sql_query("SELECT d.id AS delivery_id, m.id AS message_id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms, d.recipient_id, d.attempts, d.claim_generation FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.recipient_id = ? AND ((d.state = 'pending') OR (d.state = 'leased' AND d.leased_until_ms <= ?)) AND (? IS NULL OR d.id = ?) ORDER BY m.seq LIMIT 1")
            .bind::<Text, _>(&claim.recipient_id)
            .bind::<BigInt, _>(claim.now_ms)
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .get_result::<ClaimRow>(connection)
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let generation = row.claim_generation.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let attempts = row.attempts.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        diesel::sql_query("UPDATE bus_deliveries SET state = 'leased', attempts = ?, claim_generation = ?, lease_owner = ?, lease_fence = ?, leased_until_ms = ? WHERE id = ?")
            .bind::<BigInt, _>(attempts)
            .bind::<BigInt, _>(generation)
            .bind::<Text, _>(&claim.owner_instance)
            .bind::<BigInt, _>(i64::try_from(claim.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
            .bind::<BigInt, _>(leased_until_ms)
            .bind::<Text, _>(&row.delivery_id)
            .execute(connection)?;
        Ok(Some(StoredBusDelivery {
            delivery_id: row.delivery_id,
            message_id: BusMessageId(row.message_id),
            thread_id: BusThreadId(row.thread_id),
            sender_id: row.sender_id,
            provenance: parse_provenance(&row.provenance).map_err(SqlTransactionError::Domain)?,
            kind: parse_kind(&row.kind).map_err(SqlTransactionError::Domain)?,
            body: row.body,
            sent_at_ms: row.sent_at_ms,
            recipient_id: row.recipient_id,
            state: "leased".to_owned(),
            attempts: u32::try_from(attempts).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            claim_generation: u64::try_from(generation).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            leased_until_ms: Some(leased_until_ms),
        }))
    }).map_err(|error| match error {
        SqlTransactionError::Domain(error) => error,
        SqlTransactionError::Backend(error) => sql_err(CLAIM_OPERATION, SQL_DATABASE_SUBJECT)(error),
    })
}

pub fn ack_bus_delivery(connection: &mut SqliteConnection, ack: StoredBusAck) -> Result<()> {
    let fence = i64::try_from(ack.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let generation =
        i64::try_from(ack.claim_generation).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ?, lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id = ? AND recipient_id = ? AND state = 'leased' AND lease_owner = ? AND lease_fence = ? AND claim_generation = ? AND leased_until_ms > ?")
        .bind::<BigInt, _>(ack.now_ms)
        .bind::<Text, _>(&ack.delivery_id)
        .bind::<Text, _>(&ack.recipient_id)
        .bind::<Text, _>(&ack.owner_instance)
        .bind::<BigInt, _>(fence)
        .bind::<BigInt, _>(generation)
        .bind::<BigInt, _>(ack.now_ms)
        .execute(connection)
        .map_err(sql_err(ACK_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed != 1 {
        return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost });
    }
    Ok(())
}

pub fn expire_bus_leases(
    connection: &mut SqliteConnection,
    now_ms: i64,
    batch_limit: u32,
) -> Result<u32> {
    connection
        .immediate_transaction::<_, SqlTransactionError, _>(|connection| {
            expire_in_transaction(
                connection,
                now_ms,
                i64::from(BUS_DELIVERY_MAX_ATTEMPTS),
                Some(batch_limit),
            )
        })
        .map_err(|error| match error {
            SqlTransactionError::Domain(error) => error,
            SqlTransactionError::Backend(error) => {
                sql_err(EXPIRE_OPERATION, SQL_DATABASE_SUBJECT)(error)
            }
        })
}

fn expire_in_transaction(
    connection: &mut SqliteConnection,
    now_ms: i64,
    max_attempts: i64,
    batch_limit: Option<u32>,
) -> core::result::Result<u32, SqlTransactionError> {
    let limit = match batch_limit {
        Some(limit) => i64::from(limit),
        None => i64::MAX,
    };
    diesel::sql_query("UPDATE bus_deliveries SET state = CASE WHEN attempts >= ? THEN 'dead' ELSE 'pending' END, lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id IN (SELECT id FROM bus_deliveries WHERE state = 'leased' AND leased_until_ms <= ? ORDER BY leased_until_ms LIMIT ?)")
        .bind::<BigInt, _>(max_attempts)
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(limit)
        .execute(connection)
        .and_then(|changed| u32::try_from(changed).map_err(|_| diesel::result::Error::RollbackTransaction))
        .map_err(Into::into)
}

fn digest(send: &StoredBusSend) -> String {
    let mut recipients: Vec<&str> =
        send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
    recipients.sort_unstable();
    recipients.dedup();
    let mut hash = Sha256::new();
    update_digest_field(&mut hash, send.body.as_bytes());
    update_digest_field(&mut hash, message_kind(&send.kind).as_bytes());
    update_digest_field(&mut hash, send.thread_id.0.as_bytes());
    hash.update((recipients.len() as u64).to_be_bytes());
    for recipient in recipients {
        update_digest_field(&mut hash, recipient.as_bytes());
    }
    if let Some(parent) = &send.parent_message_id {
        update_digest_field(&mut hash, parent.0.as_bytes());
    } else {
        hash.update(ABSENT_PARENT_LENGTH.to_be_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn update_digest_field(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value);
}

fn new_id() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| bus_storage_error(&error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn message_kind(kind: &BusMessageKind) -> &'static str {
    match kind {
        BusMessageKind::Note => "note",
        BusMessageKind::Question => "question",
        BusMessageKind::Answer => "answer",
        BusMessageKind::Handoff => "handoff",
        BusMessageKind::ReviewRequest => "review_request",
        BusMessageKind::ReviewReply => "review_reply",
    }
}

fn parse_kind(kind: &str) -> Result<BusMessageKind> {
    match kind {
        "note" => Ok(BusMessageKind::Note),
        "question" => Ok(BusMessageKind::Question),
        "answer" => Ok(BusMessageKind::Answer),
        "handoff" => Ok(BusMessageKind::Handoff),
        "review_request" => Ok(BusMessageKind::ReviewRequest),
        "review_reply" => Ok(BusMessageKind::ReviewReply),
        _ => Err(bus_storage_error("stored bus message kind is invalid")),
    }
}

fn provenance(provenance: &BusProvenance) -> &'static str {
    match provenance {
        BusProvenance::Agent => "agent",
        BusProvenance::Human => "human",
        BusProvenance::ReviewBridge => "review_bridge",
    }
}

fn parse_provenance(provenance: &str) -> Result<BusProvenance> {
    match provenance {
        "agent" => Ok(BusProvenance::Agent),
        "human" => Ok(BusProvenance::Human),
        "review_bridge" => Ok(BusProvenance::ReviewBridge),
        _ => Err(bus_storage_error("stored bus provenance is invalid")),
    }
}

fn bus_storage_error(detail: &str) -> Error {
    sql_failure(CLAIM_OPERATION, SQL_DATABASE_SUBJECT, detail.to_owned())
}
