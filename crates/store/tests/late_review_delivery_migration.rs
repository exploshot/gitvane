use crate::bus_seed::{StoredBusDeliveryRow, StoredBusMessage};
use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::scratch;
use store::DURABLE_ENGINE_FILE_NAME;
use store::engine::{
    BUS_DELIVERIES, BUS_MESSAGES, DEFAULT_COMMIT_LIMITS, Engine, KeyspacePrefix, RecordKey,
    backup_path, stored_engine_format,
};

const PREVIOUS_ENGINE_FORMAT: u32 = 26;
const STORED_VALUE_FORMAT: u8 = 1;
const MESSAGE_SEQ: i64 = 1;
const MESSAGE: &str = "message";
const DELIVERY: &str = "delivery";

fn record(prefix: KeyspacePrefix, key: RecordKey, value: &impl serde::Serialize) -> RawRecord {
    let payload = postcard::to_allocvec(value).expect("payload");
    (
        [prefix.bytes, key.as_bytes()].concat(),
        [1_u64.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], &payload].concat(),
    )
}

fn message() -> StoredBusMessage {
    StoredBusMessage {
        seq: MESSAGE_SEQ,
        id: MESSAGE.to_owned(),
        thread_id: "thread".to_owned(),
        sender_id: "sender".to_owned(),
        provenance: "human".to_owned(),
        kind: "review_request".to_owned(),
        body: "Please look again".to_owned(),
        body_digest: "digest".to_owned(),
        idempotency_key: "comment".to_owned(),
        parent_message_id: None,
        hop_count: 0,
        sent_at_ms: 1,
    }
}

fn delivery() -> StoredBusDeliveryRow {
    StoredBusDeliveryRow {
        id: DELIVERY.to_owned(),
        message_id: MESSAGE.to_owned(),
        message_seq: MESSAGE_SEQ,
        recipient_id: "recipient".to_owned(),
        state: "pending".to_owned(),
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

#[test]
fn a_format_26_store_keeps_its_messages_and_is_closed_to_programs_that_know_only_26() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let records = [
        record(BUS_MESSAGES.prefix(), RecordKey::new().i64(MESSAGE_SEQ), &message()),
        record(BUS_DELIVERIES.prefix(), RecordKey::new().text(DELIVERY), &delivery()),
    ];
    legacy_engine(&path, PREVIOUS_ENGINE_FORMAT, &records);

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let key = RecordKey::new().i64(MESSAGE_SEQ);
    let kept = engine
        .snapshot()
        .expect("snapshot")
        .get(&BUS_MESSAGES, &key)
        .expect("read message")
        .expect("message");
    assert_eq!(kept.value.id, MESSAGE);
    engine.close().expect("close");

    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format > PREVIOUS_ENGINE_FORMAT);
    assert_eq!(
        stored_engine_format(&backup_path(&path)).expect("backup format"),
        Some(PREVIOUS_ENGINE_FORMAT)
    );
    for (key, value) in &records {
        assert_eq!(records_with_prefix(&path, key), [(key.clone(), value.clone())]);
    }
}
