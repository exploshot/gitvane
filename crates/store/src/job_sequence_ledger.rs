use std::{collections::BTreeSet, path::Path};

use redb::backends::InMemoryBackend;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, Keyspace, LEDGER_ARCHIVED_MARKS, LEDGER_HIGH_WATER,
    LEDGER_MARKS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
#[cfg(feature = "test-support")]
use crate::error::store_err;
use crate::secure_fs::create_private_directory;

#[cfg(feature = "test-support")]
const TABLE: &str = "job_sequence_high_water";
#[cfg(feature = "test-support")]
const WRITE: &str = "write";
const DATABASE_FILE: &str = "sequences.redb";
const LEDGER_DIRECTORY: &str = "job-sequences";
const JOB_SEQUENCE_EXHAUSTED: &str = "job sequence is exhausted";
pub const MAX_ADMITTED_QUERY_KEYS: i64 = 1_024;
const MAX_ARCHIVED_QUERY_KEYS: usize = MAX_ADMITTED_QUERY_KEYS as usize;
const MAX_JOB_QUERY_KEY_BYTES: usize = 256;
const REPOSITORY_SEQUENCE_SCOPE_BYTES: usize = "repository".len();
const SHA256_HEX_BYTES: usize = 64;
const MAX_QUERY_KEY_BYTES: usize =
    REPOSITORY_SEQUENCE_SCOPE_BYTES + SHA256_HEX_BYTES + 2 + MAX_JOB_QUERY_KEY_BYTES;
#[cfg(feature = "test-support")]
const INJECTED_WRITE_FAILURE: &str = "injected sequence write failure";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerHighWater {
    pub sequence: u32,
    pub rejection_floor: u32,
}

pub struct JobSequenceLedger {
    engine: Engine,
    issued_only: bool,
    #[cfg(feature = "test-support")]
    fail_next_write: bool,
    #[cfg(feature = "test-support")]
    fail_next_accept_write: bool,
}

fn mark_key(query_key: &str) -> RecordKey {
    RecordKey::new().text(query_key)
}

fn high_water(snapshot: &Snapshot) -> Result<(RecordVersion, LedgerHighWater), Error> {
    Ok(match snapshot.get(&LEDGER_HIGH_WATER, &RecordKey::new())? {
        Some(record) => (record.version, record.value),
        None => (RecordVersion::ABSENT, LedgerHighWater::default()),
    })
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
        Ok(Self {
            engine: Engine::open_on_backend(InMemoryBackend::new(), DEFAULT_COMMIT_LIMITS)?,
            issued_only: false,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            #[cfg(feature = "test-support")]
            fail_next_accept_write: false,
        })
    }

    pub fn open(app_data_dir: &Path) -> Result<Self, Error> {
        Self::open_in(&app_data_dir.join(LEDGER_DIRECTORY))
    }

    fn open_in(directory: &Path) -> Result<Self, Error> {
        create_private_directory(directory)?;
        Ok(Self {
            engine: Engine::open(&directory.join(DATABASE_FILE), DEFAULT_COMMIT_LIMITS)?,
            issued_only: true,
            #[cfg(feature = "test-support")]
            fail_next_write: false,
            #[cfg(feature = "test-support")]
            fail_next_accept_write: false,
        })
    }

    pub fn max_sequence(&self) -> Result<u32, Error> {
        Ok(high_water(&self.engine.snapshot()?)?.1.sequence)
    }

    pub fn validate_issued(&self, sequence: u32) -> Result<(), Error> {
        if self.issued_only && (sequence == 0 || sequence > self.max_sequence()?) {
            return Err(Error::Validation {
                reason: "job sequence was not issued by this ledger".to_owned(),
            });
        }
        Ok(())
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
        #[cfg(feature = "test-support")]
        let fail_write = std::mem::take(&mut self.fail_next_accept_write);
        let issued_only = self.issued_only;
        self.engine.commit_optimistic(|snapshot| {
            let (version, mut water) = high_water(snapshot)?;
            if issued_only && (sequence == 0 || sequence > water.sequence) {
                return Err(Error::Validation {
                    reason: "job sequence was not issued by this ledger".to_owned(),
                });
            }
            if sequence <= water.rejection_floor
                || sequence_for_key(snapshot, query_key)?.is_some_and(|current| current >= sequence)
            {
                return Ok((WriteSet::new(), false));
            }
            #[cfg(feature = "test-support")]
            if fail_write {
                return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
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
            set.put_if(&LEDGER_HIGH_WATER, &RecordKey::new(), version, &water)?;
            Ok((set, true))
        })
    }

    pub fn reserve_next(&mut self, floor: u32) -> Result<u32, Error> {
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_next_write) {
            return Err(store_err(WRITE, TABLE)(INJECTED_WRITE_FAILURE));
        }
        self.engine.commit_optimistic(|snapshot| {
            let (version, mut water) = high_water(snapshot)?;
            let issued =
                water.sequence.max(floor).checked_add(1).ok_or_else(|| Error::Validation {
                    reason: JOB_SEQUENCE_EXHAUSTED.to_owned(),
                })?;
            water.sequence = issued;
            let mut set = WriteSet::new();
            set.put_if(&LEDGER_HIGH_WATER, &RecordKey::new(), version, &water)?;
            Ok((set, issued))
        })
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_write(&mut self) {
        self.fail_next_write = true;
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_accept_write(&mut self) {
        self.fail_next_accept_write = true;
    }
}
