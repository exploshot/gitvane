use crate::engine_format;
use shared_errors::Error;
use std::{
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};
use store::engine::stored_engine_format;
use store::lease_ledger::{
    LEASE_LEDGER_FILE_NAME, LEASE_LEDGER_FORMAT, LeaseLedger, LeaseLedgerStore, LedgerLease,
    LedgerLeaseState, LedgerProcess,
};

const HANDLES: usize = 6;
const NEXT_FORMAT: u32 = LEASE_LEDGER_FORMAT.same_layout_through + 1;
const OWN_FORMAT: u32 = LEASE_LEDGER_FORMAT.number;

#[test]
fn newer_ledger_format_requires_updating_gitvane_without_changing_the_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join(LEASE_LEDGER_FILE_NAME);
    engine_format::set_format(&path, NEXT_FORMAT);
    let before = std::fs::read(&path).expect("read ledger");
    let error = LeaseLedgerStore::open(directory.path()).err().expect("newer ledger refused");
    assert!(matches!(
        error,
        Error::Migration { version_found: NEXT_FORMAT, version_expected: OWN_FORMAT }
    ));
    let message = error.to_string();
    assert!(message.contains("a newer GitVane or gv wrote this data, update this one"));
    assert_eq!(std::fs::read(&path).expect("read ledger"), before);
    assert_eq!(stored_engine_format(&path).expect("stored format"), Some(NEXT_FORMAT));
}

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

#[test]
fn ledger_written_by_a_build_with_the_same_record_layout_keeps_its_leases() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join(LEASE_LEDGER_FILE_NAME);
    let formats = OWN_FORMAT..=LEASE_LEDGER_FORMAT.same_layout_through;
    assert!(formats.clone().count() >= 2);
    let mut stored = LeaseLedger::GENESIS;
    for (fence, format) in (1..).zip(formats) {
        engine_format::set_format(&path, format);
        let store = LeaseLedgerStore::open(directory.path()).expect("open ledger");
        let current = store.read().expect("read ledger");
        assert_eq!(current.value, stored);
        assert_eq!(stored_engine_format(&path).expect("stored format"), Some(OWN_FORMAT));
        stored = ledger(fence);
        store.write(current.version, &stored).expect("take lease");
    }
}
