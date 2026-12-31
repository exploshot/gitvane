use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};

fn cause_text(cause: ProfilePeerUnknownCause) -> &'static str {
    match cause {
        ProfilePeerUnknownCause::UntrustedRuntime => super::PROFILE_CAUSE_UNTRUSTED.as_str(),
        ProfilePeerUnknownCause::DiscoveryOverflow => super::PROFILE_CAUSE_OVERFLOW.as_str(),
        ProfilePeerUnknownCause::RuntimeUnreadable => super::PROFILE_CAUSE_RUNTIME.as_str(),
        ProfilePeerUnknownCause::SocketUnreadable => super::PROFILE_CAUSE_SOCKET.as_str(),
        ProfilePeerUnknownCause::ProbeTimedOut => super::PROFILE_CAUSE_TIMEOUT.as_str(),
    }
}

pub fn profile_writer_label(state: ProfileWriterState) -> Option<&'static str> {
    match state {
        ProfileWriterState::Alone => None,
        ProfileWriterState::DaemonPeer => Some(super::PROFILE_BACKGROUND_SERVICE.as_str()),
        ProfileWriterState::Unknown { .. } => Some(super::PROFILE_PEER_UNKNOWN.as_str()),
    }
}

pub fn profile_writer_title(state: ProfileWriterState) -> String {
    match state {
        ProfileWriterState::Alone => super::PROFILE_ONLY_WRITER.to_owned(),
        ProfileWriterState::DaemonPeer => super::PROFILE_SHARED_SERVICE.to_owned(),
        ProfileWriterState::Unknown { cause } => super::profile_writer_unknown(cause_text(cause)),
    }
}

pub fn profile_writer_warning(state: ProfileWriterState) -> Option<String> {
    match state {
        ProfileWriterState::Alone | ProfileWriterState::DaemonPeer => None,
        ProfileWriterState::Unknown { cause } => {
            Some(super::profile_service_unknown(cause_text(cause)))
        }
    }
}
