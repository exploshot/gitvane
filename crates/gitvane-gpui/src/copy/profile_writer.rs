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
        ProfileWriterState::DaemonPeer => Some("Daemon shares profile"),
        ProfileWriterState::Unknown { .. } => Some("Peer state unknown"),
    }
}

pub fn profile_writer_title(state: ProfileWriterState) -> String {
    match state {
        ProfileWriterState::Alone => "This process is the only writer of the profile.".to_owned(),
        ProfileWriterState::DaemonPeer => "A live daemon writes to the same profile.".to_owned(),
        ProfileWriterState::Unknown { cause } => format!(
            "Whether another process writes to the profile is unknown: {}.",
            cause_text(cause)
        ),
    }
}

pub fn profile_writer_transition(state: ProfileWriterState) -> String {
    match state {
        ProfileWriterState::Alone => {
            "The daemon left the profile; this process is the only writer.".to_owned()
        }
        ProfileWriterState::DaemonPeer => {
            "A live daemon now shares the profile with this process.".to_owned()
        }
        ProfileWriterState::Unknown { cause } => {
            format!("Profile peer state is unknown: {}.", cause_text(cause))
        }
    }
}
