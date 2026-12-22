use shared_errors::{Error, ErrorClass, RelayRefusal, RelaySpaceError};

#[test]
fn a_relay_code_maps_to_its_variant() {
    let cases = [
        ("unauthorized", RelayRefusal::Unauthorized),
        ("storage_quota_exceeded", RelayRefusal::StorageQuotaExceeded),
        ("watch_lagged", RelayRefusal::WatchLagged),
    ];
    assert_eq!(cases.len(), 3);
    for (code, refusal) in cases {
        let reason = RelaySpaceError::from_relay_code(code).unwrap();
        assert_eq!(reason, RelaySpaceError::Relay(refusal));
    }
}

#[test]
fn an_unknown_relay_code_is_an_error() {
    assert!(matches!(
        RelaySpaceError::from_relay_code("made_up"),
        Err(Error::RelaySpace { reason: RelaySpaceError::UnknownCode })
    ));
}

#[test]
fn space_errors_a_client_must_tell_apart_have_their_own_codes() {
    let relay = RelaySpaceError::Relay;
    let cases = [
        (relay(RelayRefusal::Unauthorized), "relay_space_unauthorized", ErrorClass::Credential),
        (relay(RelayRefusal::NotFound), "relay_space_not_found", ErrorClass::NotFound),
        (relay(RelayRefusal::StorageQuotaExceeded), "relay_space_quota", ErrorClass::Refused),
        (RelaySpaceError::Unauthentic, "relay_space", ErrorClass::Refused),
    ];
    assert_eq!(cases.len(), 4);
    for (reason, code, class) in cases {
        let error = Error::RelaySpace { reason };
        assert_eq!((error.code(), error.class()), (code, class));
    }
}
