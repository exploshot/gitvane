use super::*;

#[test]
fn unavailable_host_errors_are_logged_once_until_recovery() {
    let error = shared_errors::Error::AgentRunHostUnavailable {
        reason: shared_errors::RunHostUnavailableReason::InitializationFailed,
    };
    let mut previous = None;
    assert!(!should_log_tick_error(
        &mut previous,
        &shared_errors::Error::AgentRunHostUnavailable {
            reason: shared_errors::RunHostUnavailableReason::Starting,
        }
    ));
    assert!(should_log_tick_error(&mut previous, &error));
    assert!(!should_log_tick_error(&mut previous, &error));
    previous = None;
    assert!(should_log_tick_error(&mut previous, &error));
    assert!(should_log_tick_error(&mut previous, &shared_errors::Error::HistoryIndexCancelled));
    assert!(should_log_tick_error(&mut previous, &error));
}
