use gitvane_core::live_jobs::connection_failure;
use shared_errors::{ErrorClass, RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_protocol::RpcTypedFailure;

#[test]
fn live_connection_keeps_typed_refusals_through_the_daemon_reply() {
    let failures = [
        (RemoteConnectError::ConsentMissing, "remote_connect_consent_missing", ErrorClass::Refused),
        (
            RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability },
            "remote_connect_host_unreachable",
            ErrorClass::Transport,
        ),
        (
            RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Authentication },
            "remote_connect_authentication_refused",
            ErrorClass::Credential,
        ),
        (
            RemoteConnectError::HostKeyChanged { phase: RemoteConnectPhase::Capability },
            "remote_connect_host_key_changed",
            ErrorClass::Credential,
        ),
        (RemoteConnectError::InvalidCatalog, "remote_connect_invalid_catalog", ErrorClass::Refused),
    ];
    assert_eq!(failures.len(), 5);
    for (failure, code, class) in failures {
        let message = failure.to_string();
        let mapped = connection_failure(failure);
        assert_eq!(mapped.code(), code);
        assert_eq!(mapped.class(), class);
        assert_eq!(mapped.to_string(), message);
        let projected = RpcTypedFailure::from_error(&mapped).unwrap();
        assert_eq!(projected.code().unwrap(), code);
        assert_eq!(projected.class().unwrap(), class);
    }
}
