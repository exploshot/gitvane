use std::collections::BTreeSet;

use redb::backends::InMemoryBackend;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, Keyspace, LEDGER_ARCHIVED_MARKS, LEDGER_HIGH_WATER,
    LEDGER_MARKS, RecordKey, Snapshot, WriteSet,
};
pub const MAX_ADMITTED_QUERY_KEYS: i64 = 1_024;
const MAX_ARCHIVED_QUERY_KEYS: usize = MAX_ADMITTED_QUERY_KEYS as usize;
const MAX_JOB_QUERY_KEY_BYTES: usize = 256;
const REPOSITORY_SEQUENCE_SCOPE_BYTES: usize = "repository".len();
const SHA256_HEX_BYTES: usize = 64;
const MAX_QUERY_KEY_BYTES: usize =
    REPOSITORY_SEQUENCE_SCOPE_BYTES + SHA256_HEX_BYTES + 2 + MAX_JOB_QUERY_KEY_BYTES;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerHighWater {
    pub sequence: u32,
    pub rejection_floor: u32,
}

pub struct JobSequenceLedger {
    engine: Engine,
}

fn mark_key(query_key: &str) -> RecordKey {
    RecordKey::new().text(query_key)
}

fn high_water(snapshot: &Snapshot) -> Result<LedgerHighWater, Error> {
    Ok(snapshot
        .get(&LEDGER_HIGH_WATER, &RecordKey::new())?
        .map_or_else(LedgerHighWater::default, |record| record.value))
}

fn ordered_marks(
    snapshot: &Snapshot,
    keyspace: &Keyspace<u32>,
) -> Result<BTreeSet<(u32, Vec<u8>)>, Error> {
    Ok(snapshot
        .scan_prefix(keyspace, &RecordKey::new())?
        .into_iter()
        .map(|(key, record)| (record.value, key.as_bytes().to_vec()))
        .collect())
}

fn sequence_for_key(snapshot: &Snapshot, query_key: &str) -> Result<Option<u32>, Error> {
    let key = mark_key(query_key);
    if let Some(active) = snapshot.get(&LEDGER_MARKS, &key)? {
        return Ok(Some(active.value));
    }
    Ok(snapshot.get(&LEDGER_ARCHIVED_MARKS, &key)?.map(|record| record.value))
}

impl JobSequenceLedger {
    pub fn new() -> Result<Self, Error> {
        let engine = Engine::open_on_backend(InMemoryBackend::new(), DEFAULT_COMMIT_LIMITS)?;
        Ok(Self { engine })
    }

    pub fn last_sequence(&self, query_key: &str) -> Result<Option<u32>, Error> {
        sequence_for_key(&self.engine.snapshot()?, query_key)
    }

    pub fn accept(&mut self, query_key: &str, sequence: u32) -> Result<bool, Error> {
        if query_key.len() > MAX_QUERY_KEY_BYTES {
            return Err(Error::Validation {
                reason: "job sequence query key exceeds the maximum length".to_owned(),
            });
        }
        self.engine.commit_optimistic(|snapshot| {
            let mut water = high_water(snapshot)?;
            if sequence <= water.rejection_floor
                || sequence_for_key(snapshot, query_key)?.is_some_and(|current| current >= sequence)
            {
                return Ok((WriteSet::new(), false));
            }
            let key = mark_key(query_key);
            let mut set = WriteSet::new();
            set.put(&LEDGER_MARKS, &key, &sequence)?;
            set.delete(&LEDGER_ARCHIVED_MARKS, &key)?;
            let mut active = ordered_marks(snapshot, &LEDGER_MARKS)?;
            active.retain(|(_, existing)| existing != key.as_bytes());
            active.insert((sequence, key.as_bytes().to_vec()));
            if active.len() > MAX_ADMITTED_QUERY_KEYS as usize
                && let Some(evicted) = active.pop_first()
            {
                let evicted_key = RecordKey::from_encoded(&evicted.1);
                set.delete(&LEDGER_MARKS, &evicted_key)?;
                set.put(&LEDGER_ARCHIVED_MARKS, &evicted_key, &evicted.0)?;
                let mut archived = ordered_marks(snapshot, &LEDGER_ARCHIVED_MARKS)?;
                archived.retain(|(_, existing)| existing != key.as_bytes());
                archived.insert(evicted);
                if archived.len() > MAX_ARCHIVED_QUERY_KEYS
                    && let Some(expired) = archived.pop_first()
                {
                    set.delete(&LEDGER_ARCHIVED_MARKS, &RecordKey::from_encoded(&expired.1))?;
                    water.rejection_floor = water.rejection_floor.max(expired.0);
                }
            }
            set.put(&LEDGER_HIGH_WATER, &RecordKey::new(), &water)?;
            Ok((set, true))
        })
    }
}
