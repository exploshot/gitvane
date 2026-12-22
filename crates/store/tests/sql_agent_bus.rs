use shared_errors::{AgentBusRejection, Error};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use store::{
    BUS_DELIVERY_MAX_ATTEMPTS, BUS_RETENTION_BATCH_SIZE, BusClock, BusFixture, GuiBusStore,
    StoredAgentRun, StoredBusAck, StoredBusClaim, StoredBusDeliveryRow, StoredBusMailboxRow,
    StoredBusMessage, StoredBusPrincipal, StoredBusRecipient, StoredBusSend, StoredBusThread,
    open_app_sql_store,
};
use tempfile::TempDir;

const SENDER_ID: &str = "sender";
const RECIPIENT_ID: &str = "recipient";
const RECIPIENT_TWO_ID: &str = "recipient-two";
const MISSING_RECIPIENT_ID: &str = "zz-missing-recipient";
const THREAD_ID: &str = "thread";
const MESSAGE_ID: &str = "message";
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
const MCP_RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ACKED_STATE: &str = "acked";
const LEASED_STATE: &str = "leased";
const DEAD_STATE: &str = "dead";
const HELD_STATE: &str = "held";
const RETENTION_CUTOFF_MS: i64 = BASE_TIME + 1;
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const RETENTION_EARLIER_SENT_AT_MS: i64 = BASE_TIME - 1;
const RETENTION_MESSAGE_PREFIX: &str = "retention-message-";
const HELD_SESSION_ID: &str = "held-session";
const HELD_SESSION_CLI_ID: &str = "session-current";
const INITIAL_MAILBOX_REVISION: i64 = 0;
const SEEDED_CREATED_AT_MS: i64 = 1;
const SEEDED_PENDING_CAP: i64 = 50;
const RUN_GROUP_ID: &str = "group";
const AGENT_RUN_KIND: &str = "agent_run";
const AGENT_SESSION_KIND: &str = "agent_session";
const ACCEPT_MODE: &str = "accept";
const HOLD_MODE: &str = "hold";
const NOTE_KIND: &str = "note";
const AGENT_PROVENANCE: &str = "agent";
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
const HELD_SESSION_KEY: &str = "held-session-key";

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
