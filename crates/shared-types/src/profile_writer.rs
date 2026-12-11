use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfilePeerUnknownCause {
    UntrustedRuntime,
    DiscoveryOverflow,
    RuntimeUnreadable,
    SocketUnreadable,
    ProbeTimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ProfileWriterState {
    Alone,
    DaemonPeer,
    Unknown { cause: ProfilePeerUnknownCause },
}
