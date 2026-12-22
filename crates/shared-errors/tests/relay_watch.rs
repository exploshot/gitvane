use shared_errors::{Error, ErrorClass, RelayWatchError};

#[test]
fn relay_watch_reasons_have_distinct_codes_and_classes() {
    for (reason, code, class) in [
        (RelayWatchError::Unauthorized, "relay_watch_unauthorized", ErrorClass::Credential),
        (
            RelayWatchError::InvalidConfiguration,
            "relay_watch_invalid_configuration",
            ErrorClass::InvalidInput,
        ),
        (RelayWatchError::Transport, "relay_watch", ErrorClass::Transport),
    ] {
        let error = Error::RelayWatch { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
    }
}
