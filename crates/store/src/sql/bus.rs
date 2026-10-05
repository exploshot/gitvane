use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sql::error::{SqlTransactionError, sql_err, sql_failure, unwrap_transaction};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const SEND_OPERATION: &str = "store_insert_bus_outbox";
const CLAIM_OPERATION: &str = "store_claim_bus_delivery";
const ACK_OPERATION: &str = "store_ack_bus_delivery";
const RELEASE_OPERATION: &str = "store_release_bus_delivery";
const EXPIRE_OPERATION: &str = "store_expire_bus_leases";
const INVALID_TIMESTAMP: &str = "bus timestamp or lease is invalid";
const ONE: i64 = 1;
const ABSENT_PARENT_LENGTH: u64 = u64::MAX;
const CLOCK_SINGLETON: i32 = 1;
pub const BUS_DELIVERY_MAX_ATTEMPTS: u32 = 5;
pub(crate) const BUS_CLAIM_EXPIRY_BATCH_SIZE: u32 = 256;
pub const BUS_MESSAGE_MAX_BODY_BYTES: usize = 1_000_000;

pub trait BusClock: Send + Sync {
    fn now_ms(&self) -> Result<i64>;
}

pub struct SystemBusClock;

impl BusClock for SystemBusClock {
    fn now_ms(&self) -> Result<i64> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| bus_storage_error(&error.to_string()))?;
        i64::try_from(elapsed.as_millis()).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))
    }
}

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
    pub lease_ms: u64,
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
}

#[derive(QueryableByName)]
struct ClaimTimeRow {
    #[diesel(sql_type = Nullable<BigInt>)]
    claimed_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    leased_until_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct ClockRow {
    #[diesel(sql_type = BigInt)]
    last_seen_ms: i64,
}

#[derive(QueryableByName)]
struct OwnerRow {
    #[diesel(sql_type = Nullable<Text>)]
    owner_instance: Option<String>,
    #[diesel(sql_type = BigInt)]
    owner_fence: i64,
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

pub(crate) fn insert_bus_outbox(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    if send.body.len() > BUS_MESSAGE_MAX_BODY_BYTES {
        return Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge });
    }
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
        let row = diesel::sql_query("SELECT id, seq, thread_id, kind, body, body_digest, parent_message_id FROM bus_messages WHERE id = ?")
            .bind::<Text, _>(&send.id.0)
            .get_result::<MessageKey>(connection)?;
        let distinct_recipients: BTreeSet<&str> =
            send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
        for recipient_id in distinct_recipients {
            let recipient = send.recipients.iter().find(|row| row.principal_id == recipient_id)
                .ok_or_else(|| SqlTransactionError::Domain(bus_storage_error("recipient disappeared during outbox insert")))?;
            diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, refusal_reason) VALUES (?, ?, ?, ?, ?, ?)")
                .bind::<Text, _>(new_id().map_err(SqlTransactionError::Domain)?)
                .bind::<Text, _>(&send.id.0)
                .bind::<BigInt, _>(row.seq)
                .bind::<Text, _>(&recipient.principal_id)
                .bind::<Text, _>(&recipient.state)
                .bind::<Nullable<Text>, _>(&recipient.refusal_reason)
                .execute(connection)?;
        }
        Ok(StoredBusSendOutcome { message_id: BusMessageId(row.id), seq: row.seq, duplicate: false })
    });
    unwrap_transaction(SEND_OPERATION, SQL_DATABASE_SUBJECT, outcome)
}

pub(crate) fn claim_bus_delivery(
    connection: &mut SqliteConnection,
    claim: StoredBusClaim,
    clock: &dyn BusClock,
) -> Result<Option<StoredBusDelivery>> {
    let now_ms = clock.now_ms()?;
    if claim.lease_ms == 0 {
        return Err(bus_storage_error(INVALID_TIMESTAMP));
    }
    let lease_ms =
        i64::try_from(claim.lease_ms).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let leased_until_ms =
        now_ms.checked_add(lease_ms).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    connection.immediate_transaction::<_, SqlTransactionError, _>(|connection| {
        let owner = diesel::sql_query("SELECT owner_instance, owner_fence FROM bus_principals WHERE id = ? AND retired_at_ms IS NULL")
            .bind::<Text, _>(&claim.recipient_id)
            .get_result::<OwnerRow>(connection)
            .optional()?;
        let expected_fence = i64::try_from(claim.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        if !matches!(owner, Some(OwnerRow { owner_instance: Some(ref owner_instance), owner_fence }) if owner_instance == &claim.owner_instance && owner_fence == expected_fence) {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        expire_in_transaction(connection, now_ms, BUS_CLAIM_EXPIRY_BATCH_SIZE)?;
        let row = diesel::sql_query("SELECT d.id AS delivery_id, m.id AS message_id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms, d.recipient_id, d.attempts, d.claim_generation FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.recipient_id = ? AND (d.state = 'pending' OR (d.state = 'leased' AND d.leased_until_ms <= ? AND d.attempts < ?)) AND (? IS NULL OR d.id = ?) ORDER BY d.message_seq LIMIT 1")
            .bind::<Text, _>(&claim.recipient_id)
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .get_result::<ClaimRow>(connection)
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let generation = row.claim_generation.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let attempts = row.attempts.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        diesel::sql_query("UPDATE bus_deliveries SET state = 'leased', attempts = ?, claim_generation = ?, lease_owner = ?, lease_fence = ?, claimed_at_ms = ?, leased_until_ms = ? WHERE id = ?")
            .bind::<BigInt, _>(attempts)
            .bind::<BigInt, _>(generation)
            .bind::<Text, _>(&claim.owner_instance)
            .bind::<BigInt, _>(expected_fence)
            .bind::<BigInt, _>(now_ms)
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

pub(crate) fn ack_bus_delivery(
    connection: &mut SqliteConnection,
    ack: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    lease_transaction(connection, now_ms, ACK_OPERATION, |connection| {
        let stored = leased_delivery(connection, &ack)?;
        check_claim_time(&stored, now_ms)?;
        let fence = i64::try_from(ack.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(ack.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ?, lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id = ? AND recipient_id = ? AND state = 'leased' AND lease_owner = ? AND lease_fence = ? AND claim_generation = ? AND leased_until_ms > ?")
            .bind::<BigInt, _>(now_ms)
            .bind::<Text, _>(&ack.delivery_id)
            .bind::<Text, _>(&ack.recipient_id)
            .bind::<Text, _>(&ack.owner_instance)
            .bind::<BigInt, _>(fence)
            .bind::<BigInt, _>(generation)
            .bind::<BigInt, _>(now_ms)
            .execute(connection)?;
        if changed != 1 {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        Ok(())
    })
}

pub(crate) fn release_bus_delivery(
    connection: &mut SqliteConnection,
    release: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    lease_transaction(connection, now_ms, RELEASE_OPERATION, |connection| {
        let stored = leased_delivery(connection, &release)?;
        check_claim_time(&stored, now_ms)?;
        let fence =
            i64::try_from(release.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(release.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let changed = diesel::sql_query("UPDATE bus_deliveries SET state = CASE WHEN attempts >= ? THEN 'dead' ELSE 'pending' END, lease_owner = NULL, lease_fence = NULL, claimed_at_ms = NULL, leased_until_ms = NULL WHERE id = ? AND recipient_id = ? AND state = 'leased' AND lease_owner = ? AND lease_fence = ? AND claim_generation = ? AND leased_until_ms > ?")
            .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
            .bind::<Text, _>(&release.delivery_id)
            .bind::<Text, _>(&release.recipient_id)
            .bind::<Text, _>(&release.owner_instance)
            .bind::<BigInt, _>(fence)
            .bind::<BigInt, _>(generation)
            .bind::<BigInt, _>(now_ms)
            .execute(connection)?;
        if changed != 1 {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        Ok(())
    })
}

fn lease_transaction(
    connection: &mut SqliteConnection,
    now_ms: i64,
    operation: &'static str,
    action: impl FnOnce(&mut SqliteConnection) -> core::result::Result<(), SqlTransactionError>,
) -> Result<()> {
    let outcome = connection.immediate_transaction::<_, SqlTransactionError, _>(|connection| {
        advance_clock(connection, now_ms)?;
        match action(connection) {
            Ok(()) => Ok(Ok(())),
            Err(SqlTransactionError::Domain(error)) => Ok(Err(error)),
            Err(error) => Err(error),
        }
    });
    unwrap_transaction(operation, SQL_DATABASE_SUBJECT, outcome)?
}

fn leased_delivery(
    connection: &mut SqliteConnection,
    receipt: &StoredBusAck,
) -> core::result::Result<ClaimTimeRow, SqlTransactionError> {
    let row = diesel::sql_query("SELECT d.claimed_at_ms, d.leased_until_ms FROM bus_deliveries d JOIN bus_principals p ON p.id = d.recipient_id WHERE d.id = ? AND d.recipient_id = ? AND d.state = 'leased' AND d.lease_owner = ? AND d.lease_fence = ? AND d.claim_generation = ? AND p.owner_instance = ? AND p.owner_fence = ? AND p.retired_at_ms IS NULL")
        .bind::<Text, _>(&receipt.delivery_id)
        .bind::<Text, _>(&receipt.recipient_id)
        .bind::<Text, _>(&receipt.owner_instance)
        .bind::<BigInt, _>(i64::try_from(receipt.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .bind::<BigInt, _>(i64::try_from(receipt.claim_generation).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .bind::<Text, _>(&receipt.owner_instance)
        .bind::<BigInt, _>(i64::try_from(receipt.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .get_result::<ClaimTimeRow>(connection)
        .optional()?;
    row.ok_or_else(|| Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into())
}

fn check_claim_time(
    stored: &ClaimTimeRow,
    now_ms: i64,
) -> core::result::Result<(), SqlTransactionError> {
    let (Some(claimed_at_ms), Some(leased_until_ms)) =
        (stored.claimed_at_ms, stored.leased_until_ms)
    else {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClaimExpired }.into());
    };
    if now_ms < claimed_at_ms || now_ms >= leased_until_ms {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClaimExpired }.into());
    }
    Ok(())
}

fn advance_clock(
    connection: &mut SqliteConnection,
    now_ms: i64,
) -> core::result::Result<(), SqlTransactionError> {
    let row = diesel::sql_query("SELECT last_seen_ms FROM bus_clock_state WHERE singleton = ?")
        .bind::<Integer, _>(CLOCK_SINGLETON)
        .get_result::<ClockRow>(connection)?;
    if now_ms < row.last_seen_ms {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression }.into());
    }
    diesel::sql_query("UPDATE bus_clock_state SET last_seen_ms = ? WHERE singleton = ?")
        .bind::<BigInt, _>(now_ms)
        .bind::<Integer, _>(CLOCK_SINGLETON)
        .execute(connection)?;
    Ok(())
}

pub(crate) fn expire_bus_leases(
    connection: &mut SqliteConnection,
    batch_limit: u32,
    clock: &dyn BusClock,
) -> Result<u32> {
    let now_ms = clock.now_ms()?;
    connection
        .immediate_transaction::<_, SqlTransactionError, _>(|connection| {
            expire_in_transaction(connection, now_ms, batch_limit)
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
    batch_limit: u32,
) -> core::result::Result<u32, SqlTransactionError> {
    advance_clock(connection, now_ms)?;
    let limit = i64::from(batch_limit);
    let cap = i64::from(BUS_CLAIM_EXPIRY_BATCH_SIZE);
    let mut total = 0u32;
    loop {
        let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'dead', lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id IN (SELECT id FROM bus_deliveries WHERE state = 'leased' AND attempts >= ? AND leased_until_ms <= ? ORDER BY leased_until_ms LIMIT ?)")
            .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(cap)
            .execute(connection)?;
        let page = u32::try_from(changed).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        total = total.checked_add(page).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        if page < BUS_CLAIM_EXPIRY_BATCH_SIZE {
            break;
        }
    }
    let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'pending', lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id IN (SELECT id FROM bus_deliveries WHERE state = 'leased' AND attempts < ? AND leased_until_ms <= ? ORDER BY leased_until_ms LIMIT ?)")
        .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(limit)
        .execute(connection)?;
    let page = u32::try_from(changed).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    total.checked_add(page).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP).into())
}

fn digest(send: &StoredBusSend) -> String {
    let mut recipients: Vec<&StoredBusRecipient> = send.recipients.iter().collect();
    recipients.sort_unstable_by(|left, right| {
        (&left.principal_id, &left.state, &left.refusal_reason).cmp(&(
            &right.principal_id,
            &right.state,
            &right.refusal_reason,
        ))
    });
    recipients.dedup_by(|left, right| *left == *right);
    let mut hash = Sha256::new();
    update_digest_field(&mut hash, send.body.as_bytes());
    update_digest_field(&mut hash, provenance(&send.provenance).as_bytes());
    update_digest_field(&mut hash, &send.hop_count.to_be_bytes());
    update_digest_field(&mut hash, message_kind(&send.kind).as_bytes());
    update_digest_field(&mut hash, send.thread_id.0.as_bytes());
    hash.update((recipients.len() as u64).to_be_bytes());
    for recipient in recipients {
        update_digest_field(&mut hash, recipient.principal_id.as_bytes());
        update_digest_field(&mut hash, recipient.state.as_bytes());
        match &recipient.refusal_reason {
            Some(reason) => update_digest_field(&mut hash, reason.as_bytes()),
            None => hash.update(ABSENT_PARENT_LENGTH.to_be_bytes()),
        }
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
