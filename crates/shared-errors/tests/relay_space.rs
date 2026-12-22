use shared_errors::{Error, RelayRefusal, RelaySpaceError};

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
