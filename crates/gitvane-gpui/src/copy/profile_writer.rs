use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};

pub const PROFILE_WRITER_REFRESH_FAILED: &str = "Could not read the profile writer state.";

fn cause_text(cause: ProfilePeerUnknownCause) -> &'static str {
    match cause {
        ProfilePeerUnknownCause::UntrustedRuntime => "the daemon runtime directory is not private",
        ProfilePeerUnknownCause::DiscoveryOverflow => {
            "too many daemon runtime directories were found"
        }
        ProfilePeerUnknownCause::RuntimeUnreadable => "the daemon runtime directory is unreadable",
        ProfilePeerUnknownCause::SocketUnreadable => "the daemon socket is unreadable",
        ProfilePeerUnknownCause::ProbeTimedOut => "the daemon socket did not answer in time",
    }
}

pub fn profile_writer_label(state: ProfileWriterState) -> Option<&'static str> {
    match state {
        ProfileWriterState::Alone => None,
        ProfileWriterState::DaemonPeer => Some("Background service"),
        ProfileWriterState::Unknown { .. } => Some("Peer state unknown"),
    }
}

pub fn profile_writer_title(state: ProfileWriterState) -> String {
    match state {
        ProfileWriterState::Alone => "This process is the only writer of the profile.".to_owned(),
        ProfileWriterState::DaemonPeer => {
            "GitVane's background service uses the same data. Nothing to do.".to_owned()
        }
        ProfileWriterState::Unknown { cause } => format!(
            "Whether another process writes to the profile is unknown: {}.",
            cause_text(cause)
        ),
    }
}

pub fn profile_writer_warning(state: ProfileWriterState) -> Option<String> {
    match state {
        ProfileWriterState::Alone | ProfileWriterState::DaemonPeer => None,
        ProfileWriterState::Unknown { cause } => Some(format!(
            "GitVane cannot tell whether its background service uses the same data: {}.",
            cause_text(cause)
        )),
    }
}
