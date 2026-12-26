use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use git2::{ErrorCode, Index, IndexTransaction, Repository};
use shared_errors::Error;

use crate::repository::git_err;

const POLL: Duration = Duration::from_millis(10);
const HELD_ELSEWHERE: &str = "another process holds the lock on the index";
const STOPPING: &str = "GitVane is about to end";

static OPEN: AtomicUsize = AtomicUsize::new(0);
static ENDING: AtomicBool = AtomicBool::new(false);
static COMPLETED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub(crate) struct OpenChange(PhantomData<*const ()>);

impl OpenChange {
    pub(crate) fn begin(operation: &'static str) -> Result<Self, Error> {
        let is_outermost = DEPTH.get() == 0;
        OPEN.fetch_add(1, Ordering::SeqCst);
        DEPTH.set(DEPTH.get() + 1);
        let change = Self(PhantomData);
        if is_outermost && is_ending() {
            return Err(Error::Git { operation, detail: STOPPING.to_owned() });
        }
        Ok(change)
    }

    pub(crate) fn complete(self) {
        if is_ending() {
            COMPLETED.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for OpenChange {
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get() - 1);
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct IndexLock {
    transaction: IndexTransaction,
    _change: OpenChange,
}

impl IndexLock {
    pub(crate) fn try_take(
        repo: &Repository,
        operation: &'static str,
    ) -> Result<Option<(Index, Self)>, Error> {
        let failed = |error| git_err(operation, error);
        let change = OpenChange::begin(operation)?;
        let mut index = repo.index().map_err(failed)?;
        let transaction = match index.hold_lock() {
            Ok(transaction) => transaction,
            Err(error) if error.code() == ErrorCode::Locked => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        let lock = Self { transaction, _change: change };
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

pub(crate) fn require_not_ending(operation: &'static str) -> Result<(), Error> {
    if is_ending() {
        return Err(Error::Git { operation, detail: STOPPING.to_owned() });
    }
    Ok(())
}

pub fn is_ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

pub fn completed_while_ending() -> bool {
    COMPLETED.load(Ordering::SeqCst)
}

pub fn finish_open_changes() {
    ENDING.store(true, Ordering::SeqCst);
    while OPEN.load(Ordering::SeqCst) > 0 {
        thread::sleep(POLL);
    }
}
