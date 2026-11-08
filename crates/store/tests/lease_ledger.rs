use std::{
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};

use shared_errors::Error;
use store::engine::RecordVersion;
use store::lease_ledger::{
    LeaseLedger, LeaseLedgerStore, LedgerLease, LedgerLeaseState, LedgerProcess,
};

const HANDLES: usize = 6;

fn ledger(fence: u64) -> LeaseLedger {
    LeaseLedger {
        fence,
        leases: vec![LedgerLease {
            id: [u8::try_from(fence).expect("fence fits a byte"); 16],
            worktree: PathBuf::from("/worktree"),
            owner_id: [1; 16],
            owner: "owner".to_owned(),
            task: format!("task-{fence}"),
            fence,
            deadline_nanos: 1,
            state: LedgerLeaseState::Active,
            holder: LedgerProcess { pid: std::process::id(), start_time: 1 },
        }],
        holds: Vec::new(),
    }
}

#[test]
fn absent_ledger_reads_as_genesis() {
    let directory = tempfile::tempdir().expect("tempdir");
    let store = LeaseLedgerStore::open(directory.path()).expect("open ledger");
    let record = store.read().expect("read ledger");
    assert_eq!(record.version, RecordVersion::ABSENT);
    assert_eq!(record.value, LeaseLedger::GENESIS);
}

#[test]
fn opens_of_one_ledger_file_share_one_engine() {
    let directory = tempfile::tempdir().expect("tempdir");
    let first = LeaseLedgerStore::open(directory.path()).expect("open ledger");
    let second = LeaseLedgerStore::open(directory.path()).expect("open ledger again");
    assert!(Arc::ptr_eq(&first, &second));
    let other = tempfile::tempdir().expect("tempdir");
    let elsewhere = LeaseLedgerStore::open(other.path()).expect("open other ledger");
    assert!(!Arc::ptr_eq(&first, &elsewhere));
}

#[test]
fn writers_on_one_ledger_file_contend_and_exactly_one_wins() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stores: Vec<_> = (0..HANDLES)
        .map(|_| LeaseLedgerStore::open(directory.path()).expect("open ledger"))
        .collect();
    let barrier = Arc::new(Barrier::new(HANDLES));
    let contenders: Vec<_> = stores
        .iter()
        .enumerate()
        .map(|(index, store)| {
            let store = Arc::clone(store);
            let barrier = Arc::clone(&barrier);
            let fence = u64::try_from(index + 1).expect("fence");
            thread::spawn(move || {
                let expected = store.read().expect("read ledger").version;
                barrier.wait();
                (fence, store.write(expected, &ledger(fence)))
            })
        })
        .collect();
    let outcomes: Vec<_> =
        contenders.into_iter().map(|contender| contender.join().expect("join")).collect();
    assert_eq!(outcomes.len(), HANDLES);
    let winners: Vec<u64> =
        outcomes.iter().filter(|(_, result)| result.is_ok()).map(|(fence, _)| *fence).collect();
    let conflicts = outcomes
        .iter()
        .filter(|(_, result)| matches!(result, Err(Error::StoreWriteConflict { .. })))
        .count();
    assert_eq!(winners.len(), 1);
    assert_eq!(conflicts, HANDLES - 1);
    let stored = stores[0].read().expect("read ledger");
    assert_eq!(stored.value, ledger(winners[0]));
    drop(stores);
    let reopened = LeaseLedgerStore::open(directory.path()).expect("reopen ledger");
    assert_eq!(reopened.read().expect("read reopened").value, ledger(winners[0]));
}
