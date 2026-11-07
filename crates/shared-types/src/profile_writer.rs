use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProfilePeerUnknownCause {
    UntrustedRuntime,
    DiscoveryOverflow,
    RuntimeUnreadable,
    SocketUnreadable,
    ProbeTimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ProfileWriterState {
    Alone,
    DaemonPeer,
    Unknown { cause: ProfilePeerUnknownCause },
}
