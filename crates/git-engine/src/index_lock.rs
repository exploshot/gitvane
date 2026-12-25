use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use git2::{ErrorCode, Index, IndexTransaction, Repository};
use shared_errors::Error;

use crate::repository::git_err;

const POLL: Duration = Duration::from_millis(10);
const HELD_ELSEWHERE: &str = "another process holds the lock on the index";
const STOPPING: &str = "GitVane is about to end";

static HELD: AtomicUsize = AtomicUsize::new(0);
static ENDING: AtomicBool = AtomicBool::new(false);

struct Held;

impl Drop for Held {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct IndexLock {
    transaction: IndexTransaction,
    _held: Held,
}

impl IndexLock {
    pub(crate) fn try_take(
        repo: &Repository,
        operation: &'static str,
    ) -> Result<Option<(Index, Self)>, Error> {
        let failed = |error| git_err(operation, error);
        HELD.fetch_add(1, Ordering::SeqCst);
        let held = Held;
        if is_ending() {
            return Err(Error::Git { operation, detail: STOPPING.to_owned() });
        }
        let mut index = repo.index().map_err(failed)?;
        let transaction = match index.transaction() {
            Ok(transaction) => transaction,
            Err(error) if error.code() == ErrorCode::Locked => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        let lock = Self { transaction, _held: held };
        index.read(true).map_err(failed)?;
        Ok(Some((index, lock)))
    }

    pub(crate) fn take(repo: &Repository, operation: &'static str) -> Result<(Index, Self), Error> {
        Self::try_take(repo, operation)?
            .ok_or_else(|| Error::Git { operation, detail: HELD_ELSEWHERE.to_owned() })
    }

    pub(crate) fn commit(self) -> Result<(), git2::Error> {
        self.transaction.commit()
    }
}

pub(crate) fn is_ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

pub fn release_index_locks(budget: Duration) -> bool {
    ENDING.store(true, Ordering::SeqCst);
    let started = Instant::now();
    while HELD.load(Ordering::SeqCst) > 0 {
        if started.elapsed() >= budget {
            return false;
        }
        thread::sleep(POLL);
    }
    true
}
