use super::{
    ACCOUNT_CREDENTIAL_DENIED, ACCOUNT_CREDENTIAL_LOCKED, ACCOUNT_CREDENTIAL_PROMPT_CLOSED,
    ACCOUNT_CREDENTIAL_SERVICE_MISSING, ACCOUNT_CREDENTIAL_UNFINISHED,
    ACCOUNT_CREDENTIAL_UNOPENABLE, ACCOUNT_CREDENTIAL_UNRECOGNISED, ACCOUNT_GITVANE_CONNECTED,
    ACCOUNT_GITVANE_DISCONNECTED, ACCOUNT_GITVANE_FAILED, ACCOUNT_SIGN_IN_DENIED,
    ACCOUNT_SIGN_IN_EXPIRED, ACCOUNT_SIGN_IN_FAILED,
};

use crate::symbols::ORIGIN_DEFAULT_PORT;
use shared_errors::CredentialStoreUnavailableReason;
use shared_types::gitvane_account::GitVaneConnectionState;
use shared_types::provider::{ProviderCompatibilityVerdict, ProviderSignInState};

#[cfg(target_os = "macos")]
pub const ACCOUNT_CREDENTIAL_WAITING: ::texts::Text = super::ACCOUNT_CREDENTIAL_WAITING_MACOS;
#[cfg(not(target_os = "macos"))]
pub const ACCOUNT_CREDENTIAL_WAITING: ::texts::Text = super::ACCOUNT_CREDENTIAL_WAITING_OTHER;

pub fn sign_in_failure(state: ProviderSignInState) -> ::texts::Text {
    match state {
        ProviderSignInState::Expired => ACCOUNT_SIGN_IN_EXPIRED,
        ProviderSignInState::Denied => ACCOUNT_SIGN_IN_DENIED,
        _ => ACCOUNT_SIGN_IN_FAILED,
    }
}

pub fn gitvane_state_line(state: GitVaneConnectionState) -> &'static str {
    match state {
        GitVaneConnectionState::Pending => super::ACCOUNT_GITVANE_WAITING.as_str(),
        GitVaneConnectionState::Connected => ACCOUNT_GITVANE_CONNECTED.as_str(),
        GitVaneConnectionState::Revoked => super::ACCOUNT_GITVANE_REVOKED.as_str(),
        GitVaneConnectionState::Unconfigured => super::ACCOUNT_GITVANE_NO_SERVER.as_str(),
        GitVaneConnectionState::Disconnected
        | GitVaneConnectionState::Denied
        | GitVaneConnectionState::Expired
        | GitVaneConnectionState::Cancelled => ACCOUNT_GITVANE_DISCONNECTED.as_str(),
    }
}

pub fn gitvane_failure(state: GitVaneConnectionState) -> ::texts::Text {
    match state {
        GitVaneConnectionState::Denied => ACCOUNT_SIGN_IN_DENIED,
        GitVaneConnectionState::Expired => ACCOUNT_SIGN_IN_EXPIRED,
        _ => ACCOUNT_GITVANE_FAILED,
    }
}

pub fn credential_state(reason: CredentialStoreUnavailableReason) -> &'static str {
    match reason {
        CredentialStoreUnavailableReason::Slow => super::ACCOUNT_KEYCHAIN_ASKING.as_str(),
        CredentialStoreUnavailableReason::PromptPending => {
            super::ACCOUNT_KEYCHAIN_PERMISSION.as_str()
        }
        CredentialStoreUnavailableReason::Locked => super::ACCOUNT_KEYCHAIN_LOCKED.as_str(),
        CredentialStoreUnavailableReason::Denied => super::ACCOUNT_KEYCHAIN_DENIED.as_str(),
        CredentialStoreUnavailableReason::ServiceMissing => {
            super::ACCOUNT_KEYCHAIN_NO_SERVICE.as_str()
        }
        CredentialStoreUnavailableReason::Unopenable => super::ACCOUNT_KEYCHAIN_UNREADABLE.as_str(),
        CredentialStoreUnavailableReason::Unrecognised => super::ACCOUNT_KEYCHAIN_FAILED.as_str(),
        CredentialStoreUnavailableReason::Unfinished => super::ACCOUNT_KEYCHAIN_TIMED_OUT.as_str(),
    }
}

const ORIGIN_SCHEME: &str = "https://";

pub fn origin_host(origin: &str) -> &str {
    origin.trim_start_matches(ORIGIN_SCHEME).trim_end_matches(ORIGIN_DEFAULT_PORT)
}

pub fn compatibility_verdict(verdict: ProviderCompatibilityVerdict, minimum: &str) -> String {
    match verdict {
        ProviderCompatibilityVerdict::Compatible => super::ACCOUNT_VERSION_SUPPORTED.to_owned(),
        ProviderCompatibilityVerdict::BelowMinimum => super::account_version_below(minimum),
        ProviderCompatibilityVerdict::Unverified => super::ACCOUNT_VERSION_UNKNOWN.to_owned(),
    }
}

pub fn credential_note(reason: CredentialStoreUnavailableReason) -> ::texts::Text {
    match reason {
        CredentialStoreUnavailableReason::Slow => ACCOUNT_CREDENTIAL_WAITING,
        CredentialStoreUnavailableReason::PromptPending => ACCOUNT_CREDENTIAL_PROMPT_CLOSED,
        CredentialStoreUnavailableReason::Locked => ACCOUNT_CREDENTIAL_LOCKED,
        CredentialStoreUnavailableReason::Denied => ACCOUNT_CREDENTIAL_DENIED,
        CredentialStoreUnavailableReason::ServiceMissing => ACCOUNT_CREDENTIAL_SERVICE_MISSING,
        CredentialStoreUnavailableReason::Unopenable => ACCOUNT_CREDENTIAL_UNOPENABLE,
        CredentialStoreUnavailableReason::Unrecognised => ACCOUNT_CREDENTIAL_UNRECOGNISED,
        CredentialStoreUnavailableReason::Unfinished => ACCOUNT_CREDENTIAL_UNFINISHED,
    }
}

pub fn projects_chosen(count: usize) -> String {
    super::account_projects_chosen(count, shared_types::MAX_REPOSITORY_ISSUE_PREFIXES)
}
