use gitvane_core::provider_account_state::{SignInStep, sign_in_step};
use shared_types::provider::{ProviderKind, ProviderSignInState, ProviderSignInStatus};

const ATTEMPT: &str = "attempt-1";

fn sign_in(state: ProviderSignInState, poll: Option<u32>) -> ProviderSignInStatus {
    ProviderSignInStatus {
        attempt_id: ATTEMPT.to_owned(),
        kind: ProviderKind::GitHub,
        state,
        verification_url: None,
        user_code: None,
        expires_in_seconds: None,
        poll_interval_seconds: poll,
        account: None,
        failure: None,
    }
}

#[test]
fn only_active_states_keep_polling() {
    let active = [
        ProviderSignInState::Idle,
        ProviderSignInState::Opening,
        ProviderSignInState::Waiting,
        ProviderSignInState::Exchanging,
    ];
    let ended = [
        ProviderSignInState::Cancelled,
        ProviderSignInState::Expired,
        ProviderSignInState::Denied,
        ProviderSignInState::Failed,
        ProviderSignInState::Connected,
    ];
    assert_eq!(active.len() + ended.len(), 9);
    for state in active {
        assert!(matches!(sign_in_step(&sign_in(state, None)), SignInStep::Poll(_)));
    }
    for state in ended {
        assert!(matches!(sign_in_step(&sign_in(state, None)), SignInStep::Ended));
    }
}
