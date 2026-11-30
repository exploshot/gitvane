use redb::ReadableTable;
use shared_errors::Error;

use super::{
    keyspace::{RecordKey, stored_record},
    registry::{BUS_MESSAGES, BUS_MESSAGES_BY_THREAD},
    table::EngineTable,
};
use crate::error::store_err;

pub(super) fn backfill_bus_thread_index(table: &mut EngineTable<'_>) -> Result<(), Error> {
    let prefix = BUS_MESSAGES.prefix().bytes;
    let mut derived = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", BUS_MESSAGES.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", BUS_MESSAGES.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        let record = BUS_MESSAGES.decode_record(stored.value())?;
        let message = record.value;
        derived.push((
            BUS_MESSAGES_BY_THREAD
                .physical_key(&RecordKey::new().text(&message.thread_id).i64(message.seq)),
            stored_record(record.version, &BUS_MESSAGES_BY_THREAD.encode_value(&message.seq)?),
        ));
    }
    for (key, record) in derived {
        table
            .insert(key.as_slice(), record.as_slice())
            .map_err(store_err("insert", BUS_MESSAGES_BY_THREAD.name()))?;
    }
    Ok(())
}
