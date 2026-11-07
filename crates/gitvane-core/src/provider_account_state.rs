use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::Duration;

use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::provider::{
    ProviderAccountUnavailable, ProviderAccountView, ProviderSignInState, ProviderSignInStatus,
};

pub const SIGN_IN_POLL_DEFAULT_SECONDS: u32 = 5;
pub const SIGN_IN_POLL_MINIMUM_SECONDS: u32 = 1;
pub const SIGN_IN_POLL_MAXIMUM_SECONDS: u32 = 60;

const SIGN_IN_ATTEMPT_MISMATCH: &str = "sign-in status belongs to a different attempt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CredentialCause {
    Locked,
    Denied,
    ServiceMissing,
    Unrecognised,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountAvailability {
    CredentialPending,
    CredentialBusy,
    Credential(CredentialCause),
    Unavailable { code: String },
}

impl AccountAvailability {
    pub fn cause(&self) -> Option<CredentialCause> {
        match self {
            Self::Credential(cause) => Some(*cause),
            Self::CredentialPending | Self::CredentialBusy | Self::Unavailable { .. } => None,
        }
    }
}

pub fn account_availability(account: &ProviderAccountUnavailable) -> AccountAvailability {
    match account.credential_store_reason {
        Some(CredentialStoreUnavailableReason::PromptPending) => {
            AccountAvailability::CredentialPending
        }
        Some(CredentialStoreUnavailableReason::Slow) => AccountAvailability::CredentialBusy,
        Some(CredentialStoreUnavailableReason::Locked) => {
            AccountAvailability::Credential(CredentialCause::Locked)
        }
        Some(CredentialStoreUnavailableReason::Denied) => {
            AccountAvailability::Credential(CredentialCause::Denied)
        }
        Some(CredentialStoreUnavailableReason::ServiceMissing) => {
            AccountAvailability::Credential(CredentialCause::ServiceMissing)
        }
        Some(CredentialStoreUnavailableReason::Unrecognised) => {
            AccountAvailability::Credential(CredentialCause::Unrecognised)
        }
        None => AccountAvailability::Unavailable { code: account.error_code.clone() },
    }
}

pub fn credential_cause_groups(
    accounts: &[ProviderAccountUnavailable],
) -> BTreeMap<CredentialCause, BTreeSet<String>> {
    accounts.iter().fold(BTreeMap::new(), |mut groups, account| {
        if let Some(cause) = account_availability(account).cause() {
            groups.entry(cause).or_default().insert(account.connection_id.clone());
        }
        groups
    })
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInStep {
    Poll(Duration),
    Connected,
    Ended,
}

pub fn sign_in_step(status: &ProviderSignInStatus) -> SignInStep {
    if sign_in_active(status.state) {
        SignInStep::Poll(sign_in_poll_delay(status))
    } else if status.state == ProviderSignInState::Connected && status.account.is_some() {
        SignInStep::Connected
    } else {
        SignInStep::Ended
    }
}

#[derive(Debug, Clone)]
pub enum SignInOutcome {
    Connected(ProviderAccountView),
    Ended(ProviderSignInStatus),
}

pub async fn follow_sign_in<F, Fut>(
    started: ProviderSignInStatus,
    mut poll: F,
) -> Result<SignInOutcome>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<ProviderSignInStatus>>,
{
    let attempt_id = started.attempt_id.clone();
    let mut status = started;
    loop {
        if status.attempt_id != attempt_id {
            return Err(Error::Validation { reason: SIGN_IN_ATTEMPT_MISMATCH.to_owned() });
        }
        match sign_in_step(&status) {
            SignInStep::Poll(delay) => {
                tokio::time::sleep(delay).await;
                status = poll(attempt_id.clone()).await?;
            }
            SignInStep::Connected => {
                return match status.account.take() {
                    Some(account) => Ok(SignInOutcome::Connected(account)),
                    None => Ok(SignInOutcome::Ended(status)),
                };
            }
            SignInStep::Ended => return Ok(SignInOutcome::Ended(status)),
        }
    }
}
