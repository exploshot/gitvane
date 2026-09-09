#![cfg(unix)]

mod client;
mod connection;
mod server;

pub use client::RemoteClient;
pub use connection::{AuthSecret, Cancellation, TransportLimits};
pub use server::{ReadHandler, RemoteServer};

mod events;
pub use events::{
    invalidation_channel, ClientInvalidations, InvalidationReceiver, InvalidationSink,
    PendingInvalidation,
};

mod ssh_tunnel;
pub use ssh_tunnel::{SshTunnel, SshTunnelConfig, SshTunnelExit};

mod ssh_probe;
pub use ssh_probe::{probe_daemon, DaemonProbeState, SshProbeConfig, SshProbeResult};

mod daemon_artifact;
pub use daemon_artifact::{verify_daemon_artifact_bundle, VerifiedDaemonArtifact};

mod ssh_launcher;
pub use ssh_launcher::{SshDaemonLauncher, SshLauncherConfig, SshLauncherExit, SshLauncherOutput};

mod ssh_staging;
pub use ssh_staging::{
    discover_ssh_host, stage_daemon, SshHostCapabilities, SshStagingConfig, StagedDaemon,
};

mod ssh_bootstrap;
pub use ssh_bootstrap::{prepare_and_launch, OwnedRemoteDaemon};

mod ssh_connect;
pub use ssh_connect::{
    connect_owned_remote, OwnedRemoteConnection, RemoteConnectionParts, SshConnectConfig,
};
