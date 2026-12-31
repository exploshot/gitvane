use super::CLONE_SSH_KEY_REJECTED;

use shared_types::remote_clone::{CloneFailure, CloneTransport};

pub const CLONE_DEFAULT_FOLDER: &str = "Development";

pub fn clone_hint(forge: &str, transport: &str) -> String {
    format!("{forge} · {transport}")
}

pub fn clone_failure(failure: CloneFailure, transport: CloneTransport) -> &'static str {
    match failure {
        CloneFailure::AuthenticationRejected if transport == CloneTransport::Ssh => {
            CLONE_SSH_KEY_REJECTED.as_str()
        }
        CloneFailure::DestinationRefused => super::CLONE_FAILED_DESTINATION_REFUSED.as_str(),
        CloneFailure::DestinationConflict => super::CLONE_FAILED_DESTINATION_EXISTS.as_str(),
        CloneFailure::AuthenticationRejected => super::CLONE_FAILED_SIGN_IN.as_str(),
        CloneFailure::HostUnreachable => super::CLONE_FAILED_UNREACHABLE.as_str(),
        CloneFailure::LocalNetworkUnreachable => super::CLONE_FAILED_LOCAL_NETWORK.as_str(),
        CloneFailure::GitFailed => super::CLONE_FAILED_UNFINISHED.as_str(),
        CloneFailure::HostKeyUntrusted => super::CLONE_FAILED_HOST_KEY.as_str(),
        CloneFailure::DaemonRefused => super::CLONE_FAILED_REQUEST_REFUSED.as_str(),
    }
}
