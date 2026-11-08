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

pub fn profile_writer_label(state: ProfileWriterState) -> &'static str {
    match state {
        ProfileWriterState::Alone => "Sole writer",
        ProfileWriterState::DaemonPeer => "Daemon shares profile",
        ProfileWriterState::Unknown { .. } => "Peer state unknown",
    }
}

pub fn profile_writer_unknown(cause: ProfilePeerUnknownCause) -> String {
    format!("Profile peer state is unknown: {}.", cause_text(cause))
}
