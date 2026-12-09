use shared_errors::Error;

const ERROR_SIZE_BUDGET_BYTES: usize = 112;

#[test]
fn error_stays_within_its_size_budget() {
    let size = std::mem::size_of::<Error>();
    assert!(
        size <= ERROR_SIZE_BUDGET_BYTES,
        "Error is {size} bytes, budget {ERROR_SIZE_BUDGET_BYTES}"
    );
}
