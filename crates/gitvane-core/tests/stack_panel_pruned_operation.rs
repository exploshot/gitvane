use gitvane_core::stack_panel::pruned_operation_absent;
use shared_errors::Error;

const OPERATION_TABLE: &str = store::STACK_OPERATION_TABLE;
const OTHER_TABLE: &str = "other";
const DETAIL: &str = "pruned between list and get";

fn not_found(table: &'static str) -> Error {
    Error::RecordNotFound { table, detail: DETAIL.to_owned() }
}

#[test]
fn pruned_operation_reads_as_absent() {
    let outcome = pruned_operation_absent::<u8>(not_found(OPERATION_TABLE));
    assert!(matches!(outcome, Ok(None)));
}

#[test]
fn other_table_not_found_still_fails() {
    let outcome = pruned_operation_absent::<u8>(not_found(OTHER_TABLE));
    assert!(matches!(outcome, Err(Error::RecordNotFound { table: OTHER_TABLE, .. })));
}
