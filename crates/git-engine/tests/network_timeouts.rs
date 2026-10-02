use git_engine::network_timeouts::{
    MAX_SERVER_TIMEOUT_MILLISECONDS, NetworkTimeouts, SERVER_CONNECT_TIMEOUT_MILLISECONDS,
    SERVER_TIMEOUT_MILLISECONDS,
};
use shared_errors::Error;

#[test]
fn network_timeouts_preserve_defaults_without_overrides() {
    let timeouts = NetworkTimeouts::from_overrides(None, None).unwrap();
    assert_eq!(timeouts.connect_milliseconds, SERVER_CONNECT_TIMEOUT_MILLISECONDS);
    assert_eq!(timeouts.server_milliseconds, SERVER_TIMEOUT_MILLISECONDS);
}

#[test]
fn slow_server_timeout_can_be_configured_before_startup() {
    let value = MAX_SERVER_TIMEOUT_MILLISECONDS.to_string();
    let timeouts = NetworkTimeouts::from_overrides(None, Some(&value)).unwrap();
    assert_eq!(timeouts.server_milliseconds, MAX_SERVER_TIMEOUT_MILLISECONDS);
    assert_eq!(timeouts.connect_milliseconds, SERVER_CONNECT_TIMEOUT_MILLISECONDS);
}

#[test]
fn invalid_timeout_overrides_fail_without_echoing_input() {
    let value = (MAX_SERVER_TIMEOUT_MILLISECONDS + 1).to_string();
    let error = NetworkTimeouts::from_overrides(None, Some(&value)).expect_err("oversized timeout");
    assert!(matches!(error, Error::Validation { .. }));
    let error = NetworkTimeouts::from_overrides(Some("secret-invalid-value"), None)
        .expect_err("invalid timeout");
    assert!(!error.to_string().contains("secret-invalid-value"));
    assert!(NetworkTimeouts::from_overrides(None, Some("0")).is_err());
    assert!(NetworkTimeouts::from_overrides(None, Some("-1")).is_err());
}
