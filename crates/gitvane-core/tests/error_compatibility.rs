use gitvane_core::oauth::{SessionError, SessionResponse};
use gitvane_core::pr_fact_refresh::validation_reason;
use gitvane_core::pull_request_sync::classify_error_to_sync_failure;
use shared_errors::{Error, ErrorClass};
use store::PullRequestSyncFailure;

#[test]
fn unmatched_callback_survives_the_session_wire_as_invalid_input() {
    let response = SessionResponse(Err(SessionError::from(Error::OAuthCallbackUnmatched)));
    let wire = serde_json::to_string(&response).unwrap();
    let response: SessionResponse = serde_json::from_str(&wire).unwrap();
    let error = response.completed().unwrap_err();
    assert!(matches!(error, Error::OAuthCallbackUnmatched));
    assert_eq!(error.class(), ErrorClass::InvalidInput);
    assert_eq!(error.code(), "oauth_callback_unmatched");
}

#[test]
fn typed_sync_errors_keep_their_failure_and_reason() {
    let reconnect = Error::ProviderReconnectRequired { provider: "github".into() };
    let cases = [
        (
            Error::ProviderPageRepeated,
            PullRequestSyncFailure::InvalidPage,
            "pagination cursor repeated the provider page",
        ),
        (
            reconnect.clone(),
            PullRequestSyncFailure::provider("provider", None, &reconnect.to_string()),
            "the stored provider authorization is no longer valid; reconnect the account",
        ),
        (
            Error::ProviderAccountNotConnected,
            PullRequestSyncFailure::InvalidPage,
            "Provider account is not connected",
        ),
    ];
    let population = cases
        .iter()
        .filter(|(error, _, _)| shared_errors::ERROR_CODES.contains(&error.code()))
        .count();
    assert!(population >= 3);
    for (error, failure, reason) in cases {
        assert_eq!(classify_error_to_sync_failure(&error), failure);
        assert_eq!(validation_reason(&error).as_deref(), Some(reason));
        assert_eq!(
            validation_reason(&error.with_dispatch_phase(shared_errors::DispatchPhase::PostSend))
                .as_deref(),
            Some(reason)
        );
    }
}

#[test]
fn session_timeout_reserves_reply_time_after_provider_readiness() {
    assert_eq!(
        gitvane_core::oauth::SESSION_TIMEOUT,
        providers::oauth::attempt::READY_TIMEOUT + std::time::Duration::from_secs(5),
    );
}
