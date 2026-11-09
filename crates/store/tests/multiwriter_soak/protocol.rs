use std::path::{Path, PathBuf};

use redb::{ConcurrencyMode, Database, DatabaseError, TableDefinition};

pub const BLIND_TABLE: TableDefinition<(u32, u64), u64> = TableDefinition::new("soak_blind");
pub const COUNTER_TABLE: TableDefinition<&str, u64> = TableDefinition::new("soak_counter");
pub const SHARED_COUNTER_KEY: &str = "shared";
pub const MAX_WORKER_ID: u32 = 64;
pub const STOP_FILE: &str = "stop";
pub const SAMPLE_FIELD_BYTES: usize = 8;

const DATABASE_FILE: &str = "soak.redb";
const VALUE_MIX: u64 = 0x9E37_79B9_7F4A_7C15;
const ID_SHIFT: u32 = 32;

pub fn database_path(directory: &Path) -> PathBuf {
    directory.join(DATABASE_FILE)
}

pub fn ack_path(directory: &Path, id: u32) -> PathBuf {
    directory.join(format!("ack-{id}.bin"))
}

pub fn pause_path(directory: &Path, id: u32) -> PathBuf {
    directory.join(format!("pause-{id}"))
}

pub fn stats_path(directory: &Path, id: u32) -> PathBuf {
    directory.join(format!("stats-{id}.bin"))
}

pub fn worker_counter_key(id: u32) -> String {
    format!("worker-{id}")
}

pub fn blind_value(id: u32, sequence: u64) -> u64 {
    ((u64::from(id) << ID_SHIFT) ^ sequence).wrapping_mul(VALUE_MIX)
}

pub fn open_multi_writer(path: &Path) -> Result<Database, DatabaseError> {
    Database::builder().set_concurrency_mode(ConcurrencyMode::MultiWriter).create(path)
}
