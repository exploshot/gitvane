use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, LEASE_LEDGER, Record, RecordKey, RecordVersion, WriteSet,
};
use crate::error::store_failure;

pub const LEASE_LEDGER_FILE_NAME: &str = "gitvane-lease-ledger.redb";
pub const LEDGER_ID_BYTES: usize = 16;
const LEDGER_SUBJECT: &str = "lease_ledger";
const LEDGER_COMMIT_WAIT: Duration = Duration::from_secs(30);

static OPEN_LEDGERS: Mutex<BTreeMap<PathBuf, Weak<LeaseLedgerStore>>> = Mutex::new(BTreeMap::new());

pub type LedgerId = [u8; LEDGER_ID_BYTES];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerLeaseState {
    Active,
    Broken,
    OwnerClosed,
    Draining,
    Quarantined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerProcess {
    pub pid: u32,
    pub start_time: u64,
}

mod path_bytes {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        path: &Path,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_bytes(path.as_os_str().as_bytes())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<PathBuf, D::Error> {
        Ok(PathBuf::from(OsString::from_vec(Vec::<u8>::deserialize(deserializer)?)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerLease {
    pub id: LedgerId,
    #[serde(with = "path_bytes")]
    pub worktree: PathBuf,
    pub owner_id: LedgerId,
    pub owner: String,
    pub task: String,
    pub fence: u64,
    pub deadline_nanos: u64,
    pub state: LedgerLeaseState,
    pub holder: LedgerProcess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerHold {
    pub id: LedgerId,
    pub holder: LedgerProcess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseLedger {
    pub fence: u64,
    pub leases: Vec<LedgerLease>,
    pub holds: Vec<LedgerHold>,
}

impl LeaseLedger {
    pub const GENESIS: Self = Self { fence: 0, leases: Vec::new(), holds: Vec::new() };
}

pub struct LeaseLedgerStore {
    path: PathBuf,
    engine: Mutex<Option<Arc<Engine>>>,
}

impl LeaseLedgerStore {
    pub fn open(common: &Path) -> Result<Arc<Self>> {
        let path = common.join(LEASE_LEDGER_FILE_NAME);
        let mut open = OPEN_LEDGERS
            .lock()
            .map_err(|error| store_failure("open", LEDGER_SUBJECT, &error.to_string()))?;
        open.retain(|_, ledger| ledger.strong_count() > 0);
        if let Some(ledger) = open.get(&path).and_then(Weak::upgrade) {
            return Ok(ledger);
        }
        let ledger = Arc::new(Self { path: path.clone(), engine: Mutex::new(None) });
        ledger.engine()?;
        open.insert(path, Arc::downgrade(&ledger));
        Ok(ledger)
    }

    fn slot(&self) -> Result<MutexGuard<'_, Option<Arc<Engine>>>> {
        self.engine
            .lock()
            .map_err(|error| store_failure("open", LEDGER_SUBJECT, &error.to_string()))
    }

    fn engine(&self) -> Result<Arc<Engine>> {
        let mut slot = self.slot()?;
        if let Some(engine) = slot.as_ref() {
            return Ok(Arc::clone(engine));
        }
        let engine = Arc::new(Engine::open(&self.path, DEFAULT_COMMIT_LIMITS)?);
        *slot = Some(Arc::clone(&engine));
        Ok(engine)
    }

    fn discard(&self, failed: &Arc<Engine>) -> Result<()> {
        let mut slot = self.slot()?;
        if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, failed)) {
            *slot = None;
        }
        Ok(())
    }

    fn run<T>(&self, operation: impl FnOnce(&Engine) -> Result<T>) -> Result<T> {
        let engine = self.engine()?;
        let outcome = operation(&engine);
        if !matches!(&outcome, Ok(_) | Err(Error::StoreWriteConflict { .. })) {
            self.discard(&engine)?;
        }
        outcome
    }

    pub fn read(&self) -> Result<Record<LeaseLedger>> {
        self.run(|engine| match engine.snapshot()?.get(&LEASE_LEDGER, &RecordKey::new())? {
            Some(record) => Ok(record),
            None => Ok(Record { version: RecordVersion::ABSENT, value: LeaseLedger::GENESIS }),
        })
    }

    pub fn write(&self, expected: RecordVersion, ledger: &LeaseLedger) -> Result<RecordVersion> {
        let mut set = WriteSet::new();
        set.put_if(&LEASE_LEDGER, &RecordKey::new(), expected, ledger)?;
        self.run(|engine| engine.submit(set)?.wait_within(LEDGER_COMMIT_WAIT))
    }
}
