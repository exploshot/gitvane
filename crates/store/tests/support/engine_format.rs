use redb::{ConcurrencyMode, Database, ReadableTable, TableDefinition};
use std::path::Path;
use store::engine::{COMMIT_COUNTER, FORMAT_VERSION};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const VALUE_FORMAT: u8 = 1;

pub fn set_format(path: &Path, format: u32) {
    {
        let database = Database::builder()
            .set_concurrency_mode(ConcurrencyMode::MultiWriter)
            .create(path)
            .expect("raw engine");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            let value = [
                0_u64.to_be_bytes().as_slice(),
                &[VALUE_FORMAT],
                postcard::to_allocvec(&format).expect("format payload").as_slice(),
            ]
            .concat();
            table.insert(FORMAT_VERSION.prefix().bytes, value.as_slice()).expect("format record");
            if table.get(COMMIT_COUNTER.prefix().bytes).expect("counter").is_none() {
                let counter = [0_u64.to_be_bytes().as_slice(), &[VALUE_FORMAT]].concat();
                table
                    .insert(COMMIT_COUNTER.prefix().bytes, counter.as_slice())
                    .expect("counter record");
            }
        }
        transaction.commit().expect("raw commit");
    }
    let mut marker = path.as_os_str().to_owned();
    marker.push(".format");
    std::fs::write(std::path::PathBuf::from(marker), format.to_string()).expect("format marker");
}
