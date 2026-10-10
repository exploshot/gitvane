use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::{AgentBusRejection, Error};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use store::{
    BUS_DELIVERY_MAX_ATTEMPTS, BUS_MESSAGE_MAX_BODY_BYTES, BUS_RETENTION_BATCH_SIZE, BusClock,
    GuiBusStore, StoredBusAck, StoredBusClaim, StoredBusRecipient, StoredBusRefusalKind,
    StoredBusSend, open_app_sql_store, open_cli_bus_sql_store, open_migrated, open_peer_sql_store,
    sql_database_path,
};
use tempfile::TempDir;

const SENDER_ID: &str = "sender";
const RECIPIENT_ID: &str = "recipient";
const RECIPIENT_TWO_ID: &str = "recipient-two";
const MISSING_RECIPIENT_ID: &str = "zz-missing-recipient";
const THREAD_ID: &str = "thread";
const MESSAGE_ID: &str = "message";
const SECOND_MESSAGE_ID: &str = "second-message";
const SECOND_MESSAGE_KEY: &str = "second-key";
const OWNER_A: &str = "owner-a";
const OWNER_B: &str = "owner-b";
const BASE_TIME: i64 = 1_700_000_000_000;
const LEASE_MILLIS: u64 = 10;
const AFTER_LEASE: i64 = BASE_TIME + LEASE_MILLIS as i64;
const SWEEP_LIMIT: u32 = 10;
const BUS_TABLE_COUNT: i64 = 8;
const BUS_MIGRATION_COUNT: usize = 6;
const TOOLING_MIGRATION_VERSION: &str = "00000000000071";
const APPROVAL_MIGRATION_VERSION: &str = "00000000000072";
const EXPECTED_ONE: i64 = 1;
const EXPECTED_PRINCIPALS: i64 = 3;
const EXPECTED_RECLAIM_ATTEMPTS: u32 = 2;
const OWNER_FENCE: u64 = 1;
const STALE_FENCE: u64 = 2;
const EXPECTED_EXPIRY_INDEX: &str = "bus_deliveries_expiry";
const COMPETING_GUI_DIRECTORY_ENV: &str = "NGG535_COMPETING_GUI_DIRECTORY";
const CLAIM_EXPIRY_BATCH_SIZE: i64 = 256;
const REQUIRED_SWEEP_PAGES: i64 = 2;
const EXPIRED_BACKLOG_COUNT: i64 = 513;
const BACKLOG_LEASE_MILLIS: i64 = 1;
const NO_LEASED_DELIVERIES: i64 = 0;
const MCP_RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ACKED_STATE: &str = "acked";
const CORRUPT_ACKED_AT_MS: i64 = -1;
const RETENTION_CUTOFF_MS: i64 = BASE_TIME + 1;
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const RETENTION_EARLIER_SENT_AT_MS: i64 = BASE_TIME - 1;
const RETENTION_MESSAGE_PREFIX: &str = "retention-message-";
const RETENTION_KEY_PREFIX: &str = "retention-key-";
const RETENTION_DELIVERY_PREFIX: &str = "retention-delivery-";
const EXPECTED_RETENTION_INDEX: &str = "bus_messages_retention_scan";
const RETENTION_START_SENT_AT_MS: i64 = i64::MIN;
const RETENTION_START_SEQ: i64 = 0;
const RETENTION_CYCLE_VERSION: &str = "00000000000087";
const RETENTION_CYCLE_PREVIOUS_VERSION: &str = "00000000000086";
const RETENTION_CURSOR_COLUMN_COUNT: i64 = 6;
const RETENTION_FANOUT_MESSAGE_ID: &str = "retention-fanout-message";
const RETENTION_FANOUT_PRINCIPAL_PREFIX: &str = "retention-fanout-principal-";
const RETENTION_FANOUT_DELIVERY_PREFIX: &str = "retention-fanout-delivery-";
const RETENTION_FANOUT_RECEIPTS: i64 = BUS_RETENTION_BATCH_SIZE as i64 * 2 + EXPECTED_ONE;
const RETENTION_FANOUT_SCAN_START_SWEEPS: usize = 3;
const RETENTION_FANOUT_DELETE_START_SWEEPS: usize = 4;
const RETENTION_FANOUT_DELETE_SWEEPS: usize = 3;
const RETENTION_CHILD_MESSAGE_ID: &str = "retention-child-message";
const RETENTION_ROGUE_CHILD_MESSAGE_ID: &str = "retention-rogue-child-message";
const RETENTION_CHILD_HOP_COUNT: i64 = 1;
const RETENTION_DELETE_PHASE: &str = "delete";
const RETENTION_INITIAL_PREFIX: &str = "retention-initial-";
const RETENTION_STALLED_PREFIX: &str = "retention-stalled-";
const RETENTION_STREAM_PREFIX: &str = "retention-stream-";
const RETENTION_STALLED_SENT_AT_MS: i64 = BASE_TIME - 2;
const RETENTION_STREAM_SENT_AT_MS: i64 = BASE_TIME;
const RETENTION_INITIAL_BATCHES: i64 = 2;
const RETENTION_INITIAL_ACKED_COUNT: i64 =
    RETENTION_INITIAL_BATCHES * BUS_RETENTION_BATCH_SIZE as i64 - EXPECTED_ONE;
const RETENTION_STREAM_BATCHES: i64 = 3;
const PAGE_OPERATION: &str = "store_bus_page";
const HELD_SESSION_ID: &str = "held-session";
const HELD_SESSION_CLI_ID: &str = "session-current";
const PRE_SESSION_INBOX_MIGRATION_VERSION: &str = "00000000000087";
const SESSION_INBOX_MIGRATION_VERSION: &str = "00000000000088";
const MIGRATED_SESSION_ID: &str = "resumed-session";
const MIGRATED_MESSAGE_ID: &str = "migrated-session-message";
const MIGRATED_DELIVERY_ID: &str = "migrated-session-delivery";
const MIGRATED_MAILBOXES: i64 = 2;
const RETENTION_CURSOR_SINGLETON: i32 = 1;
const MAILBOX_REVISION_PREVIOUS_VERSION: &str = "00000000000092";
const MAILBOX_REVISION_VERSION: &str = "00000000000093";
const INITIAL_MAILBOX_REVISION: i64 = 0;
const EXPECTED_MAILBOX_COUNT: usize = 2;
const EXPECTED_RUN_MAILBOX_REVISION: i64 = 2;
const EXPECTED_SESSION_MAILBOX_REVISION: i64 = 2;
const MAILBOX_PENDING_CAP: u32 = 50;

#[test]
fn mailbox_revision_migration_preserves_existing_mailboxes() {
    use diesel_migrations::MigrationHarness;

    let directory = scratch();
    let mut connection = open(&directory);
    crate::sql_support::revert_after(&mut connection, MAILBOX_REVISION_PREVIOUS_VERSION);
    seed(&mut connection);
    assert_eq!(table_count(&mut connection, "bus_mailboxes"), EXPECTED_MAILBOX_COUNT as i64);
    let applied = connection.run_next_migration(store::MIGRATIONS).expect("mailbox migration");
    assert_eq!(applied.to_string(), MAILBOX_REVISION_VERSION);
    let initial: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_mailboxes WHERE revision = ?")
            .bind::<diesel::sql_types::BigInt, _>(INITIAL_MAILBOX_REVISION)
            .get_result::<CountRow>(&mut connection)
            .expect("migrated mailboxes")
            .count;
    assert_eq!(initial, EXPECTED_MAILBOX_COUNT as i64);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert mailbox migration");
    assert_eq!(reverted.to_string(), MAILBOX_REVISION_VERSION);
    let reapplied =
        connection.run_next_migration(store::MIGRATIONS).expect("reapply mailbox migration");
    assert_eq!(reapplied.to_string(), MAILBOX_REVISION_VERSION);
    assert_eq!(table_count(&mut connection, "bus_mailboxes"), EXPECTED_MAILBOX_COUNT as i64);
}

#[derive(QueryableByName)]
struct SessionOwnerRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    id: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    owner_instance: Option<String>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    owner_fence: i64,
}

#[test]
fn session_inbox_migration_binds_running_resumed_run_owner_for_listing_and_claiming() {
    use diesel_migrations::MigrationHarness;

    let directory = scratch();
    let mut connection = open(&directory);
    crate::sql_support::revert_after(&mut connection, PRE_SESSION_INBOX_MIGRATION_VERSION);
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, lease_id, lease_fence, owner_instance_id, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'lease', 1, 'owner-a', 'active', 1, 1, 'resumed-session'); INSERT INTO bus_principals (id, kind, run_id, owner_instance, owner_fence, created_at_ms) VALUES ('0123456789abcdef0123456789abcdef', 'agent_run', '0123456789abcdef0123456789abcdef', 'owner-a', 1, 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('migration-thread', 'note', 1);")
        .expect("running resumed run before migration");
    assert_eq!(table_count(&mut connection, "agent_runs"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_principals"), EXPECTED_ONE);

    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("session inbox migration");
    assert_eq!(applied.to_string(), SESSION_INBOX_MIGRATION_VERSION);
    let principal: SessionOwnerRow = diesel::sql_query("SELECT id, owner_instance, owner_fence FROM bus_principals WHERE kind = 'agent_session' AND run_id = ? AND session_id = ?")
        .bind::<diesel::sql_types::Text, _>(MCP_RUN_ID)
        .bind::<diesel::sql_types::Text, _>(MIGRATED_SESSION_ID)
        .get_result(&mut connection)
        .expect("backfilled session principal");
    assert_eq!(principal.owner_instance.as_deref(), Some(OWNER_A));
    assert_eq!(principal.owner_fence, OWNER_FENCE as i64);
    assert_eq!(table_count(&mut connection, "bus_mailboxes"), MIGRATED_MAILBOXES);

    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES ('migrated-session-message', 'migration-thread', ?, 'agent', 'note', 'body', 'digest', 'migrated-session-key', 0, 1)")
        .bind::<diesel::sql_types::Text, _>(MCP_RUN_ID)
        .execute(&mut connection)
        .expect("message for migrated session");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT ?, id, seq, ?, 'pending' FROM bus_messages WHERE id = 'migrated-session-message'")
        .bind::<diesel::sql_types::Text, _>(MIGRATED_DELIVERY_ID)
        .bind::<diesel::sql_types::Text, _>(&principal.id)
        .execute(&mut connection)
        .expect("delivery for migrated session");
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);

    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let runtime = runtime();
    let page = runtime
        .block_on(bus.run_bus_page(MCP_RUN_ID.to_owned(), OWNER_A.to_owned(), OWNER_FENCE, 0, 1))
        .expect("running resumed run inbox page");
    assert_eq!(page.len(), EXPECTED_ONE as usize);
    assert_eq!(page[0].delivery_id, MIGRATED_DELIVERY_ID);
    let recipient = runtime
        .block_on(bus.run_inbox_delivery_recipient(
            MCP_RUN_ID.to_owned(),
            OWNER_A.to_owned(),
            OWNER_FENCE,
            MIGRATED_DELIVERY_ID.to_owned(),
        ))
        .expect("running resumed run delivery recipient");
    assert_eq!(recipient, principal.id);
    let claimed = runtime
        .block_on(bus.claim_bus_delivery(claim(&recipient, OWNER_A)))
        .expect("claim migrated session delivery")
        .expect("migrated session delivery exists");
    assert_eq!(claimed.delivery_id, MIGRATED_DELIVERY_ID);
    diesel::sql_query("UPDATE bus_retention_cursor SET receipt_message_id = ?, receipt_phase = ? WHERE singleton = ?")
        .bind::<diesel::sql_types::Text, _>(MIGRATED_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_DELETE_PHASE)
        .bind::<diesel::sql_types::Integer, _>(RETENTION_CURSOR_SINGLETON)
        .execute(&mut connection)
        .expect("mark session message for retention");
    let deleting = runtime
        .block_on(bus.run_bus_page(
            MCP_RUN_ID.to_owned(),
            OWNER_A.to_owned(),
            OWNER_FENCE,
            RETENTION_START_SEQ,
            SWEEP_LIMIT,
        ))
        .expect("session inbox during retention");
    assert!(deleting.is_empty());
    let hidden = runtime.block_on(bus.run_inbox_delivery_recipient(
        MCP_RUN_ID.to_owned(),
        OWNER_A.to_owned(),
        OWNER_FENCE,
        MIGRATED_DELIVERY_ID.to_owned(),
    ));
    assert!(matches!(hidden, Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })));
}

#[test]
fn gui_release_cannot_release_agent_delivery_and_run_release_requires_current_session() {
    let directory = scratch();
    let mut connection = open(&directory);
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'active', 1, 1, 'session-current'); INSERT INTO bus_principals (id, kind, run_id, session_id, created_at_ms) VALUES ('held-session', 'agent_session', '0123456789abcdef0123456789abcdef', 'session-current', 1); INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES ('held-session', 'hold', 50, 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('held-session-thread', 'note', 1); INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES ('held-session-message', 'held-session-thread', 'held-session', 'agent', 'note', 'body', 'digest', 'held-session-key', 0, 1); INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT 'held-session-delivery', id, seq, 'held-session', 'held' FROM bus_messages WHERE id = 'held-session-message'")
        .expect("held session population");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let runtime = runtime();
    let human = runtime.block_on(bus.register_gui_human()).expect("GUI human");
    let page = runtime
        .block_on(bus.held_run_bus_page(
            human.clone(),
            MCP_RUN_ID.to_owned(),
            HELD_SESSION_ID.to_owned(),
            0,
            SWEEP_LIMIT,
        ))
        .expect("current session held page");
    assert_eq!(page.len(), EXPECTED_ONE as usize);
    let gui_release = runtime
        .block_on(bus.release_held_bus_delivery(
            human.clone(),
            "held-session-delivery".to_owned(),
            None,
            None,
        ))
        .expect("GUI release of agent delivery");
    assert_eq!(gui_release, None);
    let held_before_session_change: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE id = 'held-session-delivery' AND state = 'held'")
        .get_result::<CountRow>(&mut connection)
        .expect("agent delivery remains held")
        .count;
    assert_eq!(held_before_session_change, EXPECTED_ONE);

    diesel::sql_query("UPDATE agent_runs SET resume_session_id = 'session-next' WHERE run_id = ?")
        .bind::<diesel::sql_types::Text, _>(MCP_RUN_ID)
        .execute(&mut connection)
        .expect("change current session");
    for result in [
        runtime
            .block_on(bus.held_run_bus_page(
                human.clone(),
                MCP_RUN_ID.to_owned(),
                HELD_SESSION_ID.to_owned(),
                0,
                SWEEP_LIMIT,
            ))
            .map(|_| ()),
        runtime
            .block_on(bus.release_held_bus_delivery(
                human.clone(),
                "held-session-delivery".to_owned(),
                Some(HELD_SESSION_ID.to_owned()),
                Some(MCP_RUN_ID.to_owned()),
            ))
            .map(|_| ()),
    ] {
        assert!(matches!(result, Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })));
    }

    diesel::sql_query("UPDATE agent_runs SET resume_session_id = ? WHERE run_id = ?")
        .bind::<diesel::sql_types::Text, _>(HELD_SESSION_CLI_ID)
        .bind::<diesel::sql_types::Text, _>(MCP_RUN_ID)
        .execute(&mut connection)
        .expect("restore session binding");
    diesel::sql_query("UPDATE bus_principals SET retired_at_ms = 2 WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(HELD_SESSION_ID)
        .execute(&mut connection)
        .expect("retire session");
    for result in [
        runtime
            .block_on(bus.held_run_bus_page(
                human.clone(),
                MCP_RUN_ID.to_owned(),
                HELD_SESSION_ID.to_owned(),
                0,
                SWEEP_LIMIT,
            ))
            .map(|_| ()),
        runtime
            .block_on(bus.release_held_bus_delivery(
                human,
                "held-session-delivery".to_owned(),
                Some(HELD_SESSION_ID.to_owned()),
                Some(MCP_RUN_ID.to_owned()),
            ))
            .map(|_| ()),
    ] {
        assert!(matches!(result, Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })));
    }
    let held: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE id = 'held-session-delivery' AND state = 'held'")
        .get_result::<CountRow>(&mut connection)
        .expect("unchanged held delivery")
        .count;
    assert_eq!(held, EXPECTED_ONE);
}

#[test]
fn binding_run_principal_requires_live_fence_and_owner() {
    let directory = scratch();
    let mut connection = open(&directory);
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, lease_id, lease_fence, owner_instance_id, disposition, created_at_ms, updated_at_ms) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'lease', 1, 'owner-a', 'active', 1, 1);").expect("seed running run");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let rejected = runtime().block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), STALE_FENCE));
    assert!(matches!(rejected, Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })));
    assert_eq!(table_count(&mut connection, "bus_principals"), 0);
    let binding = runtime()
        .block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), OWNER_FENCE))
        .expect("bind run");
    assert_eq!(binding.principal_id, MCP_RUN_ID);
    assert_eq!(binding.owner_instance, OWNER_A);
    assert_eq!(table_count(&mut connection, "bus_principals"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_mailboxes"), EXPECTED_ONE);
}

#[test]
fn binding_run_refreshes_current_session_owner() {
    let directory = scratch();
    let mut connection = open(&directory);
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, lease_id, lease_fence, owner_instance_id, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'lease', 1, 'owner-a', 'active', 1, 1, 'session'); INSERT INTO bus_principals (id, kind, run_id, session_id, created_at_ms) VALUES ('session-principal', 'agent_session', '0123456789abcdef0123456789abcdef', 'session', 1);")
        .expect("session population");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    runtime()
        .block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), OWNER_FENCE))
        .expect("bind run and session");
    let owned: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals WHERE id = 'session-principal' AND owner_instance = 'owner-a' AND owner_fence = 1")
        .get_result::<CountRow>(&mut connection)
        .expect("session owner population")
        .count;
    assert_eq!(owned, EXPECTED_ONE);
}

struct TestClock(AtomicI64);

impl TestClock {
    fn new(now_ms: i64) -> Self {
        Self(AtomicI64::new(now_ms))
    }

    fn set(&self, now_ms: i64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl BusClock for TestClock {
    fn now_ms(&self) -> shared_errors::Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn scratch() -> TempDir {
    TempDir::new().expect("temporary directory")
}

fn open(directory: &TempDir) -> diesel::SqliteConnection {
    open_migrated(&sql_database_path(directory.path())).expect("open migrated database")
}

fn worker(directory: &TempDir, clock: &Arc<TestClock>) -> GuiBusStore {
    Arc::new(open_app_sql_store(directory.path()).expect("GUI SQL store"))
        .bus_with_test_clock(clock.clone())
        .expect("GUI bus store")
}

fn cli_worker(directory: &TempDir, clock: &Arc<TestClock>) -> GuiBusStore {
    Arc::new(open_cli_bus_sql_store(directory.path()).expect("CLI SQL store"))
        .bus_with_test_clock(clock.clone())
        .expect("CLI bus store")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().build().expect("runtime")
}

fn seed(connection: &mut diesel::SqliteConnection) {
    connection
        .batch_execute(
            "INSERT INTO bus_principals (id, kind, created_at_ms) VALUES ('sender', 'agent_run', 1), ('recipient', 'agent_run', 1), ('recipient-two', 'agent_run', 1); INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES ('recipient', 'accept', 50, 1), ('recipient-two', 'accept', 50, 1); UPDATE bus_principals SET owner_instance = 'owner-a', owner_fence = 1 WHERE id = 'recipient'; INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('thread', 'note', 1);",
        )
        .expect("seed bus principals and thread");
}

fn send(recipients: Vec<&str>, id: &str) -> StoredBusSend {
    StoredBusSend {
        id: BusMessageId(id.to_owned()),
        thread_id: BusThreadId(THREAD_ID.to_owned()),
        sender_id: SENDER_ID.to_owned(),
        provenance: BusProvenance::Agent,
        kind: BusMessageKind::Note,
        body: "untrusted body".to_owned(),
        idempotency_key: "same-key".to_owned(),
        parent_message_id: None,
        hop_count: 0,
        sent_at_ms: BASE_TIME,
        recipients: recipients
            .into_iter()
            .map(|principal_id| StoredBusRecipient {
                principal_id: principal_id.to_owned(),
                state: "pending".to_owned(),
                refusal_reason: None,
            })
            .collect(),
    }
}

fn claim(recipient_id: &str, owner: &str) -> StoredBusClaim {
    StoredBusClaim {
        recipient_id: recipient_id.to_owned(),
        delivery_id: None,
        owner_instance: owner.to_owned(),
        fence: OWNER_FENCE,
        lease_ms: LEASE_MILLIS,
    }
}

fn ack(delivery_id: String, generation: u64, fence: u64) -> StoredBusAck {
    StoredBusAck {
        delivery_id,
        recipient_id: RECIPIENT_ID.to_owned(),
        owner_instance: OWNER_A.to_owned(),
        fence,
        claim_generation: generation,
    }
}

fn table_count(connection: &mut diesel::SqliteConnection, table: &str) -> i64 {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
        .get_result::<CountRow>(connection)
        .expect("table population")
        .count
}

fn insert_retention_receipts(connection: &mut diesel::SqliteConnection) {
    diesel::sql_query("WITH RECURSIVE counter(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM counter WHERE value < ?) INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) SELECT ? || value, ?, ?, 'agent', 'note', 'body', 'digest', ? || value, 0, ? FROM counter")
        .bind::<diesel::sql_types::BigInt, _>(i64::from(BUS_RETENTION_BATCH_SIZE))
        .bind::<diesel::sql_types::Text, _>(RETENTION_MESSAGE_PREFIX)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(SENDER_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_KEY_PREFIX)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .execute(connection)
        .expect("insert retention messages");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, acked_at_ms) SELECT ? || seq, id, seq, ?, 'acked', ? FROM bus_messages WHERE id LIKE ? || '%'")
        .bind::<diesel::sql_types::Text, _>(RETENTION_DELIVERY_PREFIX)
        .bind::<diesel::sql_types::Text, _>(RECIPIENT_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_MESSAGE_PREFIX)
        .execute(connection)
        .expect("insert retention deliveries");
    assert_eq!(
        table_count(connection, "bus_messages"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
    assert_eq!(
        table_count(connection, "bus_deliveries"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
}

fn insert_retention_batch(
    connection: &mut diesel::SqliteConnection,
    prefix: &str,
    count: i64,
    sent_at_ms: i64,
) {
    assert!(count > 0);
    let messages = diesel::sql_query("WITH RECURSIVE counter(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM counter WHERE value < ?) INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) SELECT ? || value, ?, ?, 'agent', 'note', 'body', 'digest', ? || value, 0, ? FROM counter")
        .bind::<diesel::sql_types::BigInt, _>(count)
        .bind::<diesel::sql_types::Text, _>(prefix)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(SENDER_ID)
        .bind::<diesel::sql_types::Text, _>(prefix)
        .bind::<diesel::sql_types::BigInt, _>(sent_at_ms)
        .execute(connection)
        .expect("insert retention batch messages");
    assert_eq!(messages, count as usize);
    let deliveries = diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, acked_at_ms) SELECT ? || seq, id, seq, ?, 'acked', ? FROM bus_messages WHERE id LIKE ? || '%'")
        .bind::<diesel::sql_types::Text, _>(prefix)
        .bind::<diesel::sql_types::Text, _>(RECIPIENT_ID)
        .bind::<diesel::sql_types::BigInt, _>(sent_at_ms)
        .bind::<diesel::sql_types::Text, _>(prefix)
        .execute(connection)
        .expect("insert retention batch deliveries");
    assert_eq!(deliveries, messages);
}

fn insert_expired_backlog(connection: &mut diesel::SqliteConnection) {
    diesel::sql_query("WITH RECURSIVE counter(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM counter WHERE value < ?) INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) SELECT 'backlog-message-' || value, ?, ?, 'agent', 'note', 'body', 'digest', 'backlog-key-' || value, 0, ? FROM counter")
        .bind::<diesel::sql_types::BigInt, _>(EXPIRED_BACKLOG_COUNT)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(SENDER_ID)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIME)
        .execute(connection)
        .expect("insert backlog messages");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, attempts, claim_generation, lease_owner, lease_fence, claimed_at_ms, leased_until_ms) SELECT 'backlog-delivery-' || seq, id, seq, ?, 'leased', 1, 1, ?, 1, ?, ? FROM bus_messages WHERE id LIKE 'backlog-message-%'")
        .bind::<diesel::sql_types::Text, _>(RECIPIENT_TWO_ID)
        .bind::<diesel::sql_types::Text, _>(OWNER_A)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIME)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIME + BACKLOG_LEASE_MILLIS)
        .execute(connection)
        .expect("insert backlog deliveries");
    let inserted: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_deliveries WHERE id LIKE 'backlog-delivery-%'",
    )
    .get_result::<CountRow>(connection)
    .expect("backlog delivery population")
    .count;
    assert!(inserted > CLAIM_EXPIRY_BATCH_SIZE * REQUIRED_SWEEP_PAGES);
    assert_eq!(inserted, EXPIRED_BACKLOG_COUNT);
}

#[test]
fn bus_migration_can_revert_and_reapply() {
    use diesel_migrations::MigrationHarness;
    let directory = scratch();
    let mut connection = open(&directory);
    let initial_bus_tables: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'table' AND name LIKE 'bus_%'",
    )
    .get_result::<CountRow>(&mut connection)
    .expect("bus table inventory")
    .count;
    assert_eq!(initial_bus_tables, BUS_TABLE_COUNT);
    let expiry_index: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'index' AND name = ?",
    )
    .bind::<diesel::sql_types::Text, _>(EXPECTED_EXPIRY_INDEX)
    .get_result::<CountRow>(&mut connection)
    .expect("expiry index inventory")
    .count;
    assert_eq!(expiry_index, EXPECTED_ONE);
    crate::sql_support::revert_after(&mut connection, APPROVAL_MIGRATION_VERSION);
    let approval = connection.revert_last_migration(store::MIGRATIONS).expect("revert approvals");
    assert_eq!(approval.to_string(), APPROVAL_MIGRATION_VERSION);
    let tooling = connection.revert_last_migration(store::MIGRATIONS).expect("revert tooling");
    assert_eq!(tooling.to_string(), TOOLING_MIGRATION_VERSION);
    for _ in 0..BUS_MIGRATION_COUNT {
        connection.revert_last_migration(store::MIGRATIONS).expect("revert bus migration");
    }
    let reverted_bus_tables: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'table' AND name LIKE 'bus_%'",
    )
    .get_result::<CountRow>(&mut connection)
    .expect("reverted bus table inventory")
    .count;
    assert_eq!(reverted_bus_tables, 0);
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply bus migrations");
    assert_eq!(table_count(&mut connection, "bus_deliveries"), 0);
}

#[test]
fn outbox_is_atomic_and_idempotent() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let first = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("insert outbox");
    let duplicate = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], "different-id")))
        .expect("return duplicate");
    assert!(!first.duplicate);
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.message_id, first.message_id);
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn idempotent_resend_preserves_recipient_retired_refusal() {
    let directory = scratch();
    seed(&mut open(&directory));
    let worker = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let runtime = runtime();
    let first = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("pending send");
    assert!(first.refusals.is_empty());
    let mut connection = open(&directory);
    let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'refused', refusal_reason = 'recipient_retired' WHERE message_id = ?")
        .bind::<diesel::sql_types::Text, _>(&first.message_id.0)
        .execute(&mut connection)
        .expect("retire delivery");
    assert_eq!(changed, EXPECTED_ONE as usize);
    let repeated = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], "different-id")))
        .expect("idempotent resend");
    assert!(repeated.duplicate);
    assert_eq!(repeated.message_id, first.message_id);
    assert_eq!(repeated.refusals.len(), EXPECTED_ONE as usize);
    assert_eq!(repeated.refusals[0].recipient, RECIPIENT_ID);
    assert_eq!(repeated.refusals[0].kind, StoredBusRefusalKind::RecipientRetired);
}

#[test]
fn bus_handle_uses_the_gui_writer() {
    let directory = scratch();
    seed(&mut open(&directory));
    let sql = Arc::new(open_app_sql_store(directory.path()).expect("GUI SQL store"));
    let bus = sql.bus().expect("bus capability");
    let runtime = runtime();
    let sent = runtime.block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)));
    assert!(sent.is_ok());
    runtime.block_on(sql.close()).expect("close GUI writer");
    let closed = runtime.block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], "second-id")));
    assert!(closed.is_err());
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
}

#[test]
fn peer_store_cannot_construct_a_bus_handle() {
    let directory = scratch();
    let peer = Arc::new(open_peer_sql_store(directory.path()).expect("peer SQL store"));
    let result = peer.bus();
    assert!(matches!(
        result,
        Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
    ));
    runtime().block_on(peer.close()).expect("close peer SQL store");
}

#[test]
fn cli_bus_peer_can_write_while_gui_owns_store() {
    let directory = scratch();
    seed(&mut open(&directory));
    let gui = Arc::new(open_app_sql_store(directory.path()).expect("GUI SQL store"));
    let cli = Arc::new(open_cli_bus_sql_store(directory.path()).expect("CLI SQL store"));
    let bus = cli.bus().expect("CLI bus capability");
    let runtime = runtime();
    runtime
        .block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("CLI bus send");
    runtime.block_on(cli.close()).expect("close CLI store");
    runtime.block_on(gui.close()).expect("close GUI store");
    assert_eq!(table_count(&mut open(&directory), "bus_messages"), EXPECTED_ONE);
}

#[test]
fn pending_delivery_sequences_include_every_visible_message_in_order() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let first = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("first pending send");
    let mut second_send = send(vec![RECIPIENT_ID], SECOND_MESSAGE_ID);
    second_send.idempotency_key = SECOND_MESSAGE_KEY.to_owned();
    let second =
        runtime.block_on(worker.insert_bus_outbox(second_send)).expect("second pending send");
    let expected = [first.seq, second.seq];
    assert_eq!(table_count(&mut open(&directory), "bus_deliveries"), expected.len() as i64);
    assert_eq!(
        runtime
            .block_on(worker.pending_bus_delivery_sequences(RECIPIENT_ID.to_owned()))
            .expect("pending delivery sequences"),
        expected.to_vec()
    );
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn run_mailbox_revisions_advance_for_same_timestamp_writes_and_current_session() {
    let directory = scratch();
    let mut connection = open(&directory);
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'running', 'micro_vm', 0, 0, 'active', 1, 1, 'session-current'); INSERT INTO bus_principals (id, kind, run_id, created_at_ms) VALUES ('0123456789abcdef0123456789abcdef', 'agent_run', '0123456789abcdef0123456789abcdef', 1); INSERT INTO bus_principals (id, kind, run_id, session_id, created_at_ms) VALUES ('held-session', 'agent_session', '0123456789abcdef0123456789abcdef', 'session-current', 1); INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES ('0123456789abcdef0123456789abcdef', 'accept', 50, 1), ('held-session', 'accept', 50, 1)")
        .expect("run and session mailboxes");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let runtime = runtime();
    let human = runtime.block_on(bus.register_gui_human()).expect("GUI human");
    let initial = runtime
        .block_on(bus.run_mailbox_revisions(MCP_RUN_ID.to_owned()))
        .expect("initial revisions");
    assert_eq!(initial.len(), EXPECTED_MAILBOX_COUNT);
    assert!(initial.iter().all(|row| row.revision == INITIAL_MAILBOX_REVISION));
    runtime
        .block_on(bus.set_run_mailbox_mode(
            human.clone(),
            MCP_RUN_ID.to_owned(),
            MCP_RUN_ID.to_owned(),
            "hold".to_owned(),
            BASE_TIME,
        ))
        .expect("hold run mailbox");
    runtime
        .block_on(bus.set_run_mailbox_mode(
            human.clone(),
            MCP_RUN_ID.to_owned(),
            MCP_RUN_ID.to_owned(),
            "refuse".to_owned(),
            BASE_TIME,
        ))
        .expect("refuse run mailbox at same time");
    runtime
        .block_on(bus.set_run_mailbox_mode(
            human.clone(),
            MCP_RUN_ID.to_owned(),
            HELD_SESSION_ID.to_owned(),
            "hold".to_owned(),
            BASE_TIME,
        ))
        .expect("hold session mailbox");
    runtime
        .block_on(bus.set_bus_mailbox_mode(
            human,
            HELD_SESSION_ID.to_owned(),
            "refuse".to_owned(),
            MAILBOX_PENDING_CAP,
            BASE_TIME,
        ))
        .expect("refuse session mailbox at same time");
    let changed = runtime
        .block_on(bus.run_mailbox_revisions(MCP_RUN_ID.to_owned()))
        .expect("changed revisions");
    assert_eq!(changed.len(), initial.len());
    assert_eq!(changed[0].principal_id, MCP_RUN_ID);
    assert_eq!(changed[0].revision, EXPECTED_RUN_MAILBOX_REVISION);
    assert_eq!(changed[1].principal_id, HELD_SESSION_ID);
    assert_eq!(changed[1].revision, EXPECTED_SESSION_MAILBOX_REVISION);
    diesel::sql_query("UPDATE agent_runs SET resume_session_id = 'session-next' WHERE run_id = ?")
        .bind::<diesel::sql_types::Text, _>(MCP_RUN_ID)
        .execute(&mut connection)
        .expect("change current session");
    let current = runtime
        .block_on(bus.run_mailbox_revisions(MCP_RUN_ID.to_owned()))
        .expect("current revisions");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].principal_id, MCP_RUN_ID);
}

#[test]
fn duplicate_key_conflicts_on_provenance_and_recipient_set_or_state() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let first = send(vec![RECIPIENT_ID], MESSAGE_ID);
    runtime.block_on(worker.insert_bus_outbox(first)).expect("first send");
    let mut changed_provenance = send(vec![RECIPIENT_ID], "different-provenance");
    changed_provenance.provenance = BusProvenance::Human;
    let mut changed_recipients = send(vec![RECIPIENT_ID, "recipient-two"], "different-recipients");
    changed_recipients.idempotency_key = "same-key".to_owned();
    let mut changed_state = send(vec![RECIPIENT_ID], "different-state");
    changed_state.recipients[0].state = "held".to_owned();
    let cases = [changed_provenance, changed_recipients, changed_state];
    assert!(!cases.is_empty());
    for case in cases {
        let result = runtime.block_on(worker.insert_bus_outbox(case));
        assert!(matches!(
            result,
            Err(Error::AgentBus { reason: AgentBusRejection::DuplicateKeyConflict })
        ));
    }
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn delivery_insert_failure_rolls_back_message_and_deliveries() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let result = runtime.block_on(
        worker.insert_bus_outbox(send(vec![RECIPIENT_ID, MISSING_RECIPIENT_ID], MESSAGE_ID)),
    );
    assert!(result.is_err());
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_principals"), EXPECTED_PRINCIPALS);
    assert_eq!(table_count(&mut connection, "bus_messages"), 0);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), 0);
}

#[test]
fn oversized_body_is_refused_before_insertion() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let mut outbound = send(vec![RECIPIENT_ID], MESSAGE_ID);
    outbound.body = "x".repeat(BUS_MESSAGE_MAX_BODY_BYTES + 1);
    let result = runtime.block_on(worker.insert_bus_outbox(outbound));
    assert!(matches!(result, Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge })));
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_principals"), EXPECTED_PRINCIPALS);
    assert_eq!(table_count(&mut connection, "bus_messages"), 0);
}

#[test]
fn unread_delivery_survives_reopen() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    {
        let worker = worker(&directory, &clock);
        runtime
            .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
            .expect("insert outbox");
        runtime.block_on(worker.close()).expect("close SQL worker");
    }
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
    drop(connection);
    let reopened = self::worker(&directory, &clock);
    let row = runtime.block_on(reopened.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)));
    assert!(row.expect("claim unread delivery").is_some());
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

fn acknowledged_gui_delivery(
    worker: &GuiBusStore,
    runtime: &tokio::runtime::Runtime,
) -> (String, String) {
    let human_id = runtime.block_on(worker.register_gui_human()).expect("register GUI human");
    let mut outbound = send(vec![RECIPIENT_ID], MESSAGE_ID);
    outbound.sender_id = human_id.clone();
    outbound.provenance = BusProvenance::Human;
    runtime.block_on(worker.insert_bus_outbox(outbound)).expect("insert GUI outbox");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim delivery")
        .expect("claimed delivery");
    runtime
        .block_on(worker.ack_bus_delivery(ack(
            delivery.delivery_id.clone(),
            delivery.claim_generation,
            OWNER_FENCE,
        )))
        .expect("acknowledge delivery");
    (human_id, delivery.delivery_id)
}

#[test]
fn acknowledged_delivery_survives_reopen() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (human_id, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let reopened = self::worker(&directory, &clock);
    let rows = runtime
        .block_on(reopened.gui_conversation_page(human_id, 0, EXPECTED_ONE as u32))
        .expect("reopen GUI conversation");
    assert_eq!(rows.len(), EXPECTED_ONE as usize);
    assert_eq!(rows[0].message.id, BusMessageId(MESSAGE_ID.to_owned()));
    assert_eq!(rows[0].deliveries.len(), EXPECTED_ONE as usize);
    assert_eq!(rows[0].deliveries[0].id, delivery_id);
    assert_eq!(rows[0].deliveries[0].state, ACKED_STATE);
    assert_eq!(rows[0].deliveries[0].acked_at_ms, Some(BASE_TIME));
    let (delivery, refusal) = runtime
        .block_on(reopened.read_bus_delivery(RECIPIENT_ID.to_owned(), delivery_id))
        .expect("reopen acknowledged delivery");
    assert_eq!(delivery.state, ACKED_STATE);
    assert_eq!(refusal, None);
    let pending = runtime
        .block_on(reopened.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("check pending delivery");
    assert!(pending.is_none());
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn corrupt_acknowledged_delivery_is_rejected_after_reopen() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (human_id, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = NULL WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(&delivery_id)
        .execute(&mut open(&directory))
        .expect("corrupt acknowledged receipt");
    assert_eq!(changed, EXPECTED_ONE as usize);

    let reopened = self::worker(&directory, &clock);
    let conversation =
        runtime.block_on(reopened.gui_conversation_page(human_id, 0, EXPECTED_ONE as u32));
    assert!(matches!(conversation, Err(Error::Store { .. })));
    let delivery =
        runtime.block_on(reopened.read_bus_delivery(RECIPIENT_ID.to_owned(), delivery_id));
    assert!(matches!(delivery, Err(Error::Store { .. })));
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn bus_page_rejects_corrupt_acknowledged_receipt_after_reopen() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (_, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    let valid_page = runtime
        .block_on(worker.bus_page(RECIPIENT_ID.to_owned(), 0, EXPECTED_ONE as u32))
        .expect("page acknowledged delivery");
    assert_eq!(valid_page.len(), EXPECTED_ONE as usize);
    assert_eq!(valid_page[0].state, ACKED_STATE);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = NULL WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(&delivery_id)
        .execute(&mut open(&directory))
        .expect("corrupt acknowledged receipt");
    assert_eq!(changed, EXPECTED_ONE as usize);

    let reopened = self::worker(&directory, &clock);
    let page = runtime.block_on(reopened.bus_page(RECIPIENT_ID.to_owned(), 0, EXPECTED_ONE as u32));
    assert!(matches!(page, Err(Error::Store { operation: PAGE_OPERATION, .. })));
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn retention_rejects_missing_ack_timestamp_after_reopen_without_deleting_receipt() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (_, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = NULL WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(&delivery_id)
        .execute(&mut open(&directory))
        .expect("corrupt acknowledged receipt");
    assert_eq!(changed, EXPECTED_ONE as usize);

    let mut connection = open(&directory);
    insert_retention_receipts(&mut connection);
    let plan = diesel::sql_query("EXPLAIN QUERY PLAN SELECT sent_at_ms, seq FROM bus_messages WHERE (sent_at_ms, seq) > (?, ?) AND (sent_at_ms, seq) <= (?, ?) AND sent_at_ms < ? ORDER BY sent_at_ms, seq LIMIT ?")
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_START_SENT_AT_MS)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_START_SEQ)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .bind::<diesel::sql_types::BigInt, _>(i64::from(BUS_RETENTION_BATCH_SIZE))
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_CUTOFF_MS)
        .bind::<diesel::sql_types::BigInt, _>(i64::from(BUS_RETENTION_BATCH_SIZE))
        .load::<QueryPlanRow>(&mut connection)
        .expect("retention candidate query plan");
    assert!(!plan.is_empty());
    assert!(plan.iter().any(|row| row.detail.contains(EXPECTED_RETENTION_INDEX)));
    drop(connection);

    let reopened = self::worker(&directory, &clock);
    let first = runtime
        .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("sweep bounded retention batch");
    assert_eq!(first.deleted, BUS_RETENTION_BATCH_SIZE);
    assert_eq!(first.recipients, vec![RECIPIENT_ID.to_owned()]);
    let swept = runtime.block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS));
    assert!(matches!(swept, Err(Error::Store { operation: RETENTION_OPERATION, .. })));
    runtime.block_on(reopened.close()).expect("close SQL worker");

    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn retention_wraps_to_eligible_earlier_message_while_new_batches_arrive() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    insert_retention_batch(
        &mut connection,
        RETENTION_STALLED_PREFIX,
        EXPECTED_ONE,
        RETENTION_STALLED_SENT_AT_MS,
    );
    insert_retention_batch(
        &mut connection,
        RETENTION_INITIAL_PREFIX,
        RETENTION_INITIAL_ACKED_COUNT,
        RETENTION_EARLIER_SENT_AT_MS,
    );
    let stalled_id = format!("{RETENTION_STALLED_PREFIX}{EXPECTED_ONE}");
    let blocked = diesel::sql_query(
        "UPDATE bus_deliveries SET state = 'pending', acked_at_ms = NULL WHERE message_id = ?",
    )
    .bind::<diesel::sql_types::Text, _>(&stalled_id)
    .execute(&mut connection)
    .expect("block earlier receipt");
    assert_eq!(blocked, EXPECTED_ONE as usize);
    assert_eq!(
        table_count(&mut connection, "bus_messages"),
        RETENTION_INITIAL_BATCHES * i64::from(BUS_RETENTION_BATCH_SIZE)
    );

    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let first = runtime
        .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("scan initial retention batch");
    assert_eq!(first.deleted, BUS_RETENTION_BATCH_SIZE - EXPECTED_ONE as u32);
    assert_eq!(
        table_count(&mut connection, "bus_messages"),
        EXPECTED_ONE + i64::from(BUS_RETENTION_BATCH_SIZE)
    );
    runtime.block_on(worker.close()).expect("close SQL worker during retention cycle");
    drop(worker);

    let eligible = diesel::sql_query(
        "UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ? WHERE message_id = ?",
    )
    .bind::<diesel::sql_types::BigInt, _>(RETENTION_STALLED_SENT_AT_MS)
    .bind::<diesel::sql_types::Text, _>(&stalled_id)
    .execute(&mut connection)
    .expect("acknowledge earlier receipt");
    assert_eq!(eligible, EXPECTED_ONE as usize);

    let worker = self::worker(&directory, &clock);
    for batch in 0..RETENTION_STREAM_BATCHES {
        let prefix = format!("{RETENTION_STREAM_PREFIX}{batch}-");
        insert_retention_batch(
            &mut connection,
            &prefix,
            i64::from(BUS_RETENTION_BATCH_SIZE),
            RETENTION_STREAM_SENT_AT_MS,
        );
        assert!(table_count(&mut connection, "bus_messages") > i64::from(BUS_RETENTION_BATCH_SIZE));
        let swept = runtime
            .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("scan while newer receipts arrive");
        if batch == 0 {
            assert_eq!(swept.deleted, BUS_RETENTION_BATCH_SIZE);
        }
    }
    let remaining = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_messages WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(&stalled_id)
        .get_result::<CountRow>(&mut connection)
        .expect("earlier message population")
        .count;
    assert_eq!(remaining, 0);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn retention_cycle_schema_is_complete_in_migration_87() {
    use diesel_migrations::MigrationHarness;

    let directory = scratch();
    let mut connection = open(&directory);
    crate::sql_support::revert_after(&mut connection, RETENTION_CYCLE_PREVIOUS_VERSION);
    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("migrate retention cycle");
    assert_eq!(applied.to_string(), RETENTION_CYCLE_VERSION);
    let columns = diesel::sql_query("SELECT COUNT(*) AS count FROM pragma_table_info('bus_retention_cursor') WHERE name IN ('high_water_sent_at_ms', 'high_water_seq', 'receipt_message_id', 'receipt_id', 'receipt_phase', 'receipt_eligible')")
        .get_result::<CountRow>(&mut connection)
        .expect("retention cursor columns");
    assert_eq!(columns.count, RETENTION_CURSOR_COLUMN_COUNT);
    let index = diesel::sql_query("SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'index' AND name = 'bus_deliveries_retention_scan'")
        .get_result::<CountRow>(&mut connection)
        .expect("retention delivery index");
    assert_eq!(index.count, EXPECTED_ONE);
    let pending =
        connection.run_pending_migrations(store::MIGRATIONS).expect("remaining migrations");
    let pending_versions: Vec<String> = pending.iter().map(ToString::to_string).collect();
    let expected_pending: Vec<String> = crate::sql_support::expected_migration_versions()
        .into_iter()
        .filter(|version| version.as_str() > RETENTION_CYCLE_VERSION)
        .collect();
    assert_eq!(pending_versions, expected_pending);
    crate::sql_support::revert_after(&mut connection, RETENTION_CYCLE_VERSION);
    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("revert retention cycle");
    assert_eq!(reverted.to_string(), RETENTION_CYCLE_VERSION);
}

#[test]
fn retention_bounds_high_fanout_receipts_across_reopen_and_validates_before_delete() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    diesel::sql_query("WITH RECURSIVE counter(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM counter WHERE value < ?) INSERT INTO bus_principals (id, kind, created_at_ms) SELECT ? || value, 'agent_run', 1 FROM counter")
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_FANOUT_RECEIPTS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_PRINCIPAL_PREFIX)
        .execute(&mut connection)
        .expect("insert fanout principals");
    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES (?, ?, ?, 'agent', 'note', 'body', 'digest', ?, 0, ?)")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(SENDER_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .execute(&mut connection)
        .expect("insert fanout message");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, acked_at_ms) SELECT ? || id, ?, (SELECT seq FROM bus_messages WHERE id = ?), id, 'acked', ? FROM bus_principals WHERE id LIKE ? || '%'")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_DELIVERY_PREFIX)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_PRINCIPAL_PREFIX)
        .execute(&mut connection)
        .expect("insert fanout receipts");
    assert!(RETENTION_FANOUT_RECEIPTS > i64::from(BUS_RETENTION_BATCH_SIZE));
    assert_eq!(table_count(&mut connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);
    let changed = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = NULL WHERE id = (SELECT MAX(id) FROM bus_deliveries WHERE message_id = ?)")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .execute(&mut connection)
        .expect("corrupt last fanout receipt");
    assert_eq!(changed, EXPECTED_ONE as usize);

    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    for _ in 0..RETENTION_FANOUT_SCAN_START_SWEEPS {
        let result = runtime
            .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("scan bounded fanout receipt batch");
        assert_eq!(result.deleted, 0);
        assert!(result.recipients.is_empty());
    }
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let reopened = self::worker(&directory, &clock);
    let invalid = runtime.block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS));
    assert!(matches!(invalid, Err(Error::Store { operation: RETENTION_OPERATION, .. })));
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);
    let repaired = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = ? WHERE id = (SELECT MAX(id) FROM bus_deliveries WHERE message_id = ?)")
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .execute(&mut connection)
        .expect("repair last fanout receipt");
    assert_eq!(repaired, EXPECTED_ONE as usize);
    let validated = runtime
        .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("complete fanout validation");
    assert_eq!(validated.deleted, 0);
    assert!(validated.recipients.is_empty());

    let mut remaining = RETENTION_FANOUT_RECEIPTS;
    for _ in 0..RETENTION_FANOUT_DELETE_SWEEPS {
        let result = runtime
            .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("delete bounded fanout receipt batch");
        let next = table_count(&mut connection, "bus_deliveries");
        let removed = remaining - next;
        assert!(removed > 0);
        assert!(removed <= i64::from(BUS_RETENTION_BATCH_SIZE));
        assert_eq!(result.recipients.len(), removed as usize);
        remaining = next;
    }
    assert_eq!(remaining, 0);
    assert_eq!(table_count(&mut connection, "bus_messages"), 0);
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn retention_hides_partially_deleted_message_and_rejects_child_between_sweeps() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let human_id = runtime.block_on(worker.register_gui_human()).expect("register GUI human");
    diesel::sql_query("WITH RECURSIVE counter(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM counter WHERE value < ?) INSERT INTO bus_principals (id, kind, created_at_ms) SELECT ? || value, 'agent_run', 1 FROM counter")
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_FANOUT_RECEIPTS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_PRINCIPAL_PREFIX)
        .execute(&mut connection)
        .expect("insert fanout principals");
    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES (?, ?, ?, 'human', 'note', 'body', 'digest', ?, 0, ?)")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(&human_id)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .execute(&mut connection)
        .expect("insert fanout message");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, acked_at_ms) SELECT ? || id, ?, (SELECT seq FROM bus_messages WHERE id = ?), id, 'acked', ? FROM bus_principals WHERE id LIKE ? || '%'")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_DELIVERY_PREFIX)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_PRINCIPAL_PREFIX)
        .execute(&mut connection)
        .expect("insert fanout receipts");
    assert!(RETENTION_FANOUT_RECEIPTS > i64::from(BUS_RETENTION_BATCH_SIZE));
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);

    assert_eq!(
        runtime
            .block_on(worker.gui_conversation_page(
                human_id.clone(),
                RETENTION_START_SEQ,
                EXPECTED_ONE as u32,
            ))
            .expect("conversation before deletion")
            .len(),
        EXPECTED_ONE as usize
    );
    for _ in 0..RETENTION_FANOUT_DELETE_START_SWEEPS {
        let result = runtime
            .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("scan fanout receipts");
        assert_eq!(result.deleted, 0);
        assert!(result.recipients.is_empty());
    }
    let deleting = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_retention_cursor WHERE receipt_message_id = ? AND receipt_phase = ?")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<CountRow>(&mut connection)
        .expect("delete phase population");
    assert_eq!(deleting.count, EXPECTED_ONE);
    let first = runtime
        .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("delete first receipt page");
    assert_eq!(first.deleted, 0);
    assert_eq!(first.recipients.len(), BUS_RETENTION_BATCH_SIZE as usize);
    assert_eq!(
        table_count(&mut connection, "bus_deliveries"),
        RETENTION_FANOUT_RECEIPTS - i64::from(BUS_RETENTION_BATCH_SIZE)
    );
    runtime.block_on(worker.close()).expect("close worker between delete pages");
    drop(worker);

    let receipt = diesel::sql_query(
        "SELECT id, recipient_id FROM bus_deliveries WHERE message_id = ? ORDER BY id LIMIT 1",
    )
    .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
    .get_result::<DeliveryIdRow>(&mut connection)
    .expect("remaining receipt");
    let reopened = self::worker(&directory, &clock);
    assert!(matches!(
        runtime.block_on(
            reopened.sent_bus_message(human_id.clone(), RETENTION_FANOUT_MESSAGE_ID.to_owned())
        ),
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    ));
    assert!(matches!(
        runtime
            .block_on(reopened.read_bus_delivery(receipt.recipient_id.clone(), receipt.id.clone())),
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    ));
    assert!(matches!(
        runtime.block_on(
            reopened.bus_delivery_body_bytes(receipt.recipient_id.clone(), receipt.id.clone())
        ),
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    ));
    assert!(
        runtime
            .block_on(reopened.gui_conversation_page(
                human_id.clone(),
                RETENTION_START_SEQ,
                EXPECTED_ONE as u32,
            ))
            .expect("conversation while deleting")
            .is_empty()
    );
    assert!(
        runtime
            .block_on(reopened.gui_recent_conversation_page(human_id.clone(), EXPECTED_ONE as u32))
            .expect("recent conversation while deleting")
            .is_empty()
    );
    assert!(
        runtime
            .block_on(reopened.bus_page(
                receipt.recipient_id.clone(),
                RETENTION_START_SEQ,
                EXPECTED_ONE as u32,
            ))
            .expect("page while deleting")
            .is_empty()
    );
    let owner = diesel::sql_query(
        "UPDATE bus_principals SET owner_instance = ?, owner_fence = ? WHERE id = ?",
    )
    .bind::<diesel::sql_types::Text, _>(OWNER_A)
    .bind::<diesel::sql_types::BigInt, _>(OWNER_FENCE as i64)
    .bind::<diesel::sql_types::Text, _>(&receipt.recipient_id)
    .execute(&mut connection)
    .expect("bind receipt owner");
    assert_eq!(owner, EXPECTED_ONE as usize);
    let pending = diesel::sql_query(
        "UPDATE bus_deliveries SET state = 'pending', acked_at_ms = NULL WHERE id = ?",
    )
    .bind::<diesel::sql_types::Text, _>(&receipt.id)
    .execute(&mut connection)
    .expect("mark remaining receipt pending");
    assert_eq!(pending, EXPECTED_ONE as usize);
    assert_eq!(
        runtime
            .block_on(reopened.pending_bus_delivery_sequences(receipt.recipient_id.clone()))
            .expect("pending while deleting"),
        Vec::<i64>::new()
    );
    let claim_result = runtime.block_on(reopened.claim_bus_delivery(StoredBusClaim {
        recipient_id: receipt.recipient_id.clone(),
        delivery_id: Some(receipt.id.clone()),
        owner_instance: OWNER_A.to_owned(),
        fence: OWNER_FENCE,
        lease_ms: LEASE_MILLIS,
    }));
    assert!(claim_result.expect("claim while deleting").is_none());
    let restored = diesel::sql_query(
        "UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ? WHERE id = ?",
    )
    .bind::<diesel::sql_types::BigInt, _>(RETENTION_EARLIER_SENT_AT_MS)
    .bind::<diesel::sql_types::Text, _>(&receipt.id)
    .execute(&mut connection)
    .expect("restore remaining receipt");
    assert_eq!(restored, EXPECTED_ONE as usize);
    let mut child = send(vec![RECIPIENT_ID], RETENTION_CHILD_MESSAGE_ID);
    child.parent_message_id = Some(BusMessageId(RETENTION_FANOUT_MESSAGE_ID.to_owned()));
    child.idempotency_key = RETENTION_CHILD_MESSAGE_ID.to_owned();
    let rejected = runtime.block_on(reopened.insert_bus_outbox(child));
    assert!(matches!(
        rejected,
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    ));
    let mut replay = send(vec![RECIPIENT_ID], RETENTION_FANOUT_MESSAGE_ID);
    replay.sender_id = human_id;
    replay.provenance = BusProvenance::Human;
    replay.idempotency_key = RETENTION_FANOUT_MESSAGE_ID.to_owned();
    let rejected_replay = runtime.block_on(reopened.insert_bus_outbox(replay));
    assert!(matches!(
        rejected_replay,
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    ));
    assert_eq!(table_count(&mut connection, "bus_messages"), EXPECTED_ONE);
    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, parent_message_id, hop_count, sent_at_ms) VALUES (?, ?, ?, 'agent', 'note', 'body', 'digest', ?, ?, ?, ?)")
        .bind::<diesel::sql_types::Text, _>(RETENTION_ROGUE_CHILD_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(THREAD_ID)
        .bind::<diesel::sql_types::Text, _>(SENDER_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_ROGUE_CHILD_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::BigInt, _>(RETENTION_CHILD_HOP_COUNT)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIME)
        .execute(&mut connection)
        .expect("insert direct child outside bus API");
    let interrupted = runtime.block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS));
    assert!(matches!(interrupted, Err(Error::Store { operation: RETENTION_OPERATION, .. })));
    let still_deleting = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_retention_cursor WHERE receipt_message_id = ? AND receipt_phase = ?")
        .bind::<diesel::sql_types::Text, _>(RETENTION_FANOUT_MESSAGE_ID)
        .bind::<diesel::sql_types::Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<CountRow>(&mut connection)
        .expect("delete phase after direct child");
    assert_eq!(still_deleting.count, EXPECTED_ONE);
    let removed = diesel::sql_query("DELETE FROM bus_messages WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(RETENTION_ROGUE_CHILD_MESSAGE_ID)
        .execute(&mut connection)
        .expect("remove direct child");
    assert_eq!(removed, EXPECTED_ONE as usize);
    for _ in EXPECTED_ONE as usize..RETENTION_FANOUT_DELETE_SWEEPS {
        runtime
            .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("finish receipt deletion");
    }
    assert_eq!(table_count(&mut connection, "bus_messages"), 0);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), 0);
    runtime.block_on(reopened.close()).expect("close reopened worker");
}

#[test]
fn retention_rejects_negative_ack_timestamp_after_reopen_without_deleting_receipt() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (_, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = diesel::sql_query("UPDATE bus_deliveries SET acked_at_ms = ? WHERE id = ?")
        .bind::<diesel::sql_types::BigInt, _>(CORRUPT_ACKED_AT_MS)
        .bind::<diesel::sql_types::Text, _>(&delivery_id)
        .execute(&mut open(&directory))
        .expect("corrupt acknowledged receipt");
    assert_eq!(changed, EXPECTED_ONE as usize);

    let mut connection = open(&directory);
    insert_retention_receipts(&mut connection);
    let blocked = diesel::sql_query("UPDATE bus_deliveries SET state = 'pending', acked_at_ms = NULL WHERE message_id LIKE ? || '%'")
        .bind::<diesel::sql_types::Text, _>(RETENTION_MESSAGE_PREFIX)
        .execute(&mut connection)
        .expect("block first retention batch");
    assert_eq!(blocked, BUS_RETENTION_BATCH_SIZE as usize);
    drop(connection);

    let reopened = self::worker(&directory, &clock);
    let first = runtime
        .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("scan blocked retention batch");
    assert_eq!(first.deleted, 0);
    assert!(first.recipients.is_empty());
    let swept = runtime.block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS));
    assert!(matches!(swept, Err(Error::Store { operation: RETENTION_OPERATION, .. })));
    let receipt =
        runtime.block_on(reopened.read_bus_delivery(RECIPIENT_ID.to_owned(), delivery_id));
    assert!(matches!(receipt, Err(Error::Store { .. })));
    runtime.block_on(reopened.close()).expect("close SQL worker");

    let mut connection = open(&directory);
    assert_eq!(
        table_count(&mut connection, "bus_messages"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
    assert_eq!(
        table_count(&mut connection, "bus_deliveries"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
}

#[test]
fn concurrent_claimers_never_double_claim() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let outcome = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("insert outbox");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
    drop(connection);
    let (first, second) = runtime.block_on(async {
        tokio::join!(
            worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)),
            worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)),
        )
    });
    let claims = [first.expect("first claim"), second.expect("second claim")];
    assert_eq!(claims.iter().filter(|claim| claim.is_some()).count(), 1);
    assert_eq!(claims.iter().filter(|claim| claim.is_none()).count(), 1);
    assert_eq!(outcome.seq, 1);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn stale_fence_ack_is_refused() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim delivery")
        .expect("claimed delivery");
    let outcome = runtime.block_on(worker.ack_bus_delivery(ack(
        delivery.delivery_id,
        delivery.claim_generation,
        STALE_FENCE,
    )));
    assert!(matches!(outcome, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn expired_and_backward_clock_acks_are_refused() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim delivery")
        .expect("claimed delivery");
    let receipt = ack(delivery.delivery_id, delivery.claim_generation, OWNER_FENCE);
    clock.set(BASE_TIME - 1);
    let backward = runtime.block_on(worker.ack_bus_delivery(receipt.clone()));
    assert!(matches!(
        backward,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    clock.set(AFTER_LEASE);
    let expired = runtime.block_on(worker.ack_bus_delivery(receipt.clone()));
    assert!(matches!(expired, Err(Error::AgentBus { reason: AgentBusRejection::ClaimExpired })));
    clock.set(BASE_TIME);
    let rollback = runtime.block_on(worker.ack_bus_delivery(receipt));
    assert!(matches!(
        rollback,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn owner_rotation_refuses_ack_and_release_before_lease_expiry() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim delivery")
        .expect("claimed delivery");
    let receipt = ack(delivery.delivery_id, delivery.claim_generation, OWNER_FENCE);
    let mut connection = open(&directory);
    diesel::sql_query("UPDATE bus_principals SET owner_instance = ?, owner_fence = ? WHERE id = ?")
        .bind::<diesel::sql_types::Text, _>(OWNER_B)
        .bind::<diesel::sql_types::BigInt, _>(i64::try_from(STALE_FENCE).expect("fence fits"))
        .bind::<diesel::sql_types::Text, _>(RECIPIENT_ID)
        .execute(&mut connection)
        .expect("rotate owner");
    let acknowledgment = runtime.block_on(worker.ack_bus_delivery(receipt.clone()));
    let release = runtime.block_on(worker.release_bus_delivery(receipt));
    assert!(matches!(
        acknowledgment,
        Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })
    ));
    assert!(matches!(release, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    let leased =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased'")
            .get_result::<CountRow>(&mut connection)
            .expect("leased delivery population")
            .count;
    assert_eq!(leased, EXPECTED_ONE);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn competing_gui_open_is_refused_until_owner_closes() {
    if let Some(directory) = std::env::var_os(COMPETING_GUI_DIRECTORY_ENV) {
        let competitor = open_app_sql_store(std::path::Path::new(&directory));
        assert!(matches!(
            competitor,
            Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })
        ));
        return;
    }
    let directory = scratch();
    let owner = open_app_sql_store(directory.path()).expect("first GUI store");
    let competitor = open_app_sql_store(directory.path());
    assert!(matches!(competitor, Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })));
    let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("competing_gui_open_is_refused_until_owner_closes")
        .env(COMPETING_GUI_DIRECTORY_ENV, directory.path())
        .output()
        .expect("competing process");
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stderr));
    let stdout = String::from_utf8(child.stdout).expect("child test output");
    assert_eq!(stdout.matches("test result: ok. 1 passed; 0 failed;").count(), 1, "{stdout}");
    runtime().block_on(owner.close()).expect("close GUI store");
    let successor = open_app_sql_store(directory.path()).expect("successor GUI store");
    runtime().block_on(successor.close()).expect("close successor");
}

#[test]
fn claim_rejects_a_stale_owner_fence_before_changing_delivery() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let mut stale = claim(RECIPIENT_ID, OWNER_A);
    stale.fence = STALE_FENCE;
    let rejected = runtime.block_on(worker.claim_bus_delivery(stale));
    assert!(matches!(rejected, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
    assert_eq!(table_count(&mut connection, "bus_clock_state"), EXPECTED_ONE);
    let floor = diesel::sql_query("SELECT last_seen_ms AS count FROM bus_clock_state")
        .get_result::<CountRow>(&mut connection)
        .expect("clock floor")
        .count;
    assert_eq!(floor, BASE_TIME);
    let pending =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'pending'")
            .get_result::<CountRow>(&mut connection)
            .expect("pending population")
            .count;
    assert_eq!(pending, EXPECTED_ONE);
    let delivery = runtime.block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)));
    assert!(delivery.expect("valid claim").is_some());
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn stale_claim_after_expiry_prevents_backward_clock_ack() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim")
        .expect("delivery");
    let receipt = ack(delivery.delivery_id, delivery.claim_generation, OWNER_FENCE);
    clock.set(AFTER_LEASE);
    let mut stale = claim(RECIPIENT_ID, OWNER_A);
    stale.fence = STALE_FENCE;
    let rejected = runtime.block_on(worker.claim_bus_delivery(stale));
    assert!(matches!(rejected, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    let mut connection = open(&directory);
    let floor = diesel::sql_query("SELECT last_seen_ms AS count FROM bus_clock_state")
        .get_result::<CountRow>(&mut connection)
        .expect("clock floor")
        .count;
    assert_eq!(floor, AFTER_LEASE);
    clock.set(BASE_TIME);
    let acknowledgment = runtime.block_on(worker.ack_bus_delivery(receipt));
    assert!(matches!(
        acknowledgment,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn clock_regression_fails_closed_for_every_lease_operation_and_after_reopen() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = cli_worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim")
        .expect("delivery");
    let receipt = ack(delivery.delivery_id, delivery.claim_generation, OWNER_FENCE);
    clock.set(BASE_TIME - 1);
    let claim_result = runtime.block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)));
    let ack_result = runtime.block_on(worker.ack_bus_delivery(receipt.clone()));
    let release_result = runtime.block_on(worker.release_bus_delivery(receipt));
    let sweep_result = runtime.block_on(worker.expire_bus_leases(SWEEP_LIMIT));
    assert!(matches!(
        claim_result,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    assert!(matches!(
        ack_result,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    assert!(matches!(
        release_result,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    assert!(matches!(
        sweep_result,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);
    let reopened = cli_worker(&directory, &clock);
    let reopened_result = runtime.block_on(reopened.expire_bus_leases(SWEEP_LIMIT));
    assert!(matches!(
        reopened_result,
        Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression })
    ));
    runtime.block_on(reopened.close()).expect("close reopened worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
    let leased =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased'")
            .get_result::<CountRow>(&mut connection)
            .expect("leased population")
            .count;
    assert_eq!(leased, EXPECTED_ONE);
}

#[test]
fn expired_lease_is_reclaimed_with_new_generation() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let first = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("first claim")
        .expect("claimed row");
    clock.set(AFTER_LEASE);
    let second = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("reclaim")
        .expect("reclaimed row");
    assert!(second.claim_generation > first.claim_generation);
    assert_eq!(second.attempts, EXPECTED_RECLAIM_ATTEMPTS);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn claim_reclaims_requested_lease_past_global_expiry_batch() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let first = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("first claim")
        .expect("claimed delivery");
    let mut connection = open(&directory);
    insert_expired_backlog(&mut connection);
    assert_eq!(
        table_count(&mut connection, "bus_deliveries"),
        EXPIRED_BACKLOG_COUNT + EXPECTED_ONE
    );
    drop(connection);
    clock.set(AFTER_LEASE);
    let mut requested = claim(RECIPIENT_ID, OWNER_A);
    requested.delivery_id = Some(first.delivery_id.clone());
    let reclaimed = runtime
        .block_on(worker.claim_bus_delivery(requested))
        .expect("reclaim requested delivery")
        .expect("expired requested delivery remains claimable");
    assert_eq!(reclaimed.delivery_id, first.delivery_id);
    assert_eq!(reclaimed.attempts, EXPECTED_RECLAIM_ATTEMPTS);
    assert!(reclaimed.claim_generation > first.claim_generation);
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    let remaining: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased'")
            .get_result::<CountRow>(&mut connection)
            .expect("remaining leased population")
            .count;
    assert!(remaining >= EXPIRED_BACKLOG_COUNT - CLAIM_EXPIRY_BATCH_SIZE);
}

#[test]
fn public_expiry_sweep_clamps_oversized_batch() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    insert_expired_backlog(&mut connection);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPIRED_BACKLOG_COUNT);
    drop(connection);
    let clock = Arc::new(TestClock::new(AFTER_LEASE));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let expired = runtime.block_on(worker.expire_bus_leases(u32::MAX)).expect("bounded expiry");
    assert_eq!(i64::from(expired), CLAIM_EXPIRY_BATCH_SIZE);
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    let remaining: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased'")
            .get_result::<CountRow>(&mut connection)
            .expect("remaining leased population")
            .count;
    assert_eq!(remaining, EXPIRED_BACKLOG_COUNT - CLAIM_EXPIRY_BATCH_SIZE);
}

#[test]
fn capped_expiry_sweep_drains_multiple_pages() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    insert_expired_backlog(&mut connection);
    diesel::sql_query("UPDATE bus_deliveries SET attempts = ? WHERE state = 'leased'")
        .bind::<diesel::sql_types::BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
        .execute(&mut connection)
        .expect("cap backlog attempts");
    let capped: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased' AND attempts >= ?",
    )
    .bind::<diesel::sql_types::BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
    .get_result::<CountRow>(&mut connection)
    .expect("capped lease population")
    .count;
    assert!(capped > CLAIM_EXPIRY_BATCH_SIZE * REQUIRED_SWEEP_PAGES);
    drop(connection);
    let clock = Arc::new(TestClock::new(AFTER_LEASE));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let mut expired = 0i64;
    while expired < capped {
        let page = runtime
            .block_on(worker.expire_bus_leases(u32::MAX))
            .expect("expire capped backlog page");
        assert!(page > 0);
        assert!(i64::from(page) <= CLAIM_EXPIRY_BATCH_SIZE);
        expired += i64::from(page);
    }
    assert_eq!(expired, capped);
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    let leased: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'leased'")
            .get_result::<CountRow>(&mut connection)
            .expect("remaining leased population")
            .count;
    assert_eq!(leased, NO_LEASED_DELIVERIES);
    let dead: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'dead'")
            .get_result::<CountRow>(&mut connection)
            .expect("dead population")
            .count;
    assert_eq!(dead, capped);
}

#[test]
fn attempt_cap_transitions_delivery_to_dead() {
    let directory = scratch();
    seed(&mut open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    for attempt in 0..BUS_DELIVERY_MAX_ATTEMPTS {
        clock
            .set(BASE_TIME + i64::from(attempt) * i64::try_from(LEASE_MILLIS).expect("lease fits"));
        runtime
            .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
            .expect("claim delivery")
            .expect("claimed delivery");
    }
    clock.set(
        BASE_TIME
            + i64::from(BUS_DELIVERY_MAX_ATTEMPTS)
                * i64::try_from(LEASE_MILLIS).expect("lease fits"),
    );
    runtime.block_on(worker.expire_bus_leases(SWEEP_LIMIT)).expect("expire capped lease");
    runtime.block_on(worker.close()).expect("close SQL worker");
    let mut connection = open(&directory);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), EXPECTED_ONE);
    let dead: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'dead'")
            .get_result::<CountRow>(&mut connection)
            .expect("dead population")
            .count;
    assert_eq!(dead, EXPECTED_ONE);
}

#[test]
fn filesystem_classifier_fails_closed() {
    const LINUX_FIXTURES: &[(u64, bool)] = &[
        (0xef53, true),
        (0x58465342, true),
        (0x9123683e, true),
        (0x01021994, true),
        (0xf2f52010, true),
        (0x2fc12fc1, true),
        (0x794c7630, true),
        (0xca451a4e, true),
        (0x6969, false),
        (0xff534d42, false),
        (0xfe534d42, false),
        (0x65735546, false),
        (0x9fa0, false),
        (0x01021997, false),
    ];
    const MACOS_FIXTURES: &[(&str, bool, bool)] = &[
        ("apfs", true, true),
        ("hfs", true, true),
        ("tmpfs", true, true),
        ("apfs", false, false),
        ("fuse.sshfs", true, false),
        ("nfs", true, false),
        ("smbfs", true, false),
        ("afpfs", true, false),
        ("webdav", true, false),
    ];
    assert!(!LINUX_FIXTURES.is_empty());
    assert!(!MACOS_FIXTURES.is_empty());
    assert!(LINUX_FIXTURES.iter().any(|(_, expected)| *expected));
    assert!(LINUX_FIXTURES.iter().any(|(_, expected)| !*expected));
    assert!(MACOS_FIXTURES.iter().any(|(_, _, expected)| *expected));
    assert!(MACOS_FIXTURES.iter().any(|(_, _, expected)| !*expected));
    for (kind, expected) in LINUX_FIXTURES {
        assert_eq!(store::is_local_linux_filesystem(*kind), *expected);
        let result = store::require_local_linux_filesystem(*kind);
        assert_eq!(result.is_ok(), *expected);
        if !expected {
            assert!(matches!(
                result,
                Err(Error::AgentBus { reason: AgentBusRejection::NetworkMountRefused })
            ));
        }
    }
    for (kind, local_flag, expected) in MACOS_FIXTURES {
        assert_eq!(store::is_local_macos_filesystem(kind, *local_flag), *expected);
        let result = store::require_local_macos_filesystem(kind, *local_flag);
        assert_eq!(result.is_ok(), *expected);
        if !expected {
            assert!(matches!(
                result,
                Err(Error::AgentBus { reason: AgentBusRejection::NetworkMountRefused })
            ));
        }
    }
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct DeliveryIdRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    recipient_id: String,
}

#[derive(QueryableByName)]
struct QueryPlanRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    detail: String,
}
