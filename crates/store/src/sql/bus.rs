use diesel::expression::IntoSql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sql::error::{
    SqlTransactionError, immediate_transaction, sql_err, sql_failure, unwrap_transaction,
    write_transaction,
};
use crate::sql::schema::{
    agent_runs, bus_clock_state, bus_deliveries, bus_grants, bus_mailboxes, bus_messages,
    bus_principals, bus_retention_cursor, bus_threads,
};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const SEND_OPERATION: &str = "store_insert_bus_outbox";
const CLAIM_OPERATION: &str = "store_claim_bus_delivery";
const ACK_OPERATION: &str = "store_ack_bus_delivery";
const RELEASE_OPERATION: &str = "store_release_bus_delivery";
const EXPIRE_OPERATION: &str = "store_expire_bus_leases";
const CONTEXT_OPERATION: &str = "store_bus_send_context";
const PAGE_OPERATION: &str = "store_bus_page";
const PENDING_OPERATION: &str = "store_bus_pending_delivery_sequences";
const RECEIPT_STATE_OPERATION: &str = "store_bus_gui_receipt_states";
const RELEASE_HELD_OPERATION: &str = "store_release_held_bus_delivery";
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const MAILBOX_OPERATION: &str = "store_set_bus_mailbox_mode";
const GRANT_OPERATION: &str = "store_grant_bus_thread";
const BIND_RUN_OPERATION: &str = "store_bind_bus_run";
const SESSION_OPERATION: &str = "store_sync_bus_session";
const BODY_SIZE_OPERATION: &str = "store_bus_delivery_body_size";
const GUI_PRINCIPAL_OPERATION: &str = "store_gui_bus_principal";
const REVIEW_BRIDGE_OPERATION: &str = "store_review_bus_bridge";
const READ_OPERATION: &str = "store_read_bus_delivery";
const RUN_INBOX_OPERATION: &str = "store_run_bus_inbox";
const GUI_ACK_OPERATION: &str = "store_ack_gui_bus_delivery";
const GUI_PRINCIPAL_ID: &str = "gui-human";
const HUMAN_KIND: &str = "human";
const REVIEW_THREAD_KIND: &str = "review_thread";
const REVIEW_KIND: &str = "review";
const THREAD_SCOPE: &str = "thread";
const ACCEPT_MODE: &str = "accept";
const AGENT_RUN_KIND: &str = "agent_run";
const AGENT_SESSION_KIND: &str = "agent_session";
const RUN_COMPLETED: &str = "completed";
const RUN_FAILED: &str = "failed";
const RUN_CANCELLED: &str = "cancelled";
const RUN_RUNNING: &str = "running";
const REPOSITORY_SCOPE: &str = "repository";
const RUN_GROUP_SCOPE: &str = "run_group";
const STATE_PENDING: &str = "pending";
const STATE_HELD: &str = "held";
const STATE_LEASED: &str = "leased";
const STATE_REFUSED: &str = "refused";
const STATE_ACKED: &str = "acked";
const STATE_DEAD: &str = "dead";
const REVIEW_REFERENCE_MAX_BYTES: usize = 512;
const GUI_MAILBOX_PENDING_CAP: i64 = 50;
const REVIEW_PRINCIPAL_PREFIX: &str = "review-principal-";
const REVIEW_THREAD_PREFIX: &str = "review-thread-";
const SESSION_PRINCIPAL_PREFIX: &str = "agent-session-";
const RETIRED_RECIPIENT_REASON: &str = "recipient_retired";
const MAILBOX_REFUSAL_REASON: &str = "mailbox_refused";
const BOUND_RUN_ROWS: usize = 1;
const RETENTION_CURSOR_ROW_COUNT: usize = 1;
const INVALID_TIMESTAMP: &str = "bus timestamp or lease is invalid";
const INVALID_DELIVERY_RECEIPT: &str = "stored bus delivery receipt is invalid";
const INVALID_RETENTION_CURSOR: &str = "stored bus retention cursor is invalid";
const ONE: i64 = 1;
const ABSENT_PARENT_LENGTH: u64 = u64::MAX;
const CLOCK_SINGLETON: i32 = 1;
const RETENTION_CURSOR_SINGLETON: i32 = 1;
const RETENTION_CURSOR_START_SENT_AT_MS: i64 = i64::MIN;
const RETENTION_CURSOR_START_SEQ: i64 = 0;
const RETENTION_SCAN_PHASE: &str = "scan";
const RETENTION_DELETE_PHASE: &str = "delete";
const RETENTION_ELIGIBLE: i32 = 1;
const RETENTION_INELIGIBLE: i32 = 0;
const RETENTION_RECEIPT_LOOKAHEAD: u32 = 1;
pub const BUS_DELIVERY_MAX_ATTEMPTS: u32 = 5;
pub(crate) const BUS_CLAIM_EXPIRY_BATCH_SIZE: u32 = 256;
pub const BUS_MESSAGE_MAX_BODY_BYTES: usize = 1_000_000;
pub const BUS_RETENTION_BATCH_SIZE: u32 = 256;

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

pub struct StoredBusSendRequest {
    pub sender_id: String,
    pub thread_id: String,
    pub recipient_ids: Vec<String>,
    pub parent_id: Option<String>,
    pub idempotency_key: String,
    pub window_start_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSendOutcome {
    pub message_id: BusMessageId,
    pub seq: i64,
    pub duplicate: bool,
    pub refusals: Vec<StoredBusRefusalReceipt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredBusRefusalKind {
    MailboxRefused,
    RecipientRetired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRefusalReceipt {
    pub recipient: String,
    pub kind: StoredBusRefusalKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRetentionOutcome {
    pub deleted: u32,
    pub recipients: Vec<String>,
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
    pub seq: i64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRunPrincipal {
    pub principal_id: String,
    pub owner_instance: String,
}

pub(crate) fn register_gui_human(connection: &mut SqliteConnection, now_ms: i64) -> Result<String> {
    diesel::insert_into(bus_principals::table)
        .values((
            bus_principals::id.eq(GUI_PRINCIPAL_ID),
            bus_principals::kind.eq(HUMAN_KIND),
            bus_principals::created_at_ms.eq(now_ms),
        ))
        .on_conflict(bus_principals::id)
        .do_nothing()
        .execute(connection)
        .map_err(sql_err(GUI_PRINCIPAL_OPERATION, SQL_DATABASE_SUBJECT))?;
    require_human(connection, GUI_PRINCIPAL_ID)?;
    diesel::insert_into(bus_mailboxes::table)
        .values((
            bus_mailboxes::principal_id.eq(GUI_PRINCIPAL_ID),
            bus_mailboxes::mode.eq(ACCEPT_MODE),
            bus_mailboxes::pending_cap.eq(GUI_MAILBOX_PENDING_CAP),
            bus_mailboxes::changed_at_ms.eq(now_ms),
        ))
        .on_conflict(bus_mailboxes::principal_id)
        .do_nothing()
        .execute(connection)
        .map_err(sql_err(GUI_PRINCIPAL_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(GUI_PRINCIPAL_ID.to_owned())
}

pub(crate) fn review_bridge(
    connection: &mut SqliteConnection,
    human_id: &str,
    review_ref: &str,
    now_ms: i64,
) -> Result<(String, String)> {
    require_human(connection, human_id)?;
    if review_ref.is_empty()
        || review_ref.len() > REVIEW_REFERENCE_MAX_BYTES
        || review_ref.chars().any(char::is_control)
    {
        return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
    }
    let digest = format!("{:x}", Sha256::digest(review_ref.as_bytes()));
    let principal_id = format!("{REVIEW_PRINCIPAL_PREFIX}{digest}");
    let thread_id = format!("{REVIEW_THREAD_PREFIX}{digest}");
    write_transaction(connection, REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        diesel::insert_into(bus_principals::table)
            .values((
                bus_principals::id.eq(&principal_id),
                bus_principals::kind.eq(REVIEW_THREAD_KIND),
                bus_principals::created_at_ms.eq(now_ms),
            ))
            .on_conflict(bus_principals::id)
            .do_nothing()
            .execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::insert_into(bus_mailboxes::table)
            .values((
                bus_mailboxes::principal_id.eq(&principal_id),
                bus_mailboxes::mode.eq(ACCEPT_MODE),
                bus_mailboxes::pending_cap.eq(GUI_MAILBOX_PENDING_CAP),
                bus_mailboxes::changed_at_ms.eq(now_ms),
            ))
            .on_conflict(bus_mailboxes::principal_id)
            .do_nothing()
            .execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::insert_into(bus_threads::table)
            .values((
                bus_threads::id.eq(&thread_id),
                bus_threads::kind.eq(REVIEW_KIND),
                bus_threads::review_ref.eq(review_ref),
                bus_threads::created_at_ms.eq(now_ms),
            ))
            .on_conflict(bus_threads::id)
            .do_nothing()
            .execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::insert_into(bus_grants::table)
            .values((
                bus_grants::sender_id.eq(&principal_id),
                bus_grants::recipient_id.eq(human_id),
                bus_grants::scope_kind.eq(THREAD_SCOPE),
                bus_grants::scope_id.eq(&thread_id),
            ))
            .on_conflict((
                bus_grants::sender_id,
                bus_grants::recipient_id,
                bus_grants::scope_kind,
                bus_grants::scope_id,
            ))
            .do_nothing()
            .execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        let principal: i64 = bus_principals::table
            .filter(
                bus_principals::id
                    .eq(&principal_id)
                    .and(bus_principals::kind.eq(REVIEW_THREAD_KIND))
                    .and(bus_principals::retired_at_ms.is_null()),
            )
            .count()
            .get_result(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        let thread: i64 = bus_threads::table
            .filter(
                bus_threads::id
                    .eq(&thread_id)
                    .and(bus_threads::kind.eq(REVIEW_KIND))
                    .and(bus_threads::review_ref.eq(review_ref))
                    .and(bus_threads::closed_at_ms.is_null()),
            )
            .count()
            .get_result(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        if principal != ONE || thread != ONE {
            return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
        }
        Ok(())
    })?;
    Ok((principal_id, thread_id))
}

pub(crate) fn mailbox_mode(connection: &mut SqliteConnection, human_id: &str) -> Result<String> {
    require_human(connection, human_id)?;
    bus_mailboxes::table
        .find(human_id)
        .select(bus_mailboxes::mode)
        .get_result::<String>(connection)
        .optional()
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct StoredBusMailbox {
    pub principal_id: String,
    pub kind: String,
    pub mode: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct StoredBusMailboxRevision {
    pub principal_id: String,
    pub revision: i64,
}

pub(crate) fn run_mailbox_revisions(
    connection: &mut SqliteConnection,
    run_id: &str,
) -> Result<Vec<StoredBusMailboxRevision>> {
    bus_principals::table
        .inner_join(bus_mailboxes::table.on(bus_mailboxes::principal_id.eq(bus_principals::id)))
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_principals::run_id
                .eq(run_id)
                .and(bus_principals::retired_at_ms.is_null())
                .and(agent_runs::state.ne_all([RUN_COMPLETED, RUN_FAILED, RUN_CANCELLED]))
                .and(
                    bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_KIND)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                ),
        )
        .select((bus_principals::id, bus_mailboxes::revision))
        .order(bus_principals::id.asc())
        .load(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn run_mailboxes(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
) -> Result<Vec<StoredBusMailbox>> {
    require_human(connection, human_id)?;
    bus_principals::table
        .inner_join(bus_mailboxes::table.on(bus_mailboxes::principal_id.eq(bus_principals::id)))
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_principals::run_id
                .eq(run_id)
                .and(bus_principals::retired_at_ms.is_null())
                .and(agent_runs::state.ne_all([RUN_COMPLETED, RUN_FAILED, RUN_CANCELLED]))
                .and(
                    bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_KIND)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                ),
        )
        .select((
            bus_principals::id,
            bus_principals::kind,
            bus_mailboxes::mode,
            bus_mailboxes::revision,
        ))
        .order(bus_principals::kind.asc())
        .load(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn sync_session_principal(
    connection: &mut SqliteConnection,
    run_id: &str,
    previous_session: Option<&str>,
    next_session: Option<&str>,
    terminal: bool,
    now_ms: i64,
) -> Result<()> {
    if previous_session != next_session || terminal {
        let recipients = bus_principals::table
            .filter(
                bus_principals::run_id.eq(run_id).and(bus_principals::retired_at_ms.is_null()).and(
                    bus_principals::kind.eq(AGENT_SESSION_KIND).or(bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(terminal.into_sql::<Bool>())),
                ),
            )
            .select(bus_principals::id);
        diesel::update(
            bus_deliveries::table
                .filter(bus_deliveries::state.eq_any([STATE_PENDING, STATE_HELD, STATE_LEASED]))
                .filter(bus_deliveries::recipient_id.eq_any(recipients)),
        )
        .set((
            bus_deliveries::state.eq(STATE_REFUSED),
            bus_deliveries::refusal_reason.eq(Some(RETIRED_RECIPIENT_REASON)),
            bus_deliveries::lease_owner.eq::<Option<&str>>(None),
            bus_deliveries::lease_fence.eq::<Option<i64>>(None),
            bus_deliveries::claimed_at_ms.eq::<Option<i64>>(None),
            bus_deliveries::leased_until_ms.eq::<Option<i64>>(None),
        ))
        .execute(connection)
        .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    }
    if previous_session != next_session {
        retire_run_principals(connection, run_id, AGENT_SESSION_KIND, now_ms)?;
        if let Some(session_id) = next_session {
            let repository_id = agent_runs::table
                .find(run_id)
                .select(agent_runs::repository_id)
                .first::<String>(connection)
                .optional()
                .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
            if let Some(repository_id) = repository_id {
                let principal_id = format!("{SESSION_PRINCIPAL_PREFIX}{}", new_id()?);
                diesel::insert_into(bus_principals::table)
                    .values((
                        bus_principals::id.eq(&principal_id),
                        bus_principals::kind.eq(AGENT_SESSION_KIND),
                        bus_principals::run_id.eq(Some(run_id)),
                        bus_principals::session_id.eq(Some(session_id)),
                        bus_principals::repository_id.eq(Some(repository_id)),
                        bus_principals::created_at_ms.eq(now_ms),
                    ))
                    .execute(connection)
                    .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
            }
            let principal_ids = bus_principals::table
                .filter(
                    bus_principals::run_id
                        .eq(run_id)
                        .and(bus_principals::kind.eq(AGENT_SESSION_KIND))
                        .and(bus_principals::session_id.eq(session_id))
                        .and(bus_principals::retired_at_ms.is_null()),
                )
                .select(bus_principals::id)
                .load::<String>(connection)
                .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
            for principal_id in principal_ids {
                diesel::insert_into(bus_mailboxes::table)
                    .values((
                        bus_mailboxes::principal_id.eq(principal_id),
                        bus_mailboxes::mode.eq(ACCEPT_MODE),
                        bus_mailboxes::pending_cap.eq(GUI_MAILBOX_PENDING_CAP),
                        bus_mailboxes::changed_at_ms.eq(now_ms),
                    ))
                    .execute(connection)
                    .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
            }
        }
    }
    if terminal {
        retire_run_principals(connection, run_id, AGENT_RUN_KIND, now_ms)?;
        retire_run_principals(connection, run_id, AGENT_SESSION_KIND, now_ms)?;
    }
    Ok(())
}

fn retire_run_principals(
    connection: &mut SqliteConnection,
    run_id: &str,
    kind: &str,
    now_ms: i64,
) -> Result<()> {
    let principals = bus_principals::table
        .filter(
            bus_principals::run_id
                .eq(run_id)
                .and(bus_principals::kind.eq(kind))
                .and(bus_principals::retired_at_ms.is_null()),
        )
        .select((bus_principals::id, bus_principals::created_at_ms))
        .load::<(String, i64)>(connection)
        .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    for (id, created_at_ms) in principals {
        diesel::update(
            bus_principals::table.find(id).filter(bus_principals::retired_at_ms.is_null()),
        )
        .set(bus_principals::retired_at_ms.eq(Some(now_ms.max(created_at_ms))))
        .execute(connection)
        .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    }
    Ok(())
}

pub(crate) fn ack_gui_delivery(
    connection: &mut SqliteConnection,
    human_id: &str,
    delivery_id: &str,
    claim_generation: u64,
    now_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let generation = i64::try_from(claim_generation)
        .map_err(|_| Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    let changed = diesel::update(
        bus_deliveries::table
            .find(delivery_id)
            .filter(bus_deliveries::recipient_id.eq(human_id))
            .filter(bus_deliveries::state.eq(STATE_PENDING))
            .filter(bus_deliveries::claim_generation.eq(generation)),
    )
    .set((bus_deliveries::state.eq(STATE_ACKED), bus_deliveries::acked_at_ms.eq(Some(now_ms))))
    .execute(connection)
    .map_err(sql_err(GUI_ACK_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    }
}

#[derive(Queryable)]
struct ReadDeliveryRow {
    delivery_id: String,
    seq: i64,
    message_id: String,
    thread_id: String,
    sender_id: String,
    provenance: String,
    kind: String,
    body: String,
    sent_at_ms: i64,
    recipient_id: String,
    state: String,
    attempts: i64,
    claim_generation: i64,
    leased_until_ms: Option<i64>,
    acked_at_ms: Option<i64>,
    refusal_reason: Option<String>,
}

pub(crate) fn read_bus_delivery(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<(StoredBusDelivery, Option<String>)> {
    let row = bus_deliveries::table
        .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
        .filter(
            bus_deliveries::id.eq(delivery_id).and(bus_deliveries::recipient_id.eq(recipient_id)),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select((
            bus_deliveries::id,
            bus_messages::seq,
            bus_messages::id,
            bus_messages::thread_id,
            bus_messages::sender_id,
            bus_messages::provenance,
            bus_messages::kind,
            bus_messages::body,
            bus_messages::sent_at_ms,
            bus_deliveries::recipient_id,
            bus_deliveries::state,
            bus_deliveries::attempts,
            bus_deliveries::claim_generation,
            bus_deliveries::leased_until_ms,
            bus_deliveries::acked_at_ms,
            bus_deliveries::refusal_reason,
        ))
        .get_result::<ReadDeliveryRow>(connection)
        .optional()
        .map_err(sql_err(READ_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    validate_delivery_receipt(&row.state, row.acked_at_ms, READ_OPERATION)?;
    let refusal = row.refusal_reason;
    Ok((
        StoredBusDelivery {
            delivery_id: row.delivery_id,
            seq: row.seq,
            message_id: BusMessageId(row.message_id),
            thread_id: BusThreadId(row.thread_id),
            sender_id: row.sender_id,
            provenance: parse_provenance(&row.provenance)?,
            kind: parse_kind(&row.kind)?,
            body: row.body,
            sent_at_ms: row.sent_at_ms,
            recipient_id: row.recipient_id,
            state: row.state,
            attempts: u32::try_from(row.attempts)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            claim_generation: u64::try_from(row.claim_generation)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            leased_until_ms: row.leased_until_ms,
        },
        refusal,
    ))
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = bus_messages)]
struct SentMessageRow {
    seq: i64,
    id: String,
    thread_id: String,
    sender_id: String,
    provenance: String,
    kind: String,
    body: String,
    sent_at_ms: i64,
}

pub(crate) fn sent_bus_message(
    connection: &mut SqliteConnection,
    sender_id: &str,
    message_id: &str,
) -> Result<shared_types::agent_bus::BusMessage> {
    let row = bus_messages::table
        .filter(bus_messages::id.eq(message_id).and(bus_messages::sender_id.eq(sender_id)))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select(SentMessageRow::as_select())
        .get_result::<SentMessageRow>(connection)
        .optional()
        .map_err(sql_err(READ_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    Ok(shared_types::agent_bus::BusMessage {
        seq: row.seq,
        id: BusMessageId(row.id),
        thread_id: BusThreadId(row.thread_id),
        sender: shared_types::agent_bus::BusPrincipalId(row.sender_id),
        provenance: parse_provenance(&row.provenance)?,
        kind: parse_kind(&row.kind)?,
        body: row.body,
        sent_at_ms: row.sent_at_ms,
    })
}

#[derive(Queryable)]
struct ConversationReceiptRow {
    id: String,
    recipient_id: String,
    state: String,
    acked_at_ms: Option<i64>,
    refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusConversationReceipt {
    pub id: String,
    pub recipient_id: String,
    pub state: String,
    pub acked_at_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusConversationRow {
    pub message: shared_types::agent_bus::BusMessage,
    pub deliveries: Vec<StoredBusConversationReceipt>,
}

pub(crate) fn gui_conversation_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    require_human(connection, human_id)?;
    let messages = bus_messages::table
        .filter(bus_messages::seq.gt(after_seq))
        .filter(
            bus_messages::sender_id.eq(human_id).or(diesel::dsl::exists(
                bus_deliveries::table.filter(
                    bus_deliveries::message_id
                        .eq(bus_messages::id)
                        .and(bus_deliveries::recipient_id.eq(human_id)),
                ),
            )),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select((
            bus_messages::seq,
            bus_messages::id,
            bus_messages::thread_id,
            bus_messages::sender_id,
            bus_messages::provenance,
            bus_messages::kind,
            bus_messages::body,
            bus_messages::sent_at_ms,
        ))
        .order(bus_messages::seq.asc())
        .limit(i64::from(limit))
        .load::<SentMessageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    conversation_rows(connection, human_id, messages)
}

pub(crate) fn gui_recent_conversation_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    require_human(connection, human_id)?;
    let messages = bus_messages::table
        .filter(
            bus_messages::sender_id.eq(human_id).or(diesel::dsl::exists(
                bus_deliveries::table.filter(
                    bus_deliveries::message_id
                        .eq(bus_messages::id)
                        .and(bus_deliveries::recipient_id.eq(human_id)),
                ),
            )),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select((
            bus_messages::seq,
            bus_messages::id,
            bus_messages::thread_id,
            bus_messages::sender_id,
            bus_messages::provenance,
            bus_messages::kind,
            bus_messages::body,
            bus_messages::sent_at_ms,
        ))
        .order(bus_messages::seq.desc())
        .limit(i64::from(limit))
        .load::<SentMessageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    conversation_rows(connection, human_id, messages)
}

fn conversation_rows(
    connection: &mut SqliteConnection,
    human_id: &str,
    messages: Vec<SentMessageRow>,
) -> Result<Vec<StoredBusConversationRow>> {
    messages
        .into_iter()
        .map(|row| {
            let query =
                bus_deliveries::table.filter(bus_deliveries::message_id.eq(&row.id)).into_boxed();
            let query = if row.sender_id == human_id {
                query
            } else {
                query.filter(bus_deliveries::recipient_id.eq(human_id))
            };
            let deliveries = query
                .select((
                    bus_deliveries::id,
                    bus_deliveries::recipient_id,
                    bus_deliveries::state,
                    bus_deliveries::acked_at_ms,
                    bus_deliveries::refusal_reason,
                ))
                .order(bus_deliveries::recipient_id.asc())
                .load::<ConversationReceiptRow>(connection)
                .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
            let deliveries = deliveries
                .into_iter()
                .map(|delivery| {
                    validate_delivery_receipt(
                        &delivery.state,
                        delivery.acked_at_ms,
                        PAGE_OPERATION,
                    )?;
                    Ok(StoredBusConversationReceipt {
                        id: delivery.id,
                        recipient_id: delivery.recipient_id,
                        state: delivery.state,
                        acked_at_ms: delivery.acked_at_ms,
                        refusal_reason: delivery.refusal_reason,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(StoredBusConversationRow {
                message: shared_types::agent_bus::BusMessage {
                    seq: row.seq,
                    id: BusMessageId(row.id),
                    thread_id: BusThreadId(row.thread_id),
                    sender: shared_types::agent_bus::BusPrincipalId(row.sender_id),
                    provenance: parse_provenance(&row.provenance)?,
                    kind: parse_kind(&row.kind)?,
                    body: row.body,
                    sent_at_ms: row.sent_at_ms,
                },
                deliveries,
            })
        })
        .collect()
}

#[derive(Queryable)]
struct RunOwnerRow {
    owner_instance_id: String,
    created_at_ms: i64,
}

pub(crate) fn bus_delivery_body_bytes(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<usize> {
    let body = bus_deliveries::table
        .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
        .filter(
            bus_deliveries::id.eq(delivery_id).and(bus_deliveries::recipient_id.eq(recipient_id)),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select(bus_messages::body)
        .get_result::<String>(connection)
        .optional()
        .map_err(sql_err(BODY_SIZE_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    Ok(body.len())
}

pub(crate) fn bind_run_principal(
    connection: &mut SqliteConnection,
    run_id: &str,
    fence: u64,
) -> Result<StoredBusRunPrincipal> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    write_transaction(connection, BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let row = agent_runs::table
            .find(run_id)
            .filter(
                agent_runs::state
                    .eq(RUN_RUNNING)
                    .and(agent_runs::lease_fence.eq(Some(fence)))
                    .and(agent_runs::owner_instance_id.is_not_null()),
            )
            .select((agent_runs::owner_instance_id.assume_not_null(), agent_runs::created_at_ms))
            .get_result::<RunOwnerRow>(connection)
            .optional()
            .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?
            .ok_or(Error::AgentBus { reason: AgentBusRejection::GrantDenied })?;
        let changed = diesel::query_dsl::methods::FilterDsl::filter(
            diesel::insert_into(bus_principals::table)
                .values((
                    bus_principals::id.eq(run_id),
                    bus_principals::kind.eq(AGENT_RUN_KIND),
                    bus_principals::run_id.eq(Some(run_id)),
                    bus_principals::owner_instance.eq(Some(&row.owner_instance_id)),
                    bus_principals::owner_fence.eq(fence),
                    bus_principals::created_at_ms.eq(row.created_at_ms),
                ))
                .on_conflict(bus_principals::id)
                .do_update()
                .set((
                    bus_principals::owner_instance.eq(Some(&row.owner_instance_id)),
                    bus_principals::owner_fence.eq(fence),
                    bus_principals::retired_at_ms.eq::<Option<i64>>(None),
                )),
            bus_principals::kind.eq(AGENT_RUN_KIND).and(bus_principals::run_id.eq(run_id)),
        )
        .execute(connection)
        .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        if changed != BOUND_RUN_ROWS {
            return Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied });
        }
        let created_at_ms = bus_principals::table
            .find(run_id)
            .filter(
                bus_principals::kind
                    .eq(AGENT_RUN_KIND)
                    .and(bus_principals::retired_at_ms.is_null()),
            )
            .select(bus_principals::created_at_ms)
            .first::<i64>(connection)
            .optional()
            .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        if let Some(created_at_ms) = created_at_ms {
            diesel::insert_into(bus_mailboxes::table)
                .values((
                    bus_mailboxes::principal_id.eq(run_id),
                    bus_mailboxes::mode.eq(ACCEPT_MODE),
                    bus_mailboxes::pending_cap.eq(GUI_MAILBOX_PENDING_CAP),
                    bus_mailboxes::changed_at_ms.eq(created_at_ms),
                ))
                .on_conflict(bus_mailboxes::principal_id)
                .do_nothing()
                .execute(connection)
                .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        }
        let resume_session_id = agent_runs::table
            .find(run_id)
            .select(agent_runs::resume_session_id)
            .first::<Option<String>>(connection)
            .optional()
            .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        if let Some(Some(resume_session_id)) = resume_session_id {
            diesel::update(
                bus_principals::table.filter(
                    bus_principals::run_id
                        .eq(run_id)
                        .and(bus_principals::kind.eq(AGENT_SESSION_KIND))
                        .and(bus_principals::retired_at_ms.is_null())
                        .and(bus_principals::session_id.eq(resume_session_id)),
                ),
            )
            .set((
                bus_principals::owner_instance.eq(Some(&row.owner_instance_id)),
                bus_principals::owner_fence.eq(fence),
            ))
            .execute(connection)
            .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        }
        Ok(StoredBusRunPrincipal {
            principal_id: run_id.to_owned(),
            owner_instance: row.owner_instance_id,
        })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSendContext {
    pub sender_kind: String,
    pub sender_run_group: Option<String>,
    pub thread_kind: String,
    pub parent_hops: Option<u32>,
    pub recent_sends: u32,
    pub existing: Option<StoredBusExisting>,
    pub recipients: Vec<StoredBusRecipientContext>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusExisting {
    pub outcome: StoredBusSendOutcome,
    pub thread_id: String,
    pub kind: BusMessageKind,
    pub body: String,
    pub parent_message_id: Option<String>,
    pub recipient_ids: Vec<String>,
}

pub enum StoredBusSendDecision {
    Existing(StoredBusSendOutcome),
    Send(StoredBusSend),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRecipientContext {
    pub principal_id: String,
    pub kind: String,
    pub run_group: Option<String>,
    pub mailbox_mode: Option<String>,
    pub pending_cap: Option<u32>,
    pub queued: u32,
    pub granted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusPageRow {
    pub delivery_id: String,
    pub message_id: String,
    pub thread_id: String,
    pub sender_id: String,
    pub kind: BusMessageKind,
    pub state: String,
    pub sent_at_ms: i64,
    pub seq: i64,
}

#[derive(Queryable)]
struct ClaimTimeRow {
    claimed_at_ms: Option<i64>,
    leased_until_ms: Option<i64>,
    attempts: i64,
}

#[derive(Queryable)]
struct OwnerRow {
    owner_instance: Option<String>,
    owner_fence: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = bus_messages)]
struct MessageKey {
    id: String,
    seq: i64,
    thread_id: String,
    kind: String,
    body: String,
    body_digest: String,
    parent_message_id: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = bus_messages)]
#[diesel(treat_none_as_default_value = false)]
struct NewBusMessage<'a> {
    id: &'a str,
    thread_id: &'a str,
    sender_id: &'a str,
    provenance: &'a str,
    kind: &'a str,
    body: &'a str,
    body_digest: &'a str,
    idempotency_key: &'a str,
    parent_message_id: Option<&'a str>,
    hop_count: i64,
    sent_at_ms: i64,
}

#[derive(Queryable)]
struct ClaimRow {
    delivery_id: String,
    message_id: String,
    seq: i64,
    thread_id: String,
    sender_id: String,
    provenance: String,
    kind: String,
    body: String,
    sent_at_ms: i64,
    recipient_id: String,
    attempts: i64,
    claim_generation: i64,
}

#[derive(Queryable)]
struct PrincipalContextRow {
    kind: String,
    run_group_id: Option<String>,
}

#[derive(Queryable)]
struct ThreadContextRow {
    kind: String,
    repository_id: Option<String>,
}

#[derive(Queryable)]
struct ExistingRow {
    id: String,
    seq: i64,
    thread_id: String,
    kind: String,
    body: String,
    parent_message_id: Option<String>,
}

#[derive(Queryable)]
struct RetentionReceiptRow {
    recipient_id: String,
    state: String,
    acked_at_ms: Option<i64>,
}

#[derive(Queryable)]
struct RetentionMessageReceiptRow {
    sent_at_ms: i64,
    seq: i64,
    state: String,
    acked_at_ms: Option<i64>,
}

#[derive(Queryable)]
struct RetentionDeliveryRow {
    id: String,
    recipient_id: String,
    state: String,
    acked_at_ms: Option<i64>,
}

#[derive(Queryable)]
struct RetentionCursorRow {
    sent_at_ms: i64,
    seq: i64,
}

#[derive(Queryable)]
struct RetentionCandidateRow {
    id: String,
    sent_at_ms: i64,
    seq: i64,
}

#[derive(Queryable)]
struct RetentionCycleRow {
    sent_at_ms: i64,
    seq: i64,
    high_water_sent_at_ms: Option<i64>,
    high_water_seq: Option<i64>,
    receipt_message_id: Option<String>,
    receipt_id: Option<String>,
    receipt_phase: Option<String>,
    receipt_eligible: i32,
}

#[derive(AsChangeset)]
#[diesel(table_name = bus_retention_cursor)]
#[diesel(treat_none_as_null = true)]
struct RetentionCursorChanges<'a> {
    sent_at_ms: i64,
    seq: i64,
    high_water_sent_at_ms: Option<i64>,
    high_water_seq: Option<i64>,
    receipt_message_id: Option<&'a str>,
    receipt_id: Option<&'a str>,
    receipt_phase: Option<&'a str>,
    receipt_eligible: i32,
}

pub(crate) fn run_bus_page(
    connection: &mut SqliteConnection,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let (page_deliveries, page_messages, page_principals, page_runs) = diesel::alias!(
        bus_deliveries as page_deliveries,
        bus_messages as page_messages,
        bus_principals as page_principals,
        agent_runs as page_runs
    );
    let page_sequences = page_deliveries
        .inner_join(
            page_messages.on(page_messages
                .field(bus_messages::id)
                .eq(page_deliveries.field(bus_deliveries::message_id))),
        )
        .inner_join(
            page_principals.on(page_principals
                .field(bus_principals::id)
                .eq(page_deliveries.field(bus_deliveries::recipient_id))),
        )
        .inner_join(
            page_runs.on(page_runs
                .field(agent_runs::run_id)
                .nullable()
                .eq(page_principals.field(bus_principals::run_id))),
        )
        .filter(
            page_runs
                .field(agent_runs::run_id)
                .eq(run_id)
                .and(page_runs.field(agent_runs::state).eq(RUN_RUNNING))
                .and(page_runs.field(agent_runs::owner_instance_id).eq(owner_instance))
                .and(page_runs.field(agent_runs::lease_fence).eq(Some(fence)))
                .and(
                    page_principals
                        .field(bus_principals::owner_instance)
                        .eq(page_runs.field(agent_runs::owner_instance_id)),
                )
                .and(
                    page_principals
                        .field(bus_principals::owner_fence)
                        .nullable()
                        .eq(page_runs.field(agent_runs::lease_fence)),
                )
                .and(page_principals.field(bus_principals::retired_at_ms).is_null())
                .and(
                    page_principals
                        .field(bus_principals::kind)
                        .eq(AGENT_RUN_KIND)
                        .and(
                            page_principals
                                .field(bus_principals::id)
                                .eq(page_runs.field(agent_runs::run_id)),
                        )
                        .or(page_principals
                            .field(bus_principals::kind)
                            .eq(AGENT_SESSION_KIND)
                            .and(
                                page_principals
                                    .field(bus_principals::session_id)
                                    .eq(page_runs.field(agent_runs::resume_session_id)),
                            )),
                ),
        )
        .filter(
            page_messages
                .field(bus_messages::seq)
                .gt(after_seq)
                .and(page_deliveries.field(bus_deliveries::state).ne(STATE_HELD)),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(page_messages.field(bus_messages::id).nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select(page_messages.field(bus_messages::seq))
        .distinct()
        .order(page_messages.field(bus_messages::seq).asc())
        .limit(i64::from(limit));
    let rows = bus_deliveries::table
        .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
        .inner_join(bus_principals::table.on(bus_principals::id.eq(bus_deliveries::recipient_id)))
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            agent_runs::run_id
                .eq(run_id)
                .and(agent_runs::state.eq(RUN_RUNNING))
                .and(agent_runs::owner_instance_id.eq(owner_instance))
                .and(agent_runs::lease_fence.eq(Some(fence)))
                .and(bus_principals::owner_instance.eq(agent_runs::owner_instance_id))
                .and(bus_principals::owner_fence.nullable().eq(agent_runs::lease_fence))
                .and(bus_principals::retired_at_ms.is_null())
                .and(
                    bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_KIND)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                ),
        )
        .filter(bus_messages::seq.gt(after_seq).and(bus_deliveries::state.ne(STATE_HELD)))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .filter(bus_messages::seq.eq_any(page_sequences))
        .select((
            bus_deliveries::id,
            bus_messages::id,
            bus_messages::thread_id,
            bus_messages::sender_id,
            bus_messages::kind,
            bus_deliveries::state,
            bus_deliveries::acked_at_ms,
            bus_messages::sent_at_ms,
            bus_messages::seq,
        ))
        .order((bus_messages::seq.asc(), bus_deliveries::id.asc()))
        .load::<PageRow>(connection)
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    rows.into_iter().map(stored_page_row).collect()
}

pub(crate) fn run_inbox_delivery_recipient(
    connection: &mut SqliteConnection,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    delivery_id: &str,
) -> Result<String> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    bus_deliveries::table
        .inner_join(bus_principals::table.on(bus_principals::id.eq(bus_deliveries::recipient_id)))
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_deliveries::id
                .eq(delivery_id)
                .and(agent_runs::run_id.eq(run_id))
                .and(agent_runs::state.eq(RUN_RUNNING))
                .and(agent_runs::owner_instance_id.eq(owner_instance))
                .and(agent_runs::lease_fence.eq(Some(fence)))
                .and(bus_principals::owner_instance.eq(agent_runs::owner_instance_id))
                .and(bus_principals::owner_fence.nullable().eq(agent_runs::lease_fence))
                .and(bus_principals::retired_at_ms.is_null())
                .and(
                    bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_KIND)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                ),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_deliveries::message_id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select(bus_principals::id)
        .get_result::<String>(connection)
        .optional()
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
}

pub(crate) fn current_session_run_id(
    connection: &mut SqliteConnection,
    recipient_id: &str,
) -> Result<Option<String>> {
    bus_principals::table
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_principals::id
                .eq(recipient_id)
                .and(bus_principals::kind.eq(AGENT_SESSION_KIND))
                .and(bus_principals::session_id.eq(agent_runs::resume_session_id))
                .and(bus_principals::retired_at_ms.is_null())
                .and(agent_runs::state.ne_all([RUN_COMPLETED, RUN_FAILED, RUN_CANCELLED])),
        )
        .select(bus_principals::run_id)
        .get_result::<Option<String>>(connection)
        .optional()
        .map(|row| row.flatten())
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

#[derive(Queryable)]
struct RefusalRow {
    recipient_id: String,
    refusal_reason: Option<String>,
}

fn refusal_receipts(
    connection: &mut SqliteConnection,
    message_id: &str,
) -> Result<Vec<StoredBusRefusalReceipt>> {
    let rows = bus_deliveries::table
        .filter(
            bus_deliveries::message_id.eq(message_id).and(bus_deliveries::state.eq(STATE_REFUSED)),
        )
        .select((bus_deliveries::recipient_id, bus_deliveries::refusal_reason))
        .order(bus_deliveries::recipient_id.asc())
        .load::<RefusalRow>(connection)
        .map_err(sql_err(SEND_OPERATION, SQL_DATABASE_SUBJECT))?;
    rows.into_iter()
        .map(|row| {
            let kind = match row.refusal_reason.as_deref() {
                Some(MAILBOX_REFUSAL_REASON) => StoredBusRefusalKind::MailboxRefused,
                Some(RETIRED_RECIPIENT_REASON) => StoredBusRefusalKind::RecipientRetired,
                _ => return Err(bus_storage_error("unrecognized bus refusal reason")),
            };
            Ok(StoredBusRefusalReceipt { recipient: row.recipient_id, kind })
        })
        .collect()
}

fn ensure_bus_message_available(
    connection: &mut SqliteConnection,
    message_id: &str,
    operation: &'static str,
) -> Result<()> {
    let count: i64 = bus_retention_cursor::table
        .filter(
            bus_retention_cursor::receipt_message_id
                .eq(message_id)
                .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
        )
        .count()
        .get_result(connection)
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if count != 0 {
        return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
    }
    Ok(())
}

#[derive(Queryable)]
struct PageRow {
    delivery_id: String,
    message_id: String,
    thread_id: String,
    sender_id: String,
    kind: String,
    state: String,
    acked_at_ms: Option<i64>,
    sent_at_ms: i64,
    seq: i64,
}

pub(crate) fn insert_bus_outbox(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    write_transaction(connection, SEND_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        insert_bus_outbox_in_transaction(connection, send)
    })
}

fn insert_bus_outbox_in_transaction(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    if send.body.len() > BUS_MESSAGE_MAX_BODY_BYTES {
        return Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge });
    }
    if let Some(parent_message_id) = &send.parent_message_id {
        ensure_bus_message_available(connection, &parent_message_id.0, SEND_OPERATION)?;
    }
    let outcome = (|| -> core::result::Result<StoredBusSendOutcome, SqlTransactionError> {
        let digest = digest(&send);
        let existing = bus_messages::table
            .filter(
                bus_messages::sender_id
                    .eq(&send.sender_id)
                    .and(bus_messages::idempotency_key.eq(&send.idempotency_key)),
            )
            .select(MessageKey::as_select())
            .get_result::<MessageKey>(connection)
            .optional()?;
        if let Some(message) = existing {
            ensure_bus_message_available(connection, &message.id, SEND_OPERATION)
                .map_err(SqlTransactionError::Domain)?;
            if message.thread_id != send.thread_id.0
                || message.kind != message_kind(&send.kind)
                || message.body != send.body
                || message.body_digest != digest
                || message.parent_message_id != send.parent_message_id.map(|id| id.0)
            {
                return Err(
                    Error::AgentBus { reason: AgentBusRejection::DuplicateKeyConflict }.into()
                );
            }
            return Ok(StoredBusSendOutcome {
                refusals: refusal_receipts(connection, &message.id)
                    .map_err(SqlTransactionError::Domain)?,
                message_id: BusMessageId(message.id),
                seq: message.seq,
                duplicate: true,
            });
        }
        diesel::insert_into(bus_messages::table)
            .values(NewBusMessage {
                id: &send.id.0,
                thread_id: &send.thread_id.0,
                sender_id: &send.sender_id,
                provenance: provenance(&send.provenance),
                kind: message_kind(&send.kind),
                body: &send.body,
                body_digest: &digest,
                idempotency_key: &send.idempotency_key,
                parent_message_id: send.parent_message_id.as_ref().map(|id| id.0.as_str()),
                hop_count: i64::from(send.hop_count),
                sent_at_ms: send.sent_at_ms,
            })
            .execute(connection)?;
        let row = bus_messages::table
            .filter(bus_messages::id.eq(&send.id.0))
            .select(MessageKey::as_select())
            .get_result::<MessageKey>(connection)?;
        let distinct_recipients: BTreeSet<&str> =
            send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
        for recipient_id in distinct_recipients {
            let recipient =
                send.recipients.iter().find(|row| row.principal_id == recipient_id).ok_or_else(
                    || {
                        SqlTransactionError::Domain(bus_storage_error(
                            "recipient disappeared during outbox insert",
                        ))
                    },
                )?;
            diesel::insert_into(bus_deliveries::table)
                .values((
                    bus_deliveries::id.eq(new_id().map_err(SqlTransactionError::Domain)?),
                    bus_deliveries::message_id.eq(&send.id.0),
                    bus_deliveries::message_seq.eq(row.seq),
                    bus_deliveries::recipient_id.eq(&recipient.principal_id),
                    bus_deliveries::state.eq(&recipient.state),
                    bus_deliveries::refusal_reason.eq(&recipient.refusal_reason),
                ))
                .execute(connection)?;
        }
        Ok(StoredBusSendOutcome {
            message_id: BusMessageId(row.id),
            seq: row.seq,
            duplicate: false,
            refusals: refusal_receipts(connection, &send.id.0)
                .map_err(SqlTransactionError::Domain)?,
        })
    })();
    unwrap_transaction(SEND_OPERATION, SQL_DATABASE_SUBJECT, outcome)
}

pub(crate) fn claim_bus_delivery(
    connection: &mut SqliteConnection,
    claim: StoredBusClaim,
    clock: &dyn BusClock,
) -> Result<Option<StoredBusDelivery>> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, CLAIM_OPERATION, |connection| {
        if claim.lease_ms == 0 {
            return Err(bus_storage_error(INVALID_TIMESTAMP).into());
        }
        let lease_ms =
            i64::try_from(claim.lease_ms).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let leased_until_ms =
            now_ms.checked_add(lease_ms).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let owner = bus_principals::table
            .left_join(
                agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)),
            )
            .filter(
                bus_principals::id
                    .eq(&claim.recipient_id)
                    .and(bus_principals::retired_at_ms.is_null())
                    .and(
                        bus_principals::kind.ne(AGENT_SESSION_KIND).or(agent_runs::state
                            .eq(RUN_RUNNING)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))
                            .and(bus_principals::owner_instance.eq(agent_runs::owner_instance_id))
                            .and(
                                bus_principals::owner_fence.nullable().eq(agent_runs::lease_fence),
                            )),
                    ),
            )
            .select((bus_principals::owner_instance, bus_principals::owner_fence))
            .get_result::<OwnerRow>(connection)
            .optional()?;
        let expected_fence =
            i64::try_from(claim.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        if !matches!(owner, Some(OwnerRow { owner_instance: Some(ref owner_instance), owner_fence }) if owner_instance == &claim.owner_instance && owner_fence == expected_fence)
        {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        expire_in_transaction(connection, now_ms, BUS_CLAIM_EXPIRY_BATCH_SIZE)?;
        let query = bus_deliveries::table
            .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
            .filter(bus_deliveries::recipient_id.eq(&claim.recipient_id))
            .filter(
                bus_deliveries::state.eq(STATE_PENDING).or(bus_deliveries::state
                    .eq(STATE_LEASED)
                    .and(bus_deliveries::leased_until_ms.le(now_ms))
                    .and(bus_deliveries::attempts.lt(i64::from(BUS_DELIVERY_MAX_ATTEMPTS)))),
            )
            .filter(diesel::dsl::not(diesel::dsl::exists(
                bus_retention_cursor::table.filter(
                    bus_retention_cursor::receipt_message_id
                        .eq(bus_messages::id.nullable())
                        .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
                ),
            )))
            .into_boxed();
        let query = if let Some(delivery_id) = &claim.delivery_id {
            query.filter(bus_deliveries::id.eq(delivery_id))
        } else {
            query
        };
        let row = query
            .select((
                bus_deliveries::id,
                bus_messages::id,
                bus_messages::seq,
                bus_messages::thread_id,
                bus_messages::sender_id,
                bus_messages::provenance,
                bus_messages::kind,
                bus_messages::body,
                bus_messages::sent_at_ms,
                bus_deliveries::recipient_id,
                bus_deliveries::attempts,
                bus_deliveries::claim_generation,
            ))
            .order(bus_deliveries::message_seq.asc())
            .get_result::<ClaimRow>(connection)
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let generation = row
            .claim_generation
            .checked_add(ONE)
            .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let attempts =
            row.attempts.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        diesel::update(bus_deliveries::table.find(&row.delivery_id))
            .set((
                bus_deliveries::state.eq(STATE_LEASED),
                bus_deliveries::attempts.eq(attempts),
                bus_deliveries::claim_generation.eq(generation),
                bus_deliveries::lease_owner.eq(Some(&claim.owner_instance)),
                bus_deliveries::lease_fence.eq(Some(expected_fence)),
                bus_deliveries::claimed_at_ms.eq(Some(now_ms)),
                bus_deliveries::leased_until_ms.eq(Some(leased_until_ms)),
            ))
            .execute(connection)?;
        Ok(Some(StoredBusDelivery {
            delivery_id: row.delivery_id,
            seq: row.seq,
            message_id: BusMessageId(row.message_id),
            thread_id: BusThreadId(row.thread_id),
            sender_id: row.sender_id,
            provenance: parse_provenance(&row.provenance).map_err(SqlTransactionError::Domain)?,
            kind: parse_kind(&row.kind).map_err(SqlTransactionError::Domain)?,
            body: row.body,
            sent_at_ms: row.sent_at_ms,
            recipient_id: row.recipient_id,
            state: STATE_LEASED.to_owned(),
            attempts: u32::try_from(attempts).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            claim_generation: u64::try_from(generation)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            leased_until_ms: Some(leased_until_ms),
        }))
    })
}

pub(crate) fn ack_bus_delivery(
    connection: &mut SqliteConnection,
    ack: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, ACK_OPERATION, |connection| {
        let stored = leased_delivery(connection, &ack)?;
        check_claim_time(&stored, now_ms)?;
        let fence = i64::try_from(ack.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(ack.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let changed = diesel::update(
            bus_deliveries::table
                .find(&ack.delivery_id)
                .filter(bus_deliveries::recipient_id.eq(&ack.recipient_id))
                .filter(bus_deliveries::state.eq(STATE_LEASED))
                .filter(bus_deliveries::lease_owner.eq(&ack.owner_instance))
                .filter(bus_deliveries::lease_fence.eq(Some(fence)))
                .filter(bus_deliveries::claim_generation.eq(generation))
                .filter(bus_deliveries::leased_until_ms.gt(now_ms)),
        )
        .set((
            bus_deliveries::state.eq(STATE_ACKED),
            bus_deliveries::acked_at_ms.eq(Some(now_ms)),
            bus_deliveries::lease_owner.eq::<Option<&str>>(None),
            bus_deliveries::lease_fence.eq::<Option<i64>>(None),
            bus_deliveries::leased_until_ms.eq::<Option<i64>>(None),
        ))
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
    clock_transaction(connection, now_ms, RELEASE_OPERATION, |connection| {
        let stored = leased_delivery(connection, &release)?;
        check_claim_time(&stored, now_ms)?;
        let fence =
            i64::try_from(release.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(release.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let state = if stored.attempts >= i64::from(BUS_DELIVERY_MAX_ATTEMPTS) {
            STATE_DEAD
        } else {
            STATE_PENDING
        };
        let changed = diesel::update(
            bus_deliveries::table
                .find(&release.delivery_id)
                .filter(bus_deliveries::recipient_id.eq(&release.recipient_id))
                .filter(bus_deliveries::state.eq(STATE_LEASED))
                .filter(bus_deliveries::lease_owner.eq(&release.owner_instance))
                .filter(bus_deliveries::lease_fence.eq(Some(fence)))
                .filter(bus_deliveries::claim_generation.eq(generation))
                .filter(bus_deliveries::leased_until_ms.gt(now_ms)),
        )
        .set((
            bus_deliveries::state.eq(state),
            bus_deliveries::lease_owner.eq::<Option<&str>>(None),
            bus_deliveries::lease_fence.eq::<Option<i64>>(None),
            bus_deliveries::claimed_at_ms.eq::<Option<i64>>(None),
            bus_deliveries::leased_until_ms.eq::<Option<i64>>(None),
        ))
        .execute(connection)?;
        if changed != 1 {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        Ok(())
    })
}

fn clock_transaction<T>(
    connection: &mut SqliteConnection,
    now_ms: i64,
    operation: &'static str,
    action: impl FnOnce(&mut SqliteConnection) -> core::result::Result<T, SqlTransactionError>,
) -> Result<T> {
    let outcome = immediate_transaction::<_, SqlTransactionError, _>(connection, |connection| {
        advance_clock(connection, now_ms)?;
        match connection.transaction::<T, SqlTransactionError, _>(action) {
            Ok(value) => Ok(Ok(value)),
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
    let fence = i64::try_from(receipt.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let generation = i64::try_from(receipt.claim_generation)
        .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let row = bus_deliveries::table
        .inner_join(bus_principals::table.on(bus_principals::id.eq(bus_deliveries::recipient_id)))
        .left_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_deliveries::id
                .eq(&receipt.delivery_id)
                .and(bus_deliveries::recipient_id.eq(&receipt.recipient_id))
                .and(bus_deliveries::state.eq(STATE_LEASED))
                .and(bus_deliveries::lease_owner.eq(&receipt.owner_instance))
                .and(bus_deliveries::lease_fence.eq(Some(fence)))
                .and(bus_deliveries::claim_generation.eq(generation))
                .and(bus_principals::owner_instance.eq(Some(&receipt.owner_instance)))
                .and(bus_principals::owner_fence.eq(fence))
                .and(bus_principals::retired_at_ms.is_null())
                .and(
                    bus_principals::kind.ne(AGENT_SESSION_KIND).or(agent_runs::state
                        .eq(RUN_RUNNING)
                        .and(bus_principals::session_id.eq(agent_runs::resume_session_id))
                        .and(bus_principals::owner_instance.eq(agent_runs::owner_instance_id))
                        .and(bus_principals::owner_fence.nullable().eq(agent_runs::lease_fence))),
                ),
        )
        .select((
            bus_deliveries::claimed_at_ms,
            bus_deliveries::leased_until_ms,
            bus_deliveries::attempts,
        ))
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
    let last_seen_ms = bus_clock_state::table
        .find(CLOCK_SINGLETON)
        .select(bus_clock_state::last_seen_ms)
        .get_result::<i64>(connection)?;
    if now_ms < last_seen_ms {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression }.into());
    }
    diesel::update(bus_clock_state::table.find(CLOCK_SINGLETON))
        .set(bus_clock_state::last_seen_ms.eq(now_ms))
        .execute(connection)?;
    Ok(())
}

pub(crate) fn expire_bus_leases(
    connection: &mut SqliteConnection,
    batch_limit: u32,
    clock: &dyn BusClock,
) -> Result<u32> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, EXPIRE_OPERATION, |connection| {
        expire_in_transaction(connection, now_ms, batch_limit)
    })
}

pub(crate) fn send_context(
    connection: &mut SqliteConnection,
    request: &StoredBusSendRequest,
) -> Result<StoredBusSendContext> {
    let StoredBusSendRequest {
        sender_id,
        thread_id,
        recipient_ids,
        parent_id,
        idempotency_key,
        window_start_ms,
        now_ms,
    } = request;
    let sender = bus_principals::table
        .left_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(bus_principals::id.eq(sender_id).and(bus_principals::retired_at_ms.is_null()))
        .select((bus_principals::kind, agent_runs::run_group_id.nullable()))
        .get_result::<PrincipalContextRow>(connection)
        .optional()
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })?;
    let thread = bus_threads::table
        .find(thread_id)
        .filter(bus_threads::closed_at_ms.is_null())
        .select((bus_threads::kind, bus_threads::repository_id))
        .get_result::<ThreadContextRow>(connection)
        .optional()
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownThread })?;
    let parent_hops = match parent_id.as_deref() {
        Some(parent_id) => {
            ensure_bus_message_available(connection, parent_id, CONTEXT_OPERATION)?;
            let hop_count = bus_messages::table
                .filter(bus_messages::id.eq(parent_id).and(bus_messages::thread_id.eq(thread_id)))
                .select(bus_messages::hop_count)
                .get_result::<i64>(connection)
                .optional()
                .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
                .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
            Some(u32::try_from(hop_count).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        }
        None => None,
    };
    let count: i64 = bus_messages::table
        .filter(
            bus_messages::sender_id
                .eq(sender_id)
                .and(bus_messages::sent_at_ms.ge(*window_start_ms))
                .and(bus_messages::sent_at_ms.le(*now_ms)),
        )
        .count()
        .get_result(connection)
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let existing = bus_messages::table
        .filter(
            bus_messages::sender_id
                .eq(sender_id)
                .and(bus_messages::idempotency_key.eq(idempotency_key)),
        )
        .select((
            bus_messages::id,
            bus_messages::seq,
            bus_messages::thread_id,
            bus_messages::kind,
            bus_messages::body,
            bus_messages::parent_message_id,
        ))
        .get_result::<ExistingRow>(connection)
        .optional()
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let existing = match existing {
        Some(row) => {
            ensure_bus_message_available(connection, &row.id, CONTEXT_OPERATION)?;
            let recipients = bus_deliveries::table
                .filter(bus_deliveries::message_id.eq(&row.id))
                .select(bus_deliveries::recipient_id)
                .order(bus_deliveries::recipient_id.asc())
                .load::<String>(connection)
                .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
            Some(StoredBusExisting {
                outcome: StoredBusSendOutcome {
                    refusals: refusal_receipts(connection, &row.id)?,
                    message_id: BusMessageId(row.id),
                    seq: row.seq,
                    duplicate: true,
                },
                thread_id: row.thread_id,
                kind: parse_kind(&row.kind)?,
                body: row.body,
                parent_message_id: row.parent_message_id,
                recipient_ids: recipients,
            })
        }
        None => None,
    };
    if existing.is_some() {
        return Ok(StoredBusSendContext {
            sender_kind: sender.kind,
            sender_run_group: sender.run_group_id,
            thread_kind: thread.kind,
            parent_hops,
            recent_sends: u32::try_from(count).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            existing,
            recipients: Vec::new(),
        });
    }
    let mut recipients = Vec::with_capacity(recipient_ids.len());
    for recipient_id in recipient_ids {
        let (
            recipient_kind,
            run_group_id,
            mode,
            pending_cap,
            principal_repository_id,
            run_repository_id,
        ) =
            bus_principals::table
                .left_join(
                    agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)),
                )
                .left_join(
                    bus_mailboxes::table.on(bus_mailboxes::principal_id.eq(bus_principals::id)),
                )
                .filter(
                    bus_principals::id
                        .eq(recipient_id)
                        .and(bus_principals::retired_at_ms.is_null()),
                )
                .select((
                    bus_principals::kind,
                    agent_runs::run_group_id.nullable(),
                    bus_mailboxes::mode.nullable(),
                    bus_mailboxes::pending_cap.nullable(),
                    bus_principals::repository_id,
                    agent_runs::repository_id.nullable(),
                ))
                .get_result::<(
                    String,
                    Option<String>,
                    Option<String>,
                    Option<i64>,
                    Option<String>,
                    Option<String>,
                )>(connection)
                .optional()
                .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
                .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })?;
        let queued: i64 =
            bus_deliveries::table
                .filter(
                    bus_deliveries::recipient_id.eq(recipient_id).and(
                        bus_deliveries::state.eq_any([STATE_PENDING, STATE_HELD, STATE_LEASED]),
                    ),
                )
                .count()
                .get_result(connection)
                .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
        let grants = bus_grants::table
            .filter(
                bus_grants::sender_id
                    .eq(sender_id)
                    .and(bus_grants::recipient_id.eq(recipient_id))
                    .and(
                        bus_grants::expires_at_ms
                            .is_null()
                            .or(bus_grants::expires_at_ms.gt(*now_ms)),
                    ),
            )
            .select((bus_grants::scope_kind, bus_grants::scope_id))
            .load::<(String, String)>(connection)
            .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
        let repository_id = principal_repository_id.as_ref().or(run_repository_id.as_ref());
        let granted = grants.iter().any(|(scope_kind, scope_id)| match scope_kind.as_str() {
            HUMAN_KIND => sender.kind == HUMAN_KIND,
            THREAD_SCOPE => scope_id == thread_id,
            REPOSITORY_SCOPE => {
                thread.repository_id.as_ref() == Some(scope_id) && repository_id == Some(scope_id)
            }
            RUN_GROUP_SCOPE => {
                sender.run_group_id.as_ref() == Some(scope_id)
                    && run_group_id.as_ref() == Some(scope_id)
            }
            _ => false,
        });
        recipients.push(StoredBusRecipientContext {
            principal_id: recipient_id.clone(),
            kind: recipient_kind,
            run_group: run_group_id,
            mailbox_mode: mode,
            pending_cap: pending_cap
                .map(|value| u32::try_from(value).map_err(|_| bus_storage_error(INVALID_TIMESTAMP)))
                .transpose()?,
            queued: u32::try_from(queued).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            granted,
        });
    }
    Ok(StoredBusSendContext {
        sender_kind: sender.kind,
        sender_run_group: sender.run_group_id,
        thread_kind: thread.kind,
        parent_hops,
        recent_sends: u32::try_from(count).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
        existing,
        recipients,
    })
}

pub(crate) fn send_validated<F>(
    connection: &mut SqliteConnection,
    request: &StoredBusSendRequest,
    decide: F,
) -> Result<StoredBusSendOutcome>
where
    F: FnOnce(StoredBusSendContext) -> Result<StoredBusSendDecision>,
{
    write_transaction(connection, SEND_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let context = send_context(connection, request)?;
        match decide(context)? {
            StoredBusSendDecision::Existing(outcome) => Ok(outcome),
            StoredBusSendDecision::Send(send) => insert_bus_outbox_in_transaction(connection, send),
        }
    })
}

pub(crate) fn bus_page(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    load_bus_page(connection, recipient_id, after_seq, limit, false)
}

pub(crate) fn pending_bus_delivery_sequences(
    connection: &mut SqliteConnection,
    recipient_id: &str,
) -> Result<Vec<i64>> {
    bus_deliveries::table
        .filter(bus_deliveries::state.eq(STATE_PENDING))
        .filter(
            bus_deliveries::recipient_id.eq(recipient_id).or(diesel::dsl::exists(
                bus_principals::table
                    .inner_join(
                        agent_runs::table
                            .on(agent_runs::run_id.nullable().eq(bus_principals::run_id)),
                    )
                    .filter(
                        bus_principals::id
                            .eq(bus_deliveries::recipient_id)
                            .and(bus_principals::kind.eq(AGENT_SESSION_KIND))
                            .and(bus_principals::run_id.eq(recipient_id))
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))
                            .and(bus_principals::retired_at_ms.is_null()),
                    ),
            )),
        )
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_deliveries::message_id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .select(bus_deliveries::message_seq)
        .order(bus_deliveries::message_seq.asc())
        .load(connection)
        .map_err(sql_err(PENDING_OPERATION, SQL_DATABASE_SUBJECT))
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct StoredBusReceiptState {
    pub state: String,
    pub deliveries: i64,
    pub claim_generation: Option<i64>,
    pub claimed_at_ms: Option<i64>,
    pub acked_at_ms: Option<i64>,
}

pub(crate) fn gui_receipt_states(
    connection: &mut SqliteConnection,
    human_id: &str,
) -> Result<Vec<StoredBusReceiptState>> {
    bus_deliveries::table
        .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
        .filter(bus_messages::sender_id.eq(human_id).or(bus_deliveries::recipient_id.eq(human_id)))
        .group_by(bus_deliveries::state)
        .select((
            bus_deliveries::state,
            diesel::dsl::count_star(),
            diesel::dsl::max(bus_deliveries::claim_generation),
            diesel::dsl::max(bus_deliveries::claimed_at_ms),
            diesel::dsl::max(bus_deliveries::acked_at_ms),
        ))
        .order(bus_deliveries::state.asc())
        .load(connection)
        .map_err(sql_err(RECEIPT_STATE_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn held_bus_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    require_human(connection, human_id)?;
    load_bus_page(connection, recipient_id, after_seq, limit, true)
}

pub(crate) fn held_run_bus_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    write_transaction(connection, PAGE_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        require_human(connection, human_id)?;
        require_run_mailbox(connection, run_id, recipient_id)?;
        load_bus_page(connection, recipient_id, after_seq, limit, true)
    })
}

fn require_run_mailbox(
    connection: &mut SqliteConnection,
    run_id: &str,
    recipient_id: &str,
) -> Result<()> {
    let count: i64 = bus_principals::table
        .inner_join(bus_mailboxes::table.on(bus_mailboxes::principal_id.eq(bus_principals::id)))
        .inner_join(agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)))
        .filter(
            bus_principals::id
                .eq(recipient_id)
                .and(bus_principals::run_id.eq(run_id))
                .and(bus_principals::retired_at_ms.is_null())
                .and(agent_runs::state.ne_all([RUN_COMPLETED, RUN_FAILED, RUN_CANCELLED]))
                .and(
                    bus_principals::kind
                        .eq(AGENT_RUN_KIND)
                        .and(bus_principals::id.eq(agent_runs::run_id))
                        .or(bus_principals::kind
                            .eq(AGENT_SESSION_KIND)
                            .and(bus_principals::session_id.eq(agent_runs::resume_session_id))),
                ),
        )
        .count()
        .get_result(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if count == ONE {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

fn load_bus_page(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
    held_only: bool,
) -> Result<Vec<StoredBusPageRow>> {
    let query = bus_deliveries::table
        .inner_join(bus_messages::table.on(bus_messages::id.eq(bus_deliveries::message_id)))
        .filter(bus_deliveries::recipient_id.eq(recipient_id).and(bus_messages::seq.gt(after_seq)))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            bus_retention_cursor::table.filter(
                bus_retention_cursor::receipt_message_id
                    .eq(bus_messages::id.nullable())
                    .and(bus_retention_cursor::receipt_phase.eq(RETENTION_DELETE_PHASE)),
            ),
        )))
        .into_boxed();
    let query = if held_only {
        query.filter(bus_deliveries::state.eq(STATE_HELD))
    } else {
        query.filter(
            bus_deliveries::state
                .ne(STATE_HELD)
                .or(bus_deliveries::recipient_id.eq(GUI_PRINCIPAL_ID)),
        )
    };
    let rows = query
        .select((
            bus_deliveries::id,
            bus_messages::id,
            bus_messages::thread_id,
            bus_messages::sender_id,
            bus_messages::kind,
            bus_deliveries::state,
            bus_deliveries::acked_at_ms,
            bus_messages::sent_at_ms,
            bus_messages::seq,
        ))
        .order(bus_messages::seq.asc())
        .limit(i64::from(limit))
        .load::<PageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    rows.into_iter().map(stored_page_row).collect()
}

fn stored_page_row(row: PageRow) -> Result<StoredBusPageRow> {
    validate_delivery_receipt(&row.state, row.acked_at_ms, PAGE_OPERATION)?;
    Ok(StoredBusPageRow {
        delivery_id: row.delivery_id,
        message_id: row.message_id,
        thread_id: row.thread_id,
        sender_id: row.sender_id,
        kind: parse_kind(&row.kind)?,
        state: row.state,
        sent_at_ms: row.sent_at_ms,
        seq: row.seq,
    })
}

pub(crate) fn release_held_bus_delivery(
    connection: &mut SqliteConnection,
    human_id: &str,
    delivery_id: &str,
    recipient_id: Option<&str>,
    run_id: Option<&str>,
) -> Result<Option<String>> {
    write_transaction(connection, RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        require_human(connection, human_id)?;
        let recipient_id = match (run_id, recipient_id) {
            (Some(run_id), Some(recipient_id)) => {
                require_run_mailbox(connection, run_id, recipient_id)?;
                recipient_id
            }
            (None, None) => human_id,
            _ => return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }),
        };
        let recipient = bus_deliveries::table
            .find(delivery_id)
            .filter(
                bus_deliveries::state
                    .eq(STATE_HELD)
                    .and(bus_deliveries::recipient_id.eq(recipient_id)),
            )
            .select(bus_deliveries::recipient_id)
            .get_result::<String>(connection)
            .optional()
            .map_err(sql_err(RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT))?;
        if recipient.is_none() {
            return Ok(None);
        }
        let changed = diesel::update(bus_deliveries::table.find(delivery_id).filter(
            bus_deliveries::state.eq(STATE_HELD).and(bus_deliveries::recipient_id.eq(recipient_id)),
        ))
        .set(bus_deliveries::state.eq(STATE_PENDING))
        .execute(connection)
        .map_err(sql_err(RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT))?;
        if changed == 1 {
            Ok(recipient)
        } else {
            Err(bus_storage_error("held delivery changed before release"))
        }
    })
}

fn require_human(connection: &mut SqliteConnection, human_id: &str) -> Result<()> {
    let count: i64 = bus_principals::table
        .find(human_id)
        .filter(bus_principals::kind.eq(HUMAN_KIND).and(bus_principals::retired_at_ms.is_null()))
        .count()
        .get_result(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if count == ONE {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

pub(crate) fn set_bus_mailbox_mode(
    connection: &mut SqliteConnection,
    human_id: &str,
    principal_id: &str,
    mode: &str,
    pending_cap: u32,
    changed_at_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let principal = bus_principals::table
        .find(principal_id)
        .filter(bus_principals::retired_at_ms.is_null())
        .select((
            bus_principals::id,
            mode.into_sql::<Text>(),
            i64::from(pending_cap).into_sql::<BigInt>(),
            changed_at_ms.into_sql::<BigInt>(),
        ));
    let changed = diesel::insert_into(bus_mailboxes::table)
        .values(principal)
        .into_columns((
            bus_mailboxes::principal_id,
            bus_mailboxes::mode,
            bus_mailboxes::pending_cap,
            bus_mailboxes::changed_at_ms,
        ))
        .on_conflict(bus_mailboxes::principal_id)
        .do_update()
        .set((
            bus_mailboxes::mode.eq(mode),
            bus_mailboxes::pending_cap.eq(i64::from(pending_cap)),
            bus_mailboxes::changed_at_ms.eq(changed_at_ms),
            bus_mailboxes::revision.eq(bus_mailboxes::revision + ONE),
        ))
        .execute(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })
    }
}

pub(crate) fn set_run_mailbox_mode(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
    principal_id: &str,
    mode: &str,
    changed_at_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let changed = diesel::update(
        bus_mailboxes::table.find(principal_id).filter(diesel::dsl::exists(
            bus_principals::table
                .inner_join(
                    agent_runs::table.on(agent_runs::run_id.nullable().eq(bus_principals::run_id)),
                )
                .filter(
                    bus_principals::id
                        .eq(bus_mailboxes::principal_id)
                        .and(bus_principals::run_id.eq(run_id))
                        .and(bus_principals::retired_at_ms.is_null())
                        .and(agent_runs::state.ne_all([RUN_COMPLETED, RUN_FAILED, RUN_CANCELLED]))
                        .and(
                            bus_principals::kind
                                .eq(AGENT_RUN_KIND)
                                .and(bus_principals::id.eq(agent_runs::run_id))
                                .or(bus_principals::kind.eq(AGENT_SESSION_KIND).and(
                                    bus_principals::session_id.eq(agent_runs::resume_session_id),
                                )),
                        ),
                ),
        )),
    )
    .set((
        bus_mailboxes::mode.eq(mode),
        bus_mailboxes::changed_at_ms.eq(changed_at_ms),
        bus_mailboxes::revision.eq(bus_mailboxes::revision + ONE),
    ))
    .execute(connection)
    .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == BOUND_RUN_ROWS {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

pub(crate) fn grant_bus_thread(
    connection: &mut SqliteConnection,
    human_id: &str,
    sender_id: &str,
    recipient_id: &str,
    thread_id: &str,
    expires_at_ms: Option<i64>,
) -> Result<()> {
    require_human(connection, human_id)?;
    let sender: i64 = bus_principals::table
        .find(sender_id)
        .filter(bus_principals::retired_at_ms.is_null())
        .count()
        .get_result(connection)
        .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let recipient: i64 = bus_principals::table
        .find(recipient_id)
        .filter(bus_principals::retired_at_ms.is_null())
        .count()
        .get_result(connection)
        .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    if sender != ONE || recipient != ONE {
        return Err(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal });
    }
    let thread: i64 = bus_threads::table
        .find(thread_id)
        .filter(bus_threads::closed_at_ms.is_null())
        .count()
        .get_result(connection)
        .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    if thread != ONE {
        return Err(Error::AgentBus { reason: AgentBusRejection::UnknownThread });
    }
    diesel::insert_into(bus_grants::table)
        .values((
            bus_grants::sender_id.eq(sender_id),
            bus_grants::recipient_id.eq(recipient_id),
            bus_grants::scope_kind.eq(THREAD_SCOPE),
            bus_grants::scope_id.eq(thread_id),
            bus_grants::expires_at_ms.eq(expires_at_ms),
        ))
        .on_conflict((
            bus_grants::sender_id,
            bus_grants::recipient_id,
            bus_grants::scope_kind,
            bus_grants::scope_id,
        ))
        .do_update()
        .set(bus_grants::expires_at_ms.eq(expires_at_ms))
        .execute(connection)
        .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(())
}

pub(crate) fn sweep_bus_retention(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
) -> Result<StoredBusRetentionOutcome> {
    write_transaction(connection, RETENTION_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let cursor = bus_retention_cursor::table
            .find(RETENTION_CURSOR_SINGLETON)
            .select((
                bus_retention_cursor::sent_at_ms,
                bus_retention_cursor::seq,
                bus_retention_cursor::high_water_sent_at_ms,
                bus_retention_cursor::high_water_seq,
                bus_retention_cursor::receipt_message_id,
                bus_retention_cursor::receipt_id,
                bus_retention_cursor::receipt_phase,
                bus_retention_cursor::receipt_eligible,
            ))
            .get_result::<RetentionCycleRow>(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        if cursor.receipt_phase.is_some() {
            return sweep_large_retention_message(connection, cutoff_ms, &cursor);
        }
        if cursor.receipt_message_id.is_some()
            || cursor.receipt_id.is_some()
            || cursor.receipt_eligible != RETENTION_ELIGIBLE
        {
            return Err(retention_cursor_error());
        }
        let mut start = (cursor.sent_at_ms, cursor.seq);
        let mut high_water = match (cursor.high_water_sent_at_ms, cursor.high_water_seq) {
            (Some(sent_at_ms), Some(seq)) => (sent_at_ms, seq),
            (None, None) => {
                start = (RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ);
                match retention_high_water(connection, cutoff_ms)? {
                    Some(high_water) => high_water,
                    None => {
                        return Ok(StoredBusRetentionOutcome {
                            deleted: 0,
                            recipients: Vec::new(),
                        });
                    }
                }
            }
            _ => return Err(retention_cursor_error()),
        };
        let mut candidates = retention_candidates(connection, cutoff_ms, start, high_water)?;
        if candidates.is_empty() {
            start = (RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ);
            high_water = match retention_high_water(connection, cutoff_ms)? {
                Some(high_water) => high_water,
                None => {
                    return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
                }
            };
            candidates = retention_candidates(connection, cutoff_ms, start, high_water)?;
        }
        let Some(last) = candidates.last() else {
            return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
        };
        let limit = i64::from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD);
        let receipts = bus_messages::table
            .inner_join(bus_deliveries::table.on(bus_deliveries::message_id.eq(bus_messages::id)))
            .filter(
                bus_messages::sent_at_ms
                    .gt(start.0)
                    .or(bus_messages::sent_at_ms.eq(start.0).and(bus_messages::seq.gt(start.1))),
            )
            .filter(bus_messages::sent_at_ms.lt(last.sent_at_ms).or(
                bus_messages::sent_at_ms.eq(last.sent_at_ms).and(bus_messages::seq.le(last.seq)),
            ))
            .select((
                bus_messages::sent_at_ms,
                bus_messages::seq,
                bus_deliveries::state,
                bus_deliveries::acked_at_ms,
            ))
            .order((
                bus_messages::sent_at_ms.asc(),
                bus_messages::seq.asc(),
                bus_deliveries::id.asc(),
            ))
            .limit(limit)
            .load::<RetentionMessageReceiptRow>(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let end = if let Some(overflow) = receipts.get(BUS_RETENTION_BATCH_SIZE as usize) {
            match candidates
                .iter()
                .take_while(|candidate| {
                    (candidate.sent_at_ms, candidate.seq) < (overflow.sent_at_ms, overflow.seq)
                })
                .last()
            {
                Some(candidate) => (candidate.sent_at_ms, candidate.seq),
                None => {
                    let first = candidates.first().ok_or_else(retention_cursor_error)?;
                    update_retention_cursor(
                        connection,
                        start,
                        Some(high_water),
                        Some(&first.id),
                        None,
                        Some(RETENTION_SCAN_PHASE),
                        RETENTION_ELIGIBLE,
                    )?;
                    return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
                }
            }
        } else {
            (last.sent_at_ms, last.seq)
        };
        for receipt in receipts.iter().filter(|receipt| (receipt.sent_at_ms, receipt.seq) <= end) {
            validate_delivery_receipt(&receipt.state, receipt.acked_at_ms, RETENTION_OPERATION)?;
        }
        let mut eligible_ids = Vec::new();
        for candidate in
            candidates.iter().filter(|candidate| (candidate.sent_at_ms, candidate.seq) <= end)
        {
            let blocked: bool = diesel::dsl::select(diesel::dsl::exists(
                bus_deliveries::table.filter(bus_deliveries::message_id.eq(&candidate.id)).filter(
                    bus_deliveries::state
                        .eq_any([STATE_PENDING, STATE_HELD, STATE_LEASED, STATE_DEAD])
                        .or(bus_deliveries::state
                            .eq(STATE_ACKED)
                            .and(bus_deliveries::acked_at_ms.ge(cutoff_ms))),
                ),
            ))
            .get_result(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
            if !blocked && !retention_has_children(connection, &candidate.id)? {
                let has_deliveries: bool = diesel::dsl::select(diesel::dsl::exists(
                    bus_deliveries::table.filter(bus_deliveries::message_id.eq(&candidate.id)),
                ))
                .get_result(connection)
                .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
                if has_deliveries {
                    eligible_ids.push(candidate.id.clone());
                }
            }
        }
        let receipts = bus_messages::table
            .inner_join(bus_deliveries::table.on(bus_deliveries::message_id.eq(bus_messages::id)))
            .filter(bus_messages::id.eq_any(&eligible_ids))
            .select((
                bus_deliveries::recipient_id,
                bus_deliveries::state,
                bus_deliveries::acked_at_ms,
            ))
            .limit(limit)
            .load::<RetentionReceiptRow>(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let mut recipients = BTreeSet::new();
        for receipt in receipts {
            validate_delivery_receipt(&receipt.state, receipt.acked_at_ms, RETENTION_OPERATION)?;
            recipients.insert(receipt.recipient_id);
        }
        let changed =
            diesel::delete(bus_messages::table.filter(bus_messages::id.eq_any(&eligible_ids)))
                .execute(connection)
                .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let (next_start, next_high_water) = if end == high_water {
            ((RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ), None)
        } else {
            (end, Some(high_water))
        };
        update_retention_cursor(
            connection,
            next_start,
            next_high_water,
            None,
            None,
            None,
            RETENTION_ELIGIBLE,
        )?;
        Ok(StoredBusRetentionOutcome {
            deleted: u32::try_from(changed).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            recipients: recipients.into_iter().collect(),
        })
    })
}

fn retention_candidates(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
    start: (i64, i64),
    high_water: (i64, i64),
) -> Result<Vec<RetentionCandidateRow>> {
    bus_messages::table
        .filter(
            bus_messages::sent_at_ms
                .gt(start.0)
                .or(bus_messages::sent_at_ms.eq(start.0).and(bus_messages::seq.gt(start.1))),
        )
        .filter(
            bus_messages::sent_at_ms.lt(high_water.0).or(bus_messages::sent_at_ms
                .eq(high_water.0)
                .and(bus_messages::seq.le(high_water.1))),
        )
        .filter(bus_messages::sent_at_ms.lt(cutoff_ms))
        .select((bus_messages::id, bus_messages::sent_at_ms, bus_messages::seq))
        .order((bus_messages::sent_at_ms.asc(), bus_messages::seq.asc()))
        .limit(i64::from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD))
        .load::<RetentionCandidateRow>(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_high_water(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
) -> Result<Option<(i64, i64)>> {
    bus_messages::table
        .filter(bus_messages::sent_at_ms.lt(cutoff_ms))
        .select((bus_messages::sent_at_ms, bus_messages::seq))
        .order((bus_messages::sent_at_ms.desc(), bus_messages::seq.desc()))
        .get_result::<RetentionCursorRow>(connection)
        .optional()
        .map(|row| row.map(|row| (row.sent_at_ms, row.seq)))
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_cursor_error() -> Error {
    sql_failure(RETENTION_OPERATION, SQL_DATABASE_SUBJECT, INVALID_RETENTION_CURSOR.to_owned())
}

fn update_retention_cursor(
    connection: &mut SqliteConnection,
    start: (i64, i64),
    high_water: Option<(i64, i64)>,
    message_id: Option<&str>,
    receipt_id: Option<&str>,
    phase: Option<&str>,
    eligible: i32,
) -> Result<()> {
    let updated = diesel::update(bus_retention_cursor::table.find(RETENTION_CURSOR_SINGLETON))
        .set(RetentionCursorChanges {
            sent_at_ms: start.0,
            seq: start.1,
            high_water_sent_at_ms: high_water.map(|boundary| boundary.0),
            high_water_seq: high_water.map(|boundary| boundary.1),
            receipt_message_id: message_id,
            receipt_id,
            receipt_phase: phase,
            receipt_eligible: eligible,
        })
        .execute(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    if updated != RETENTION_CURSOR_ROW_COUNT {
        return Err(sql_failure(
            RETENTION_OPERATION,
            SQL_DATABASE_SUBJECT,
            "bus retention cursor changed during sweep".to_owned(),
        ));
    }
    Ok(())
}

fn advance_retention_cursor(
    connection: &mut SqliteConnection,
    end: (i64, i64),
    high_water: (i64, i64),
) -> Result<()> {
    let (start, high_water) = if end == high_water {
        ((RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ), None)
    } else {
        (end, Some(high_water))
    };
    update_retention_cursor(connection, start, high_water, None, None, None, RETENTION_ELIGIBLE)
}

fn retention_delivery_page(
    connection: &mut SqliteConnection,
    message_id: &str,
    after_id: Option<&str>,
    limit: u32,
) -> Result<Vec<RetentionDeliveryRow>> {
    let query =
        bus_deliveries::table.filter(bus_deliveries::message_id.eq(message_id)).into_boxed();
    let query = if let Some(after_id) = after_id {
        query.filter(bus_deliveries::id.gt(after_id))
    } else {
        query
    };
    query
        .select((
            bus_deliveries::id,
            bus_deliveries::recipient_id,
            bus_deliveries::state,
            bus_deliveries::acked_at_ms,
        ))
        .order(bus_deliveries::id.asc())
        .limit(i64::from(limit))
        .load(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_receipt_eligible(receipt: &RetentionDeliveryRow, cutoff_ms: i64) -> bool {
    receipt.state == STATE_REFUSED
        || (receipt.state == STATE_ACKED
            && receipt.acked_at_ms.is_some_and(|at_ms| at_ms < cutoff_ms))
}

fn retention_has_children(connection: &mut SqliteConnection, message_id: &str) -> Result<bool> {
    let present: bool = diesel::dsl::select(diesel::dsl::exists(
        bus_messages::table.filter(bus_messages::parent_message_id.eq(message_id)),
    ))
    .get_result(connection)
    .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(present)
}

fn sweep_large_retention_message(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
    cursor: &RetentionCycleRow,
) -> Result<StoredBusRetentionOutcome> {
    let message_id = cursor.receipt_message_id.as_deref().ok_or_else(retention_cursor_error)?;
    let high_water = match (cursor.high_water_sent_at_ms, cursor.high_water_seq) {
        (Some(sent_at_ms), Some(seq)) => (sent_at_ms, seq),
        _ => return Err(retention_cursor_error()),
    };
    if cursor.receipt_eligible != RETENTION_ELIGIBLE
        && cursor.receipt_eligible != RETENTION_INELIGIBLE
    {
        return Err(retention_cursor_error());
    }
    let message = bus_messages::table
        .filter(bus_messages::id.eq(message_id))
        .select((bus_messages::sent_at_ms, bus_messages::seq))
        .get_result::<RetentionCursorRow>(connection)
        .optional()
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    let Some(message) = message else {
        update_retention_cursor(
            connection,
            (cursor.sent_at_ms, cursor.seq),
            Some(high_water),
            None,
            None,
            None,
            RETENTION_ELIGIBLE,
        )?;
        return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
    };
    let end = (message.sent_at_ms, message.seq);
    if end <= (cursor.sent_at_ms, cursor.seq) || end > high_water || message.sent_at_ms >= cutoff_ms
    {
        return Err(retention_cursor_error());
    }
    match cursor.receipt_phase.as_deref() {
        Some(RETENTION_SCAN_PHASE) => {
            let receipts = retention_delivery_page(
                connection,
                message_id,
                cursor.receipt_id.as_deref(),
                BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD,
            )?;
            let batch = &receipts[..receipts.len().min(BUS_RETENTION_BATCH_SIZE as usize)];
            let mut eligible = cursor.receipt_eligible == RETENTION_ELIGIBLE;
            for receipt in batch {
                validate_delivery_receipt(
                    &receipt.state,
                    receipt.acked_at_ms,
                    RETENTION_OPERATION,
                )?;
                eligible &= retention_receipt_eligible(receipt, cutoff_ms);
            }
            if receipts.len() > BUS_RETENTION_BATCH_SIZE as usize {
                let last = batch.last().ok_or_else(retention_cursor_error)?;
                update_retention_cursor(
                    connection,
                    (cursor.sent_at_ms, cursor.seq),
                    Some(high_water),
                    Some(message_id),
                    Some(&last.id),
                    Some(RETENTION_SCAN_PHASE),
                    if eligible { RETENTION_ELIGIBLE } else { RETENTION_INELIGIBLE },
                )?;
            } else if eligible && !retention_has_children(connection, message_id)? {
                update_retention_cursor(
                    connection,
                    (cursor.sent_at_ms, cursor.seq),
                    Some(high_water),
                    Some(message_id),
                    None,
                    Some(RETENTION_DELETE_PHASE),
                    RETENTION_ELIGIBLE,
                )?;
            } else {
                advance_retention_cursor(connection, end, high_water)?;
            }
            Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() })
        }
        Some(RETENTION_DELETE_PHASE)
            if cursor.receipt_id.is_none() && cursor.receipt_eligible == RETENTION_ELIGIBLE =>
        {
            let receipts =
                retention_delivery_page(connection, message_id, None, BUS_RETENTION_BATCH_SIZE)?;
            for receipt in &receipts {
                validate_delivery_receipt(
                    &receipt.state,
                    receipt.acked_at_ms,
                    RETENTION_OPERATION,
                )?;
            }
            if receipts.iter().any(|receipt| !retention_receipt_eligible(receipt, cutoff_ms))
                || retention_has_children(connection, message_id)?
            {
                return Err(retention_cursor_error());
            }
            let mut recipients = BTreeSet::new();
            if let Some(last) = receipts.last() {
                for receipt in &receipts {
                    recipients.insert(receipt.recipient_id.clone());
                }
                let changed = diesel::delete(bus_deliveries::table.filter(
                    bus_deliveries::message_id.eq(message_id).and(bus_deliveries::id.le(&last.id)),
                ))
                .execute(connection)
                .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
                if changed != receipts.len() {
                    return Err(retention_cursor_error());
                }
            }
            let remaining: bool = diesel::dsl::select(diesel::dsl::exists(
                bus_deliveries::table.filter(bus_deliveries::message_id.eq(message_id)),
            ))
            .get_result(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
            let deleted = if !remaining {
                let changed =
                    diesel::delete(bus_messages::table.filter(bus_messages::id.eq(message_id)))
                        .execute(connection)
                        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
                if changed != RETENTION_CURSOR_ROW_COUNT {
                    return Err(retention_cursor_error());
                }
                advance_retention_cursor(connection, end, high_water)?;
                1
            } else {
                0
            };
            Ok(StoredBusRetentionOutcome { deleted, recipients: recipients.into_iter().collect() })
        }
        _ => Err(retention_cursor_error()),
    }
}

fn expire_in_transaction(
    connection: &mut SqliteConnection,
    now_ms: i64,
    batch_limit: u32,
) -> core::result::Result<u32, SqlTransactionError> {
    let limit = i64::from(batch_limit.min(BUS_CLAIM_EXPIRY_BATCH_SIZE));
    let dead_ids = bus_deliveries::table
        .filter(
            bus_deliveries::state
                .eq(STATE_LEASED)
                .and(bus_deliveries::attempts.ge(i64::from(BUS_DELIVERY_MAX_ATTEMPTS)))
                .and(bus_deliveries::leased_until_ms.le(now_ms)),
        )
        .select(bus_deliveries::id)
        .order(bus_deliveries::leased_until_ms.asc())
        .limit(limit)
        .load::<String>(connection)?;
    let dead = diesel::update(bus_deliveries::table.filter(bus_deliveries::id.eq_any(&dead_ids)))
        .set((
            bus_deliveries::state.eq(STATE_DEAD),
            bus_deliveries::lease_owner.eq::<Option<&str>>(None),
            bus_deliveries::lease_fence.eq::<Option<i64>>(None),
            bus_deliveries::leased_until_ms.eq::<Option<i64>>(None),
        ))
        .execute(connection)?;
    let remaining = limit
        .checked_sub(i64::try_from(dead).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    let pending_ids = bus_deliveries::table
        .filter(
            bus_deliveries::state
                .eq(STATE_LEASED)
                .and(bus_deliveries::attempts.lt(i64::from(BUS_DELIVERY_MAX_ATTEMPTS)))
                .and(bus_deliveries::leased_until_ms.le(now_ms)),
        )
        .select(bus_deliveries::id)
        .order(bus_deliveries::leased_until_ms.asc())
        .limit(remaining)
        .load::<String>(connection)?;
    let changed =
        diesel::update(bus_deliveries::table.filter(bus_deliveries::id.eq_any(&pending_ids)))
            .set((
                bus_deliveries::state.eq(STATE_PENDING),
                bus_deliveries::lease_owner.eq::<Option<&str>>(None),
                bus_deliveries::lease_fence.eq::<Option<i64>>(None),
                bus_deliveries::leased_until_ms.eq::<Option<i64>>(None),
            ))
            .execute(connection)?;
    let total = dead.checked_add(changed).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    u32::try_from(total).map_err(|_| bus_storage_error(INVALID_TIMESTAMP).into())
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

fn validate_delivery_receipt(
    state: &str,
    acked_at_ms: Option<i64>,
    operation: &'static str,
) -> Result<()> {
    match (state, acked_at_ms) {
        (STATE_ACKED, Some(at_ms)) if at_ms >= 0 => Ok(()),
        (STATE_PENDING | STATE_HELD | STATE_LEASED | STATE_DEAD | STATE_REFUSED, None) => Ok(()),
        _ => Err(sql_failure(operation, SQL_DATABASE_SUBJECT, INVALID_DELIVERY_RECEIPT.to_owned())),
    }
}

fn bus_storage_error(detail: &str) -> Error {
    sql_failure(CLAIM_OPERATION, SQL_DATABASE_SUBJECT, detail.to_owned())
}
