use std::time::Duration;

use shared_types::provider::{ProviderAccountView, ProviderSignInState, ProviderSignInStatus};

pub const SIGN_IN_POLL_DEFAULT_SECONDS: u32 = 5;
pub const SIGN_IN_POLL_MINIMUM_SECONDS: u32 = 1;
pub const SIGN_IN_POLL_MAXIMUM_SECONDS: u32 = 60;

pub fn sign_in_poll_delay(status: &ProviderSignInStatus) -> Duration {
    Duration::from_secs(u64::from(
        status.poll_interval_seconds.map_or(SIGN_IN_POLL_DEFAULT_SECONDS, |seconds| {
            seconds.clamp(SIGN_IN_POLL_MINIMUM_SECONDS, SIGN_IN_POLL_MAXIMUM_SECONDS)
        }),
    ))
}

pub fn sign_in_active(state: ProviderSignInState) -> bool {
    matches!(
        state,
        ProviderSignInState::Idle
            | ProviderSignInState::Opening
            | ProviderSignInState::Waiting
            | ProviderSignInState::Exchanging
    )
}

#[derive(Debug, Clone)]
pub enum SignInStep {
    Poll(Duration),
    Connected(Box<ProviderAccountView>),
    Ended,
}

pub fn sign_in_step(status: &ProviderSignInStatus) -> SignInStep {
    if sign_in_active(status.state) {
        return SignInStep::Poll(sign_in_poll_delay(status));
    }
    match (&status.account, status.state) {
        (Some(account), ProviderSignInState::Connected) => {
            SignInStep::Connected(Box::new(account.clone()))
        }
        _ => SignInStep::Ended,
    }
}
