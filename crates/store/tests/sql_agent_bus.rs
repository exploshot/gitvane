use shared_errors::{AgentBusRejection, Error};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use store::{
    BUS_DELIVERY_MAX_ATTEMPTS, BUS_MESSAGE_MAX_BODY_BYTES, BUS_RETENTION_BATCH_SIZE, BusClock,
    BusFixture, GuiBusStore, StoredAgentRun, StoredBusAck, StoredBusClaim, StoredBusDeliveryRow,
    StoredBusMailboxRow, StoredBusMessage, StoredBusPrincipal, StoredBusRecipient,
    StoredBusRefusalKind, StoredBusRetentionCursor, StoredBusSend, StoredBusThread,
    open_app_sql_store, open_cli_bus_sql_store, open_peer_sql_store,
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
const EXPECTED_ONE: i64 = 1;
const EXPECTED_PRINCIPALS: i64 = 3;
const EXPECTED_RECLAIM_ATTEMPTS: u32 = 2;
const OWNER_FENCE: u64 = 1;
const STALE_FENCE: u64 = 2;
const COMPETING_GUI_DIRECTORY_ENV: &str = "NGG535_COMPETING_GUI_DIRECTORY";
const CLAIM_EXPIRY_BATCH_SIZE: i64 = 256;
const REQUIRED_SWEEP_PAGES: i64 = 2;
const EXPIRED_BACKLOG_COUNT: i64 = 513;
const BACKLOG_LEASE_MILLIS: i64 = 1;
const NO_LEASED_DELIVERIES: i64 = 0;
const MCP_RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ACKED_STATE: &str = "acked";
const PENDING_STATE: &str = "pending";
const LEASED_STATE: &str = "leased";
const DEAD_STATE: &str = "dead";
const HELD_STATE: &str = "held";
const CORRUPT_ACKED_AT_MS: i64 = -1;
const RETENTION_CUTOFF_MS: i64 = BASE_TIME + 1;
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const RETENTION_EARLIER_SENT_AT_MS: i64 = BASE_TIME - 1;
const RETENTION_MESSAGE_PREFIX: &str = "retention-message-";
const RETENTION_START_SEQ: i64 = 0;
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
const MIGRATED_SESSION_ID: &str = "resumed-session";
const MIGRATED_SESSION_PRINCIPAL_ID: &str = "resumed-session-principal";
const MIGRATED_MESSAGE_ID: &str = "migrated-session-message";
const MIGRATED_DELIVERY_ID: &str = "migrated-session-delivery";
const INITIAL_MAILBOX_REVISION: i64 = 0;
const EXPECTED_MAILBOX_COUNT: usize = 2;
const EXPECTED_RUN_MAILBOX_REVISION: i64 = 2;
const EXPECTED_SESSION_MAILBOX_REVISION: i64 = 2;
const MAILBOX_PENDING_CAP: u32 = 50;
const SEEDED_CREATED_AT_MS: i64 = 1;
const SEEDED_PENDING_CAP: i64 = 50;
const RUN_GROUP_ID: &str = "group";
const AGENT_RUN_KIND: &str = "agent_run";
const AGENT_SESSION_KIND: &str = "agent_session";
const ACCEPT_MODE: &str = "accept";
const HOLD_MODE: &str = "hold";
const REFUSED_STATE: &str = "refused";
const RECIPIENT_RETIRED_REASON: &str = "recipient_retired";
const NOTE_KIND: &str = "note";
const AGENT_PROVENANCE: &str = "agent";
const HUMAN_PROVENANCE: &str = "human";
const HELD_SESSION_THREAD_ID: &str = "held-session-thread";
const HELD_SESSION_MESSAGE_ID: &str = "held-session-message";
const HELD_SESSION_DELIVERY_ID: &str = "held-session-delivery";
const NEXT_SESSION_ID: &str = "session-next";
const RETIRED_AT_MS: i64 = 2;
const FIXTURE_BODY: &str = "body";
const FIXTURE_DIGEST: &str = "digest";
const LEASE_ID: &str = "lease";
const RUN_REPOSITORY_ID: &str = "repo";
const RUN_KIND: &str = "local_task";
const RUN_TASK_REF: &str = "task";
const RUN_STATE: &str = "running";
const RUN_ISOLATION: &str = "micro_vm";
const RUN_DISPOSITION: &str = "active";
const PLAIN_SESSION_ID: &str = "session";
const PLAIN_SESSION_PRINCIPAL_ID: &str = "session-principal";
const MIGRATION_THREAD_ID: &str = "migration-thread";
const HELD_SESSION_KEY: &str = "held-session-key";
const BACKLOG_DELIVERY_PREFIX: &str = "backlog-delivery-";

#[test]
fn session_inbox_binds_running_resumed_run_owner_for_listing_and_claiming() {
    let directory = scratch();
    let connection = open(&directory);
    connection.put_run(&run(true, Some(MIGRATED_SESSION_ID))).expect("running resumed run");
    connection.put_principal(&run_principal()).expect("run principal");
    connection
        .put_principal(&StoredBusPrincipal {
            owner_instance: Some(OWNER_A.to_owned()),
            owner_fence: OWNER_FENCE as i64,
            ..session_principal(MIGRATED_SESSION_PRINCIPAL_ID, MIGRATED_SESSION_ID)
        })
        .expect("session principal");
    connection.put_mailbox(&mailbox(MCP_RUN_ID, ACCEPT_MODE)).expect("run mailbox");
    connection
        .put_mailbox(&mailbox(MIGRATED_SESSION_PRINCIPAL_ID, ACCEPT_MODE))
        .expect("session mailbox");
    assert_eq!(table_count(&connection, "agent_runs"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_principals"), EXPECTED_MAILBOX_COUNT as i64);
    let principals = connection.principals().expect("principal population");
    let principal = principals
        .iter()
        .find(|row| row.id == MIGRATED_SESSION_PRINCIPAL_ID)
        .expect("session principal row");
    assert_eq!(principal.owner_instance.as_deref(), Some(OWNER_A));
    assert_eq!(principal.owner_fence, OWNER_FENCE as i64);
    assert_eq!(table_count(&connection, "bus_mailboxes"), EXPECTED_MAILBOX_COUNT as i64);

    connection.put_thread(&thread(MIGRATION_THREAD_ID)).expect("migration thread");
    let seq = connection
        .append_message(StoredBusMessage {
            thread_id: MIGRATION_THREAD_ID.to_owned(),
            ..stored_message(
                MIGRATED_MESSAGE_ID,
                "migrated-session-key",
                MCP_RUN_ID,
                AGENT_PROVENANCE,
                1,
            )
        })
        .expect("message for migrated session");
    connection
        .put_delivery(stored_delivery(
            MIGRATED_DELIVERY_ID,
            MIGRATED_MESSAGE_ID,
            seq,
            MIGRATED_SESSION_PRINCIPAL_ID,
            PENDING_STATE,
        ))
        .expect("delivery for migrated session");
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);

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
    connection
        .put_retention_cursor(&StoredBusRetentionCursor {
            receipt_message_id: Some(MIGRATED_MESSAGE_ID.to_owned()),
            receipt_phase: Some(RETENTION_DELETE_PHASE.to_owned()),
            ..connection.retention_cursor().expect("retention cursor")
        })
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
    let connection = open(&directory);
    connection.put_run(&run(false, Some(HELD_SESSION_CLI_ID))).expect("held session run");
    connection
        .put_principal(&session_principal(HELD_SESSION_ID, HELD_SESSION_CLI_ID))
        .expect("held session principal");
    connection.put_mailbox(&mailbox(HELD_SESSION_ID, HOLD_MODE)).expect("held session mailbox");
    connection.put_thread(&thread(HELD_SESSION_THREAD_ID)).expect("held session thread");
    let seq = connection
        .append_message(StoredBusMessage {
            thread_id: HELD_SESSION_THREAD_ID.to_owned(),
            ..stored_message(
                HELD_SESSION_MESSAGE_ID,
                HELD_SESSION_KEY,
                HELD_SESSION_ID,
                AGENT_PROVENANCE,
                1,
            )
        })
        .expect("held session message");
    connection
        .put_delivery(stored_delivery(
            HELD_SESSION_DELIVERY_ID,
            HELD_SESSION_MESSAGE_ID,
            seq,
            HELD_SESSION_ID,
            HELD_STATE,
        ))
        .expect("held session delivery");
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
    let held_before_session_change =
        delivery_state_count(&connection, HELD_SESSION_DELIVERY_ID, HELD_STATE);
    assert_eq!(held_before_session_change, EXPECTED_ONE);

    connection.put_run(&run(false, Some(NEXT_SESSION_ID))).expect("change current session");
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

    connection.put_run(&run(false, Some(HELD_SESSION_CLI_ID))).expect("restore session binding");
    connection
        .put_principal(&StoredBusPrincipal {
            retired_at_ms: Some(RETIRED_AT_MS),
            ..session_principal(HELD_SESSION_ID, HELD_SESSION_CLI_ID)
        })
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
    let held = delivery_state_count(&connection, HELD_SESSION_DELIVERY_ID, HELD_STATE);
    assert_eq!(held, EXPECTED_ONE);
}

#[test]
fn binding_run_principal_requires_live_fence_and_owner() {
    let directory = scratch();
    let connection = open(&directory);
    connection.put_run(&run(true, None)).expect("seed running run");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let rejected = runtime().block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), STALE_FENCE));
    assert!(matches!(rejected, Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })));
    assert_eq!(table_count(&connection, "bus_principals"), 0);
    let binding = runtime()
        .block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), OWNER_FENCE))
        .expect("bind run");
    assert_eq!(binding.principal_id, MCP_RUN_ID);
    assert_eq!(binding.owner_instance, OWNER_A);
    assert_eq!(table_count(&connection, "bus_principals"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_mailboxes"), EXPECTED_ONE);
}

#[test]
fn binding_run_refreshes_current_session_owner() {
    let directory = scratch();
    let connection = open(&directory);
    connection.put_run(&run(true, Some(PLAIN_SESSION_ID))).expect("session run");
    connection
        .put_principal(&session_principal(PLAIN_SESSION_PRINCIPAL_ID, PLAIN_SESSION_ID))
        .expect("session principal");
    let bus = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    runtime()
        .block_on(bus.bind_run_principal(MCP_RUN_ID.to_owned(), OWNER_FENCE))
        .expect("bind run and session");
    let owned = connection
        .principals()
        .expect("session owner population")
        .iter()
        .filter(|row| {
            row.id == PLAIN_SESSION_PRINCIPAL_ID
                && row.owner_instance.as_deref() == Some(OWNER_A)
                && row.owner_fence == OWNER_FENCE as i64
        })
        .count();
    assert_eq!(owned, EXPECTED_ONE as usize);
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

fn open(directory: &TempDir) -> BusFixture {
    BusFixture::open(directory.path()).expect("bus fixture")
}

fn principal(id: &str) -> StoredBusPrincipal {
    StoredBusPrincipal {
        id: id.to_owned(),
        kind: AGENT_RUN_KIND.to_owned(),
        run_id: None,
        session_id: None,
        repository_id: None,
        owner_instance: None,
        owner_fence: 0,
        created_at_ms: SEEDED_CREATED_AT_MS,
        retired_at_ms: None,
    }
}

fn run_principal() -> StoredBusPrincipal {
    StoredBusPrincipal { run_id: Some(MCP_RUN_ID.to_owned()), ..principal(MCP_RUN_ID) }
}

fn session_principal(id: &str, session_id: &str) -> StoredBusPrincipal {
    StoredBusPrincipal {
        kind: AGENT_SESSION_KIND.to_owned(),
        run_id: Some(MCP_RUN_ID.to_owned()),
        session_id: Some(session_id.to_owned()),
        ..principal(id)
    }
}

fn mailbox(principal_id: &str, mode: &str) -> StoredBusMailboxRow {
    StoredBusMailboxRow {
        principal_id: principal_id.to_owned(),
        mode: mode.to_owned(),
        pending_cap: SEEDED_PENDING_CAP,
        changed_at_ms: SEEDED_CREATED_AT_MS,
        revision: INITIAL_MAILBOX_REVISION,
    }
}

fn thread(id: &str) -> StoredBusThread {
    StoredBusThread {
        id: id.to_owned(),
        kind: NOTE_KIND.to_owned(),
        repository_id: None,
        review_ref: None,
        created_at_ms: SEEDED_CREATED_AT_MS,
        closed_at_ms: None,
    }
}

fn run(leased: bool, session_id: Option<&str>) -> StoredAgentRun {
    StoredAgentRun {
        run_id: MCP_RUN_ID.to_owned(),
        run_group_id: RUN_GROUP_ID.to_owned(),
        repository_id: RUN_REPOSITORY_ID.to_owned(),
        worktree_id: None,
        worktree_path: None,
        worktree_admin_identity: None,
        kind: RUN_KIND.to_owned(),
        task_ref: RUN_TASK_REF.to_owned(),
        state: RUN_STATE.to_owned(),
        required_isolation: RUN_ISOLATION.to_owned(),
        actual_isolation: None,
        attempt: 0,
        revision: 0,
        lease_id: leased.then(|| LEASE_ID.to_owned()),
        lease_fence: leased.then_some(OWNER_FENCE as i64),
        owner_instance_id: leased.then(|| OWNER_A.to_owned()),
        disposition: RUN_DISPOSITION.to_owned(),
        failure_code: None,
        created_at_ms: SEEDED_CREATED_AT_MS,
        updated_at_ms: SEEDED_CREATED_AT_MS,
        ended_at_ms: None,
        input_json: None,
        source_worktree_path: None,
        waiting_reset_at_ms: None,
        resume_session_id: session_id.map(str::to_owned),
        display_name: None,
        provider: None,
        ticket_ref: None,
    }
}

fn stored_message(
    id: &str,
    key: &str,
    sender_id: &str,
    provenance: &str,
    sent_at_ms: i64,
) -> StoredBusMessage {
    StoredBusMessage {
        seq: 0,
        id: id.to_owned(),
        thread_id: THREAD_ID.to_owned(),
        sender_id: sender_id.to_owned(),
        provenance: provenance.to_owned(),
        kind: NOTE_KIND.to_owned(),
        body: FIXTURE_BODY.to_owned(),
        body_digest: FIXTURE_DIGEST.to_owned(),
        idempotency_key: key.to_owned(),
        parent_message_id: None,
        hop_count: 0,
        sent_at_ms,
    }
}

fn stored_delivery(
    id: &str,
    message_id: &str,
    message_seq: i64,
    recipient_id: &str,
    state: &str,
) -> StoredBusDeliveryRow {
    StoredBusDeliveryRow {
        id: id.to_owned(),
        message_id: message_id.to_owned(),
        message_seq,
        recipient_id: recipient_id.to_owned(),
        state: state.to_owned(),
        attempts: 0,
        claim_generation: 0,
        lease_owner: None,
        lease_fence: None,
        claimed_at_ms: None,
        leased_until_ms: None,
        acked_at_ms: None,
        refusal_reason: None,
    }
}

fn seed(fixture: &BusFixture) {
    let recipient = StoredBusPrincipal {
        owner_instance: Some(OWNER_A.to_owned()),
        owner_fence: OWNER_FENCE as i64,
        ..principal(RECIPIENT_ID)
    };
    fixture
        .put_principals(&[principal(SENDER_ID), recipient, principal(RECIPIENT_TWO_ID)])
        .expect("seed bus principals");
    fixture.put_mailbox(&mailbox(RECIPIENT_ID, ACCEPT_MODE)).expect("seed recipient mailbox");
    fixture.put_mailbox(&mailbox(RECIPIENT_TWO_ID, ACCEPT_MODE)).expect("seed second mailbox");
    fixture.put_thread(&thread(THREAD_ID)).expect("seed bus thread");
}

fn amend_deliveries(
    fixture: &BusFixture,
    select: impl Fn(&StoredBusDeliveryRow) -> bool,
    apply: impl Fn(&mut StoredBusDeliveryRow),
) -> usize {
    let amended: Vec<StoredBusDeliveryRow> = fixture
        .deliveries()
        .expect("delivery population")
        .into_iter()
        .filter(|row| select(row))
        .map(|mut row| {
            apply(&mut row);
            row
        })
        .collect();
    let count = amended.len();
    fixture.put_deliveries(amended).expect("amend deliveries");
    count
}

fn table_count(fixture: &BusFixture, table: &str) -> i64 {
    let population = match table {
        "bus_principals" => fixture.principals().expect("principal population").len(),
        "bus_mailboxes" => fixture.mailboxes().expect("mailbox population").len(),
        "bus_messages" => fixture.messages().expect("message population").len(),
        "bus_deliveries" => fixture.deliveries().expect("delivery population").len(),
        "agent_runs" => fixture.runs().expect("run population").len(),
        other => panic!("unknown table {other}"),
    };
    population as i64
}

fn state_count(fixture: &BusFixture, state: &str) -> i64 {
    fixture
        .deliveries()
        .expect("delivery population")
        .iter()
        .filter(|row| row.state == state)
        .count() as i64
}

fn delivery_state_count(fixture: &BusFixture, id: &str, state: &str) -> i64 {
    fixture
        .deliveries()
        .expect("delivery population")
        .iter()
        .filter(|row| row.id == id && row.state == state)
        .count() as i64
}

fn fanout_receipts(fixture: &BusFixture) -> Vec<StoredBusDeliveryRow> {
    let mut receipts: Vec<StoredBusDeliveryRow> = fixture
        .deliveries()
        .expect("delivery population")
        .into_iter()
        .filter(|row| row.message_id == RETENTION_FANOUT_MESSAGE_ID)
        .collect();
    receipts.sort_by(|left, right| left.id.cmp(&right.id));
    receipts
}

fn last_fanout_receipt_id(fixture: &BusFixture) -> String {
    fanout_receipts(fixture).pop().expect("fanout receipt").id
}

fn first_fanout_receipt(fixture: &BusFixture) -> StoredBusDeliveryRow {
    fanout_receipts(fixture).into_iter().next().expect("remaining receipt")
}

fn is_deleting(fixture: &BusFixture) -> bool {
    let cursor = fixture.retention_cursor().expect("retention cursor");
    cursor.receipt_message_id.as_deref() == Some(RETENTION_FANOUT_MESSAGE_ID)
        && cursor.receipt_phase.as_deref() == Some(RETENTION_DELETE_PHASE)
}

fn insert_fanout(fixture: &BusFixture, sender_id: &str, provenance: &str) {
    let principals: Vec<StoredBusPrincipal> = (1..=RETENTION_FANOUT_RECEIPTS)
        .map(|value| principal(&format!("{RETENTION_FANOUT_PRINCIPAL_PREFIX}{value}")))
        .collect();
    fixture.put_principals(&principals).expect("insert fanout principals");
    let seq = fixture
        .append_message(stored_message(
            RETENTION_FANOUT_MESSAGE_ID,
            RETENTION_FANOUT_MESSAGE_ID,
            sender_id,
            provenance,
            RETENTION_EARLIER_SENT_AT_MS,
        ))
        .expect("insert fanout message");
    let receipts = principals
        .iter()
        .map(|recipient| StoredBusDeliveryRow {
            acked_at_ms: Some(RETENTION_EARLIER_SENT_AT_MS),
            ..stored_delivery(
                &format!("{RETENTION_FANOUT_DELIVERY_PREFIX}{}", recipient.id),
                RETENTION_FANOUT_MESSAGE_ID,
                seq,
                &recipient.id,
                ACKED_STATE,
            )
        })
        .collect();
    fixture.put_deliveries(receipts).expect("insert fanout receipts");
}

fn insert_retention_receipts(fixture: &BusFixture) {
    insert_retention_batch(
        fixture,
        RETENTION_MESSAGE_PREFIX,
        i64::from(BUS_RETENTION_BATCH_SIZE),
        RETENTION_EARLIER_SENT_AT_MS,
    );
    assert_eq!(
        table_count(fixture, "bus_messages"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
    assert_eq!(
        table_count(fixture, "bus_deliveries"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
}

fn insert_retention_batch(fixture: &BusFixture, prefix: &str, count: i64, sent_at_ms: i64) {
    assert!(count > 0);
    let messages = (1..=count)
        .map(|value| {
            stored_message(
                &format!("{prefix}{value}"),
                &format!("{prefix}{value}"),
                SENDER_ID,
                AGENT_PROVENANCE,
                sent_at_ms,
            )
        })
        .collect();
    let sequences = fixture.append_messages(messages).expect("insert retention batch messages");
    assert_eq!(sequences.len(), count as usize);
    let receipts = (1..=count)
        .zip(sequences)
        .map(|(value, seq)| StoredBusDeliveryRow {
            acked_at_ms: Some(sent_at_ms),
            ..stored_delivery(
                &format!("{prefix}delivery-{value}"),
                &format!("{prefix}{value}"),
                seq,
                RECIPIENT_ID,
                ACKED_STATE,
            )
        })
        .collect();
    fixture.put_deliveries(receipts).expect("insert retention batch deliveries");
}

fn insert_expired_backlog(fixture: &BusFixture) {
    let messages = (1..=EXPIRED_BACKLOG_COUNT)
        .map(|value| {
            stored_message(
                &format!("backlog-message-{value}"),
                &format!("backlog-key-{value}"),
                SENDER_ID,
                AGENT_PROVENANCE,
                BASE_TIME,
            )
        })
        .collect();
    let sequences = fixture.append_messages(messages).expect("insert backlog messages");
    let leases = (1..=EXPIRED_BACKLOG_COUNT)
        .zip(sequences)
        .map(|(value, seq)| StoredBusDeliveryRow {
            attempts: 1,
            claim_generation: 1,
            lease_owner: Some(OWNER_A.to_owned()),
            lease_fence: Some(OWNER_FENCE as i64),
            claimed_at_ms: Some(BASE_TIME),
            leased_until_ms: Some(BASE_TIME + BACKLOG_LEASE_MILLIS),
            ..stored_delivery(
                &format!("{BACKLOG_DELIVERY_PREFIX}{value}"),
                &format!("backlog-message-{value}"),
                seq,
                RECIPIENT_TWO_ID,
                LEASED_STATE,
            )
        })
        .collect();
    fixture.put_deliveries(leases).expect("insert backlog deliveries");
    let inserted = fixture
        .deliveries()
        .expect("backlog delivery population")
        .iter()
        .filter(|row| row.id.starts_with(BACKLOG_DELIVERY_PREFIX))
        .count() as i64;
    assert!(inserted > CLAIM_EXPIRY_BATCH_SIZE * REQUIRED_SWEEP_PAGES);
    assert_eq!(inserted, EXPIRED_BACKLOG_COUNT);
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

#[test]
fn outbox_is_atomic_and_idempotent() {
    let directory = scratch();
    seed(&open(&directory));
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
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn idempotent_resend_preserves_recipient_retired_refusal() {
    let directory = scratch();
    seed(&open(&directory));
    let worker = worker(&directory, &Arc::new(TestClock::new(BASE_TIME)));
    let runtime = runtime();
    let first = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("pending send");
    assert!(first.refusals.is_empty());
    let connection = open(&directory);
    let changed = amend_deliveries(
        &connection,
        |row| row.message_id == first.message_id.0,
        |row| {
            row.state = REFUSED_STATE.to_owned();
            row.refusal_reason = Some(RECIPIENT_RETIRED_REASON.to_owned());
        },
    );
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
    seed(&open(&directory));
    let sql = Arc::new(open_app_sql_store(directory.path()).expect("GUI SQL store"));
    let bus = sql.bus().expect("bus capability");
    let runtime = runtime();
    let sent = runtime.block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)));
    assert!(sent.is_ok());
    runtime.block_on(sql.close()).expect("close GUI writer");
    let closed = runtime.block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], "second-id")));
    assert!(closed.is_err());
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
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
    seed(&open(&directory));
    let gui = Arc::new(open_app_sql_store(directory.path()).expect("GUI SQL store"));
    let cli = Arc::new(open_cli_bus_sql_store(directory.path()).expect("CLI SQL store"));
    let bus = cli.bus().expect("CLI bus capability");
    let runtime = runtime();
    runtime
        .block_on(bus.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("CLI bus send");
    runtime.block_on(cli.close()).expect("close CLI store");
    runtime.block_on(gui.close()).expect("close GUI store");
    assert_eq!(table_count(&open(&directory), "bus_messages"), EXPECTED_ONE);
}

#[test]
fn pending_delivery_sequences_include_every_visible_message_in_order() {
    let directory = scratch();
    seed(&open(&directory));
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
    assert_eq!(table_count(&open(&directory), "bus_deliveries"), expected.len() as i64);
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
    let connection = open(&directory);
    connection.put_run(&run(false, Some(HELD_SESSION_CLI_ID))).expect("run");
    connection.put_principal(&run_principal()).expect("run principal");
    connection
        .put_principal(&session_principal(HELD_SESSION_ID, HELD_SESSION_CLI_ID))
        .expect("session principal");
    connection.put_mailbox(&mailbox(MCP_RUN_ID, ACCEPT_MODE)).expect("run mailbox");
    connection.put_mailbox(&mailbox(HELD_SESSION_ID, ACCEPT_MODE)).expect("session mailbox");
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
    connection.put_run(&run(false, Some(NEXT_SESSION_ID))).expect("change current session");
    let current = runtime
        .block_on(bus.run_mailbox_revisions(MCP_RUN_ID.to_owned()))
        .expect("current revisions");
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].principal_id, MCP_RUN_ID);
}

#[test]
fn duplicate_key_conflicts_on_provenance_and_recipient_set_or_state() {
    let directory = scratch();
    seed(&open(&directory));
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
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn delivery_insert_failure_rolls_back_message_and_deliveries() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let result = runtime.block_on(
        worker.insert_bus_outbox(send(vec![RECIPIENT_ID, MISSING_RECIPIENT_ID], MESSAGE_ID)),
    );
    assert!(result.is_err());
    runtime.block_on(worker.close()).expect("close SQL worker");
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_principals"), EXPECTED_PRINCIPALS);
    assert_eq!(table_count(&connection, "bus_messages"), 0);
    assert_eq!(table_count(&connection, "bus_deliveries"), 0);
}

#[test]
fn oversized_body_is_refused_before_insertion() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let mut outbound = send(vec![RECIPIENT_ID], MESSAGE_ID);
    outbound.body = "x".repeat(BUS_MESSAGE_MAX_BODY_BYTES + 1);
    let result = runtime.block_on(worker.insert_bus_outbox(outbound));
    assert!(matches!(result, Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge })));
    runtime.block_on(worker.close()).expect("close SQL worker");
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_principals"), EXPECTED_PRINCIPALS);
    assert_eq!(table_count(&connection, "bus_messages"), 0);
}

#[test]
fn unread_delivery_survives_reopen() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    {
        let worker = worker(&directory, &clock);
        runtime
            .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
            .expect("insert outbox");
        runtime.block_on(worker.close()).expect("close SQL worker");
    }
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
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
    seed(&open(&directory));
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
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (human_id, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = amend_deliveries(
        &open(&directory),
        |row| row.id == delivery_id,
        |row| row.acked_at_ms = None,
    );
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
    seed(&open(&directory));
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

    let changed = amend_deliveries(
        &open(&directory),
        |row| row.id == delivery_id,
        |row| row.acked_at_ms = None,
    );
    assert_eq!(changed, EXPECTED_ONE as usize);

    let reopened = self::worker(&directory, &clock);
    let page = runtime.block_on(reopened.bus_page(RECIPIENT_ID.to_owned(), 0, EXPECTED_ONE as u32));
    assert!(matches!(page, Err(Error::Store { operation: PAGE_OPERATION, .. })));
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn retention_rejects_missing_ack_timestamp_after_reopen_without_deleting_receipt() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (_, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = amend_deliveries(
        &open(&directory),
        |row| row.id == delivery_id,
        |row| row.acked_at_ms = None,
    );
    assert_eq!(changed, EXPECTED_ONE as usize);

    let connection = open(&directory);
    insert_retention_receipts(&connection);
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

    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
}

#[test]
fn retention_wraps_to_eligible_earlier_message_while_new_batches_arrive() {
    let directory = scratch();
    let connection = open(&directory);
    seed(&connection);
    insert_retention_batch(
        &connection,
        RETENTION_STALLED_PREFIX,
        EXPECTED_ONE,
        RETENTION_STALLED_SENT_AT_MS,
    );
    insert_retention_batch(
        &connection,
        RETENTION_INITIAL_PREFIX,
        RETENTION_INITIAL_ACKED_COUNT,
        RETENTION_EARLIER_SENT_AT_MS,
    );
    let stalled_id = format!("{RETENTION_STALLED_PREFIX}{EXPECTED_ONE}");
    let blocked = amend_deliveries(
        &connection,
        |row| row.message_id == stalled_id,
        |row| {
            row.state = PENDING_STATE.to_owned();
            row.acked_at_ms = None;
        },
    );
    assert_eq!(blocked, EXPECTED_ONE as usize);
    assert_eq!(
        table_count(&connection, "bus_messages"),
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
        table_count(&connection, "bus_messages"),
        EXPECTED_ONE + i64::from(BUS_RETENTION_BATCH_SIZE)
    );
    runtime.block_on(worker.close()).expect("close SQL worker during retention cycle");
    drop(worker);

    let eligible = amend_deliveries(
        &connection,
        |row| row.message_id == stalled_id,
        |row| {
            row.state = ACKED_STATE.to_owned();
            row.acked_at_ms = Some(RETENTION_STALLED_SENT_AT_MS);
        },
    );
    assert_eq!(eligible, EXPECTED_ONE as usize);

    let worker = self::worker(&directory, &clock);
    for batch in 0..RETENTION_STREAM_BATCHES {
        let prefix = format!("{RETENTION_STREAM_PREFIX}{batch}-");
        insert_retention_batch(
            &connection,
            &prefix,
            i64::from(BUS_RETENTION_BATCH_SIZE),
            RETENTION_STREAM_SENT_AT_MS,
        );
        assert!(table_count(&connection, "bus_messages") > i64::from(BUS_RETENTION_BATCH_SIZE));
        let swept = runtime
            .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("scan while newer receipts arrive");
        if batch == 0 {
            assert_eq!(swept.deleted, BUS_RETENTION_BATCH_SIZE);
        }
    }
    let remaining = connection
        .messages()
        .expect("earlier message population")
        .iter()
        .filter(|message| message.id == stalled_id)
        .count();
    assert_eq!(remaining, 0);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn retention_bounds_high_fanout_receipts_across_reopen_and_validates_before_delete() {
    let directory = scratch();
    let connection = open(&directory);
    seed(&connection);
    insert_fanout(&connection, SENDER_ID, AGENT_PROVENANCE);
    assert!(RETENTION_FANOUT_RECEIPTS > i64::from(BUS_RETENTION_BATCH_SIZE));
    assert_eq!(table_count(&connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);
    let last_receipt = last_fanout_receipt_id(&connection);
    let changed =
        amend_deliveries(&connection, |row| row.id == last_receipt, |row| row.acked_at_ms = None);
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
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);
    let repaired = amend_deliveries(
        &connection,
        |row| row.id == last_receipt,
        |row| row.acked_at_ms = Some(RETENTION_EARLIER_SENT_AT_MS),
    );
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
        let next = table_count(&connection, "bus_deliveries");
        let removed = remaining - next;
        assert!(removed > 0);
        assert!(removed <= i64::from(BUS_RETENTION_BATCH_SIZE));
        assert_eq!(result.recipients.len(), removed as usize);
        remaining = next;
    }
    assert_eq!(remaining, 0);
    assert_eq!(table_count(&connection, "bus_messages"), 0);
    runtime.block_on(reopened.close()).expect("close SQL worker");
}

#[test]
fn retention_hides_partially_deleted_message_and_rejects_child_between_sweeps() {
    let directory = scratch();
    let connection = open(&directory);
    seed(&connection);
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let human_id = runtime.block_on(worker.register_gui_human()).expect("register GUI human");
    insert_fanout(&connection, &human_id, HUMAN_PROVENANCE);
    assert!(RETENTION_FANOUT_RECEIPTS > i64::from(BUS_RETENTION_BATCH_SIZE));
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    assert_eq!(table_count(&connection, "bus_deliveries"), RETENTION_FANOUT_RECEIPTS);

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
    assert!(is_deleting(&connection));
    let first = runtime
        .block_on(worker.sweep_bus_retention(RETENTION_CUTOFF_MS))
        .expect("delete first receipt page");
    assert_eq!(first.deleted, 0);
    assert_eq!(first.recipients.len(), BUS_RETENTION_BATCH_SIZE as usize);
    assert_eq!(
        table_count(&connection, "bus_deliveries"),
        RETENTION_FANOUT_RECEIPTS - i64::from(BUS_RETENTION_BATCH_SIZE)
    );
    runtime.block_on(worker.close()).expect("close worker between delete pages");
    drop(worker);

    let receipt = first_fanout_receipt(&connection);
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
    connection
        .put_principal(&StoredBusPrincipal {
            owner_instance: Some(OWNER_A.to_owned()),
            owner_fence: OWNER_FENCE as i64,
            ..principal(&receipt.recipient_id)
        })
        .expect("bind receipt owner");
    let pending = amend_deliveries(
        &connection,
        |row| row.id == receipt.id,
        |row| {
            row.state = PENDING_STATE.to_owned();
            row.acked_at_ms = None;
        },
    );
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
    let restored = amend_deliveries(
        &connection,
        |row| row.id == receipt.id,
        |row| {
            row.state = ACKED_STATE.to_owned();
            row.acked_at_ms = Some(RETENTION_EARLIER_SENT_AT_MS);
        },
    );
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
    assert_eq!(table_count(&connection, "bus_messages"), EXPECTED_ONE);
    connection
        .append_message(StoredBusMessage {
            parent_message_id: Some(RETENTION_FANOUT_MESSAGE_ID.to_owned()),
            hop_count: RETENTION_CHILD_HOP_COUNT,
            ..stored_message(
                RETENTION_ROGUE_CHILD_MESSAGE_ID,
                RETENTION_ROGUE_CHILD_MESSAGE_ID,
                SENDER_ID,
                AGENT_PROVENANCE,
                BASE_TIME,
            )
        })
        .expect("insert direct child outside bus API");
    let interrupted = runtime.block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS));
    assert!(matches!(interrupted, Err(Error::Store { operation: RETENTION_OPERATION, .. })));
    assert!(is_deleting(&connection));
    connection.delete_message(RETENTION_ROGUE_CHILD_MESSAGE_ID).expect("remove direct child");
    for _ in EXPECTED_ONE as usize..RETENTION_FANOUT_DELETE_SWEEPS {
        runtime
            .block_on(reopened.sweep_bus_retention(RETENTION_CUTOFF_MS))
            .expect("finish receipt deletion");
    }
    assert_eq!(table_count(&connection, "bus_messages"), 0);
    assert_eq!(table_count(&connection, "bus_deliveries"), 0);
    runtime.block_on(reopened.close()).expect("close reopened worker");
}

#[test]
fn retention_rejects_negative_ack_timestamp_after_reopen_without_deleting_receipt() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let runtime = runtime();
    let worker = worker(&directory, &clock);
    let (_, delivery_id) = acknowledged_gui_delivery(&worker, &runtime);
    runtime.block_on(worker.close()).expect("close SQL worker");
    drop(worker);

    let changed = amend_deliveries(
        &open(&directory),
        |row| row.id == delivery_id,
        |row| row.acked_at_ms = Some(CORRUPT_ACKED_AT_MS),
    );
    assert_eq!(changed, EXPECTED_ONE as usize);

    let connection = open(&directory);
    insert_retention_receipts(&connection);
    let blocked = amend_deliveries(
        &connection,
        |row| row.message_id.starts_with(RETENTION_MESSAGE_PREFIX),
        |row| {
            row.state = PENDING_STATE.to_owned();
            row.acked_at_ms = None;
        },
    );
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

    let connection = open(&directory);
    assert_eq!(
        table_count(&connection, "bus_messages"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
    assert_eq!(
        table_count(&connection, "bus_deliveries"),
        i64::from(BUS_RETENTION_BATCH_SIZE) + EXPECTED_ONE
    );
}

#[test]
fn concurrent_claimers_never_double_claim() {
    let directory = scratch();
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let outcome = runtime
        .block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID)))
        .expect("insert outbox");
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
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
    seed(&open(&directory));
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
    seed(&open(&directory));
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
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let delivery = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("claim delivery")
        .expect("claimed delivery");
    let receipt = ack(delivery.delivery_id, delivery.claim_generation, OWNER_FENCE);
    let connection = open(&directory);
    connection
        .put_principal(&StoredBusPrincipal {
            owner_instance: Some(OWNER_B.to_owned()),
            owner_fence: i64::try_from(STALE_FENCE).expect("fence fits"),
            ..principal(RECIPIENT_ID)
        })
        .expect("rotate owner");
    let acknowledgment = runtime.block_on(worker.ack_bus_delivery(receipt.clone()));
    let release = runtime.block_on(worker.release_bus_delivery(receipt));
    assert!(matches!(
        acknowledgment,
        Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })
    ));
    assert!(matches!(release, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    let leased = state_count(&connection, LEASED_STATE);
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
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let mut stale = claim(RECIPIENT_ID, OWNER_A);
    stale.fence = STALE_FENCE;
    let rejected = runtime.block_on(worker.claim_bus_delivery(stale));
    assert!(matches!(rejected, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
    let floor = connection.clock_floor().expect("clock floor");
    assert_eq!(floor, BASE_TIME);
    let pending = state_count(&connection, PENDING_STATE);
    assert_eq!(pending, EXPECTED_ONE);
    let delivery = runtime.block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)));
    assert!(delivery.expect("valid claim").is_some());
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn stale_claim_after_expiry_prevents_backward_clock_ack() {
    let directory = scratch();
    seed(&open(&directory));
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
    let connection = open(&directory);
    let floor = connection.clock_floor().expect("clock floor");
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
    seed(&open(&directory));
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
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
    let leased = state_count(&connection, LEASED_STATE);
    assert_eq!(leased, EXPECTED_ONE);
}

#[test]
fn expired_lease_is_reclaimed_with_new_generation() {
    let directory = scratch();
    seed(&open(&directory));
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
    seed(&open(&directory));
    let clock = Arc::new(TestClock::new(BASE_TIME));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    runtime.block_on(worker.insert_bus_outbox(send(vec![RECIPIENT_ID], MESSAGE_ID))).expect("send");
    let first = runtime
        .block_on(worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A)))
        .expect("first claim")
        .expect("claimed delivery");
    let connection = open(&directory);
    insert_expired_backlog(&connection);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPIRED_BACKLOG_COUNT + EXPECTED_ONE);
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
    let connection = open(&directory);
    let remaining: i64 = state_count(&connection, LEASED_STATE);
    assert!(remaining >= EXPIRED_BACKLOG_COUNT - CLAIM_EXPIRY_BATCH_SIZE);
}

#[test]
fn public_expiry_sweep_clamps_oversized_batch() {
    let directory = scratch();
    let connection = open(&directory);
    seed(&connection);
    insert_expired_backlog(&connection);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPIRED_BACKLOG_COUNT);
    drop(connection);
    let clock = Arc::new(TestClock::new(AFTER_LEASE));
    let worker = worker(&directory, &clock);
    let runtime = runtime();
    let expired = runtime.block_on(worker.expire_bus_leases(u32::MAX)).expect("bounded expiry");
    assert_eq!(i64::from(expired), CLAIM_EXPIRY_BATCH_SIZE);
    runtime.block_on(worker.close()).expect("close SQL worker");
    let connection = open(&directory);
    let remaining: i64 = state_count(&connection, LEASED_STATE);
    assert_eq!(remaining, EXPIRED_BACKLOG_COUNT - CLAIM_EXPIRY_BATCH_SIZE);
}

#[test]
fn capped_expiry_sweep_drains_multiple_pages() {
    let directory = scratch();
    let connection = open(&directory);
    seed(&connection);
    insert_expired_backlog(&connection);
    amend_deliveries(
        &connection,
        |row| row.state == LEASED_STATE,
        |row| row.attempts = i64::from(BUS_DELIVERY_MAX_ATTEMPTS),
    );
    let capped = connection
        .deliveries()
        .expect("capped lease population")
        .iter()
        .filter(|row| {
            row.state == LEASED_STATE && row.attempts >= i64::from(BUS_DELIVERY_MAX_ATTEMPTS)
        })
        .count() as i64;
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
    let connection = open(&directory);
    let leased: i64 = state_count(&connection, LEASED_STATE);
    assert_eq!(leased, NO_LEASED_DELIVERIES);
    let dead: i64 = state_count(&connection, DEAD_STATE);
    assert_eq!(dead, capped);
}

#[test]
fn attempt_cap_transitions_delivery_to_dead() {
    let directory = scratch();
    seed(&open(&directory));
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
    let connection = open(&directory);
    assert_eq!(table_count(&connection, "bus_deliveries"), EXPECTED_ONE);
    let dead: i64 = state_count(&connection, DEAD_STATE);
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
