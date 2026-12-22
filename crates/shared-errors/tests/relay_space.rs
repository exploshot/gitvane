use std::collections::HashSet;

use shared_errors::{Error, ErrorClass, RELAY_SPACE_CODES, RelaySpaceError};

#[test]
fn every_relay_code_maps_to_its_own_variant() {
    let codes = [
        "unauthorized",
        "forbidden",
        "client_window_exceeded",
        "hook_window_exceeded",
        "hook_cap_exceeded",
        "space_cap_exceeded",
        "invalid_seqs",
        "enrollment_link_attempts_exceeded",
        "identity_quota_exceeded",
        "client_registrations_exceeded",
        "global_registrations_exceeded",
        "pool_exhausted",
        "client_concurrency_exceeded",
        "pending_cap_exceeded",
        "advisory_lock_saturated",
        "enrollment_codes_exhausted",
        "sync_sessions_exceeded",
        "sync_messages_exceeded",
        "sync_session_expired",
        "not_found",
        "blob_too_large",
        "storage_quota_exceeded",
        "invalid_hash",
        "invalid_signature",
        "malformed_message",
        "endpoint_key_in_use",
        "invalid_endpoint_key",
        "invalid_endpoint_proof",
        "authorization_pending",
        "slow_down",
        "access_denied",
        "expired_token",
        "internal",
        "lagged",
        "watch_lagged",
    ];
    assert_eq!(RELAY_SPACE_CODES.len(), codes.len());
    let reasons: HashSet<RelaySpaceError> =
        codes.iter().map(|code| RelaySpaceError::from_relay_code(code).unwrap()).collect();
    assert_eq!(reasons.len(), codes.len());
}

#[test]
fn an_unknown_relay_code_is_an_error() {
    assert!(matches!(
        RelaySpaceError::from_relay_code("made_up"),
        Err(Error::RelaySpace { reason: RelaySpaceError::UnknownCode })
    ));
}

#[test]
fn space_errors_are_registered_with_a_class() {
    let denied = Error::RelaySpace { reason: RelaySpaceError::Unauthorized };
    assert_eq!(denied.class(), ErrorClass::Credential);
    let refused = Error::RelaySpace { reason: RelaySpaceError::Unauthentic };
    assert_eq!(refused.class(), ErrorClass::Refused);
    assert_eq!(shared_errors::error_class_for_code(refused.code()), Some(refused.class()));
}
