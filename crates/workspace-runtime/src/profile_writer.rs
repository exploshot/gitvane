use crate::daemon_runtime::{
    RuntimeBase, RuntimeFault, SOCKET_NAME, SocketProbe, explicit_runtime,
    private_runtime_directory, probe_socket, runtime_base, runtime_candidates,
};
use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use std::path::{Path, PathBuf};

enum Observation {
    Live,
    Absent,
    TimedOut,
}

pub async fn derive_profile_writer_state(requested_runtime: Option<&Path>) -> ProfileWriterState {
    let candidates = match candidate_runtimes(explicit_runtime(requested_runtime)) {
        Ok(candidates) => candidates,
        Err(fault) => return unknown(&fault),
    };
    let mut unreadable = None;
    for runtime in candidates {
        match observe(&runtime).await {
            Ok(Observation::Live) => return ProfileWriterState::DaemonPeer,
            Ok(Observation::Absent) => {}
            Ok(Observation::TimedOut) => {
                unreadable = unreadable.or(Some(ProfilePeerUnknownCause::ProbeTimedOut));
            }
            Err(fault) => {
                unreadable = unreadable.or(Some(cause(&fault)));
            }
        }
    }
    match unreadable {
        Some(cause) => ProfileWriterState::Unknown { cause },
        None => ProfileWriterState::Alone,
    }
}

fn candidate_runtimes(explicit: Option<PathBuf>) -> Result<Vec<PathBuf>, RuntimeFault> {
    if let Some(runtime) = explicit {
        return Ok(vec![runtime]);
    }
    match runtime_candidates(&runtime_base())? {
        RuntimeBase::Absent | RuntimeBase::NotPrivate => Ok(Vec::new()),
        RuntimeBase::Candidates { daemons, run_hosts } => {
            Ok(daemons.into_iter().chain(run_hosts).collect())
        }
    }
}

async fn observe(runtime: &Path) -> Result<Observation, RuntimeFault> {
    if !private_runtime_directory(runtime)? {
        return Ok(Observation::Absent);
    }
    Ok(match probe_socket(&runtime.join(SOCKET_NAME)).await? {
        SocketProbe::Live(_) => Observation::Live,
        SocketProbe::Absent => Observation::Absent,
        SocketProbe::TimedOut => Observation::TimedOut,
    })
}

fn unknown(fault: &RuntimeFault) -> ProfileWriterState {
    ProfileWriterState::Unknown { cause: cause(fault) }
}

fn cause(fault: &RuntimeFault) -> ProfilePeerUnknownCause {
    match fault {
        RuntimeFault::Untrusted => ProfilePeerUnknownCause::UntrustedRuntime,
        RuntimeFault::Overflow => ProfilePeerUnknownCause::DiscoveryOverflow,
        RuntimeFault::RuntimeIo { .. } => ProfilePeerUnknownCause::RuntimeUnreadable,
        RuntimeFault::SocketIo { .. } => ProfilePeerUnknownCause::SocketUnreadable,
    }
}
