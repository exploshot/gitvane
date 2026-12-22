use std::cell::Cell;

use shared_errors::Error;
use store::retry_store_busy;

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
