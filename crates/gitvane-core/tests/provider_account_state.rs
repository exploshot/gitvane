use gitvane_core::provider_account_state::{SignInStep, follow_sign_in, sign_in_step};
use shared_errors::Error;
use shared_types::provider::{ProviderKind, ProviderSignInState, ProviderSignInStatus};
use std::collections::VecDeque;
use std::sync::Mutex;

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

struct Polls {
    replies: Mutex<VecDeque<ProviderSignInStatus>>,
    attempts: Mutex<Vec<String>>,
}

impl Polls {
    fn new(replies: Vec<ProviderSignInStatus>) -> Self {
        Self { replies: Mutex::new(replies.into()), attempts: Mutex::new(Vec::new()) }
    }

    async fn poll(&self, attempt: String) -> shared_errors::Result<ProviderSignInStatus> {
        self.attempts.lock().unwrap().push(attempt);
        Ok(self.replies.lock().unwrap().pop_front().unwrap())
    }
}

#[tokio::test(start_paused = true)]
async fn follow_sign_in_rejects_a_status_for_another_attempt() {
    let mut foreign = sign_in(ProviderSignInState::Waiting, None);
    foreign.attempt_id = "attempt-2".to_owned();
    let polls = Polls::new(vec![foreign]);
    let error =
        follow_sign_in(sign_in(ProviderSignInState::Waiting, None), |attempt| polls.poll(attempt))
            .await
            .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
}
