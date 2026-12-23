use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::path::Path;

pub type RawRecord = (Vec<u8>, Vec<u8>);

pub const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");

pub fn records_with_prefix(path: &Path, prefix: &[u8]) -> Vec<RawRecord> {
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_read().expect("raw read");
    let table = transaction.open_table(RAW_RECORDS).expect("raw table");
    table
        .iter()
        .expect("iterate")
        .map(|entry| entry.expect("entry"))
        .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
        .filter(|(key, _)| key.starts_with(prefix))
        .collect()
}

pub fn legacy_engine(path: &Path, format: u32, records: &[RawRecord]) {
    crate::engine_format::set_format(path, format);
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        for (key, value) in records {
            table.insert(key.as_slice(), value.as_slice()).expect("raw insert");
        }
    }
    transaction.commit().expect("raw commit");
}
