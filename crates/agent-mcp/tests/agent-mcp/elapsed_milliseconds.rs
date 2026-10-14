#[path = "../../src/elapsed_milliseconds.rs"]
mod elapsed_milliseconds;

#[test]
fn converts_in_range_elapsed_milliseconds() {
    assert!(matches!(
        elapsed_milliseconds::elapsed_milliseconds(u128::from(u64::MAX)),
        Ok(u64::MAX)
    ));
}

#[test]
fn rejects_elapsed_millisecond_overflow() {
    assert!(matches!(
        elapsed_milliseconds::elapsed_milliseconds(u128::from(u64::MAX) + 1),
        Err(shared_errors::Error::AgentTooling {
            reason: shared_errors::AgentToolingRejection::LimitExceeded
        })
    ));
}
