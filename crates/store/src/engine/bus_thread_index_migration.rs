use shared_errors::Error;

use super::{
    keyspace::RecordKey,
    registry::{BUS_MESSAGES, BUS_MESSAGES_BY_THREAD},
    table::{EngineTable, backfill_index},
};
use crate::agent_records::StoredBusMessage;

pub(super) fn backfill_bus_thread_index(table: &mut EngineTable<'_>) -> Result<(), Error> {
    backfill_index(table, &BUS_MESSAGES, &BUS_MESSAGES_BY_THREAD, |message: &StoredBusMessage| {
        (RecordKey::new().text(&message.thread_id).i64(message.seq), message.seq)
    })
}
