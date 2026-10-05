use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::{AgentBusRejection, Error};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use store::{
    BUS_DELIVERY_MAX_ATTEMPTS, StoredBusAck, StoredBusClaim, StoredBusRecipient, StoredBusSend,
    open_app_sql_store, open_migrated, sql_database_path,
};
use tempfile::TempDir;

const SENDER_ID: &str = "sender";
const RECIPIENT_ID: &str = "recipient";
const RECIPIENT_TWO_ID: &str = "recipient-two";
const THREAD_ID: &str = "thread";
const MESSAGE_ID: &str = "message";
const OWNER_A: &str = "owner-a";
const OWNER_B: &str = "owner-b";
const BASE_TIME: i64 = 1_700_000_000_000;
const LEASE_MILLIS: u64 = 10;
const ATTEMPT_CAP: u32 = BUS_DELIVERY_MAX_ATTEMPTS;

fn scratch() -> TempDir {
    TempDir::new().expect("temporary directory")
}

fn open(directory: &TempDir) -> diesel::SqliteConnection {
    open_migrated(&sql_database_path(directory.path())).expect("open migrated database")
}

fn seed(connection: &mut diesel::SqliteConnection) {
    connection
        .batch_execute(
            "INSERT INTO bus_principals (id, kind, created_at_ms) VALUES ('sender', 'agent_run', 1), ('recipient', 'agent_run', 1), ('recipient-two', 'agent_run', 1); INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES ('recipient', 'accept', 50, 1), ('recipient-two', 'accept', 50, 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('thread', 'note', 1);",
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

fn claim(recipient_id: &str, owner: &str, now_ms: i64, max_attempts: u32) -> StoredBusClaim {
    StoredBusClaim {
        recipient_id: recipient_id.to_owned(),
        delivery_id: None,
        owner_instance: owner.to_owned(),
        fence: 1,
        now_ms,
        lease_ms: LEASE_MILLIS,
        max_attempts,
    }
}

fn table_count(connection: &mut diesel::SqliteConnection, table: &str) -> i64 {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
        .get_result::<Count>(connection)
        .expect("table population")
        .count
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
    assert!(initial_bus_tables >= 6);
    for _ in 0..6 {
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
    let mut connection = open(&directory);
    seed(&mut connection);
    let first =
        store::sql::bus::insert_bus_outbox(&mut connection, send(vec![RECIPIENT_ID], MESSAGE_ID))
            .expect("insert outbox");
    let duplicate = store::sql::bus::insert_bus_outbox(
        &mut connection,
        send(vec![RECIPIENT_ID], "different-id"),
    )
    .expect("return duplicate");
    assert!(!first.duplicate);
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.message_id, first.message_id);
    assert_eq!(table_count(&mut connection, "bus_messages"), 1);
    assert_eq!(table_count(&mut connection, "bus_deliveries"), 1);
}

#[test]
fn unread_delivery_survives_reopen() {
    let directory = scratch();
    {
        let mut connection = open(&directory);
        seed(&mut connection);
        store::sql::bus::insert_bus_outbox(&mut connection, send(vec![RECIPIENT_ID], MESSAGE_ID))
            .expect("insert outbox");
    }
    let mut reopened = open(&directory);
    assert_eq!(table_count(&mut reopened, "bus_deliveries"), 1);
    let row = store::sql::bus::claim_bus_delivery(
        &mut reopened,
        claim(RECIPIENT_ID, OWNER_A, BASE_TIME, ATTEMPT_CAP),
    )
    .expect("claim unread delivery");
    assert!(row.is_some());
}

#[test]
fn concurrent_claimers_never_double_claim() {
    let directory = scratch();
    let mut seed_connection = open(&directory);
    seed(&mut seed_connection);
    let outcome = store::sql::bus::insert_bus_outbox(
        &mut seed_connection,
        send(vec![RECIPIENT_ID, RECIPIENT_TWO_ID], MESSAGE_ID),
    )
    .expect("insert outbox");
    drop(seed_connection);
    let delivery_count = {
        let mut connection = open(&directory);
        table_count(&mut connection, "bus_deliveries")
    };
    assert!(delivery_count > 0);
    let worker = open_app_sql_store(directory.path()).expect("start single SQL writer");
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let (first, second) = runtime.block_on(async {
        tokio::join!(
            worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_A, BASE_TIME, ATTEMPT_CAP)),
            worker.claim_bus_delivery(claim(RECIPIENT_ID, OWNER_B, BASE_TIME, ATTEMPT_CAP)),
        )
    });
    let claimed: Vec<String> = [first.expect("first claim"), second.expect("second claim")]
        .into_iter()
        .flatten()
        .map(|delivery| delivery.delivery_id)
        .collect();
    assert!(!claimed.is_empty());
    assert_eq!(claimed.len(), 2);
    let unique: std::collections::HashSet<&String> = claimed.iter().collect();
    assert_eq!(unique.len(), claimed.len());
    assert_eq!(outcome.seq, 1);
    runtime.block_on(worker.close()).expect("close SQL worker");
}

#[test]
fn stale_fence_ack_is_refused() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    store::sql::bus::insert_bus_outbox(&mut connection, send(vec![RECIPIENT_ID], MESSAGE_ID))
        .expect("insert outbox");
    let delivery = store::sql::bus::claim_bus_delivery(
        &mut connection,
        claim(RECIPIENT_ID, OWNER_A, BASE_TIME, ATTEMPT_CAP),
    )
    .expect("claim delivery")
    .expect("claimed delivery");
    let outcome = store::sql::bus::ack_bus_delivery(
        &mut connection,
        StoredBusAck {
            delivery_id: delivery.delivery_id,
            recipient_id: RECIPIENT_ID.to_owned(),
            owner_instance: OWNER_A.to_owned(),
            fence: 2,
            claim_generation: delivery.claim_generation,
            now_ms: BASE_TIME + 1,
        },
    );
    assert!(matches!(outcome, Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost })));
}

#[test]
fn expired_lease_is_reclaimed_with_new_generation() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    store::sql::bus::insert_bus_outbox(&mut connection, send(vec![RECIPIENT_ID], MESSAGE_ID))
        .expect("insert outbox");
    let first = store::sql::bus::claim_bus_delivery(
        &mut connection,
        claim(RECIPIENT_ID, OWNER_A, BASE_TIME, ATTEMPT_CAP),
    )
    .expect("first claim")
    .expect("claimed row");
    let second = store::sql::bus::claim_bus_delivery(
        &mut connection,
        claim(RECIPIENT_ID, OWNER_B, BASE_TIME + 11, ATTEMPT_CAP),
    )
    .expect("reclaim")
    .expect("reclaimed row");
    assert!(second.claim_generation > first.claim_generation);
    assert_eq!(second.attempts, 2);
}

#[test]
fn attempt_cap_transitions_delivery_to_dead() {
    let directory = scratch();
    let mut connection = open(&directory);
    seed(&mut connection);
    store::sql::bus::insert_bus_outbox(&mut connection, send(vec![RECIPIENT_ID], MESSAGE_ID))
        .expect("insert outbox");
    for attempt in 0..ATTEMPT_CAP {
        let now = BASE_TIME + i64::from(attempt) * 11;
        store::sql::bus::claim_bus_delivery(
            &mut connection,
            claim(RECIPIENT_ID, OWNER_A, now, ATTEMPT_CAP),
        )
        .expect("claim delivery")
        .expect("claimed delivery");
    }
    store::sql::bus::expire_bus_leases(
        &mut connection,
        BASE_TIME + i64::from(ATTEMPT_CAP) * 11,
        10,
    )
    .expect("expire capped lease");
    let dead: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE state = 'dead'")
            .get_result::<CountRow>(&mut connection)
            .expect("dead population")
            .count;
    assert_eq!(dead, 1);
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}
