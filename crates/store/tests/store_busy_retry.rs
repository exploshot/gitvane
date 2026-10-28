use std::cell::Cell;

use shared_errors::Error;
use store::{STORE_BUSY_RETRIES, retry_store_busy};

const BUSY_OPERATION: &str = "import_batch";
const BUSY_TABLE: &str = "durable_account_registry";
const TRANSIENT_BUSY_ATTEMPTS: u32 = 2;

fn busy() -> Error {
    Error::StoreBusy { operation: BUSY_OPERATION, table: BUSY_TABLE.to_owned() }
}

#[test]
fn transient_store_busy_is_retried_until_the_operation_succeeds() {
    let calls = Cell::new(0_u32);
    let outcome = retry_store_busy(|| {
        calls.set(calls.get() + 1);
        if calls.get() <= TRANSIENT_BUSY_ATTEMPTS { Err(busy()) } else { Ok(calls.get()) }
    });
    assert_eq!(outcome.unwrap(), TRANSIENT_BUSY_ATTEMPTS + 1);
    assert_eq!(calls.get(), TRANSIENT_BUSY_ATTEMPTS + 1);
}

#[test]
fn exhausted_store_busy_stays_typed_after_the_bounded_retries() {
    let calls = Cell::new(0_u32);
    let outcome: shared_errors::Result<()> = retry_store_busy(|| {
        calls.set(calls.get() + 1);
        Err(busy())
    });
    assert!(matches!(outcome, Err(Error::StoreBusy { .. })));
    assert_eq!(calls.get(), STORE_BUSY_RETRIES + 1);
}

#[test]
fn non_busy_failures_are_not_retried() {
    let calls = Cell::new(0_u32);
    let outcome: shared_errors::Result<()> = retry_store_busy(|| {
        calls.set(calls.get() + 1);
        Err(Error::Store {
            operation: BUSY_OPERATION,
            table: BUSY_TABLE.to_owned(),
            detail: String::new(),
        })
    });
    assert!(matches!(outcome, Err(Error::Store { .. })));
    assert_eq!(calls.get(), 1);
}
