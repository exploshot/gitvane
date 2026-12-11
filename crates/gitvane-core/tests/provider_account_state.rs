use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use gitvane_core::provider_account_state::{
    AccountAvailability, CredentialCause, SIGN_IN_POLL_DEFAULT_SECONDS,
    SIGN_IN_POLL_MAXIMUM_SECONDS, SIGN_IN_POLL_MINIMUM_SECONDS, SignInOutcome, SignInStep,
    account_availability, credential_cause_groups, follow_sign_in, sign_in_poll_delay,
    sign_in_step,
};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use shared_types::provider::{
    ProviderAccountUnavailable, ProviderAccountView, ProviderDeployment, ProviderKind,
    ProviderSignInState, ProviderSignInStatus,
};

const ATTEMPT: &str = "attempt-1";

fn unavailable(
    connection_id: &str,
    reason: Option<CredentialStoreUnavailableReason>,
) -> ProviderAccountUnavailable {
    ProviderAccountUnavailable {
        connection_id: connection_id.to_owned(),
        detail: "unavailable".to_owned(),
        error_code: "provider_transport".to_owned(),
        can_disconnect: true,
        credential_store_reason: reason,
        provider_account_id: None,
    }
}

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

fn connected_account() -> ProviderAccountView {
    ProviderAccountView {
        connection_id: "github|https://api.github.com:443|1".to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: "1".to_owned(),
        login: "reviewer".to_owned(),
        api_origin: "https://api.github.com:443".to_owned(),
        web_origin: "https://github.com:443".to_owned(),
        server_version: None,
        provider_account_id: "1".to_owned(),
        compatibility: None,
    }
}

#[test]
fn credential_reasons_map_to_typed_account_states() {
    let cases = [
        (
            Some(CredentialStoreUnavailableReason::PromptPending),
            AccountAvailability::CredentialPending,
        ),
        (Some(CredentialStoreUnavailableReason::Slow), AccountAvailability::CredentialBusy),
        (
            Some(CredentialStoreUnavailableReason::Locked),
            AccountAvailability::Credential(CredentialCause::Locked),
        ),
        (
            Some(CredentialStoreUnavailableReason::Denied),
            AccountAvailability::Credential(CredentialCause::Denied),
        ),
        (
            Some(CredentialStoreUnavailableReason::ServiceMissing),
            AccountAvailability::Credential(CredentialCause::ServiceMissing),
        ),
        (
            Some(CredentialStoreUnavailableReason::Unrecognised),
            AccountAvailability::Credential(CredentialCause::Unrecognised),
        ),
        (None, AccountAvailability::Unavailable { code: "provider_transport".to_owned() }),
    ];
    assert_eq!(cases.len(), 7);
    for (reason, expected) in cases {
        assert_eq!(account_availability(&unavailable("github|1", reason)), expected);
    }
}

#[test]
fn credential_causes_group_sorted_members_and_skip_transient_reasons() {
    let accounts = [
        unavailable("github|b", Some(CredentialStoreUnavailableReason::Locked)),
        unavailable("github|a", Some(CredentialStoreUnavailableReason::Locked)),
        unavailable("gitlab|c", Some(CredentialStoreUnavailableReason::Denied)),
        unavailable("gitlab|d", Some(CredentialStoreUnavailableReason::PromptPending)),
        unavailable("gitlab|e", Some(CredentialStoreUnavailableReason::Slow)),
        unavailable("gitlab|f", None),
    ];
    let groups = credential_cause_groups(&accounts);
    assert_eq!(groups.len(), 2);
    let locked: Vec<&str> = groups[&CredentialCause::Locked].iter().map(String::as_str).collect();
    assert_eq!(locked, vec!["github|a", "github|b"]);
    assert_eq!(groups[&CredentialCause::Denied], BTreeSet::from(["gitlab|c".to_owned()]));
}

#[test]
fn sign_in_poll_delay_defaults_and_is_clamped() {
    let delay = |poll| sign_in_poll_delay(&sign_in(ProviderSignInState::Waiting, poll));
    assert_eq!(delay(None), Duration::from_secs(u64::from(SIGN_IN_POLL_DEFAULT_SECONDS)));
    assert_eq!(delay(Some(0)), Duration::from_secs(u64::from(SIGN_IN_POLL_MINIMUM_SECONDS)));
    assert_eq!(delay(Some(7)), Duration::from_secs(7));
    assert_eq!(delay(Some(3_600)), Duration::from_secs(u64::from(SIGN_IN_POLL_MAXIMUM_SECONDS)));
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
async fn follow_sign_in_adopts_the_connected_account() {
    let mut connected = sign_in(ProviderSignInState::Connected, None);
    connected.account = Some(connected_account());
    let polls = Polls::new(vec![sign_in(ProviderSignInState::Exchanging, Some(1)), connected]);
    let outcome = follow_sign_in(sign_in(ProviderSignInState::Waiting, Some(1)), |attempt| {
        polls.poll(attempt)
    })
    .await
    .unwrap();
    assert!(matches!(outcome, SignInOutcome::Connected(_)));
    assert_eq!(*polls.attempts.lock().unwrap(), vec![ATTEMPT.to_owned(); 2]);
}

#[tokio::test(start_paused = true)]
async fn follow_sign_in_stops_on_a_terminal_state() {
    let polls = Polls::new(vec![sign_in(ProviderSignInState::Denied, None)]);
    let outcome =
        follow_sign_in(sign_in(ProviderSignInState::Opening, None), |attempt| polls.poll(attempt))
            .await
            .unwrap();
    assert!(matches!(
        outcome,
        SignInOutcome::Ended(status) if status.state == ProviderSignInState::Denied
    ));
    assert_eq!(polls.attempts.lock().unwrap().len(), 1);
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
