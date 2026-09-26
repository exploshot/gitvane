#![cfg(unix)]

mod host_credentials;
pub use host_credentials::HostSshAgent;

mod client;
mod connection;
mod server;

pub use client::{shutdown_driver, RemoteClient};
pub use connection::{AuthSecret, Cancellation, TransportLimits};
pub use server::{ReadHandler, RemoteServer};

mod events;
pub use events::{
    clone_progress_channel, invalidation_channel, worker_frame_channel, ClientCloneProgress,
    ClientInvalidations, ClientWorkerOutput, CloneProgressReceiver, CloneProgressSink,
    InvalidationReceiver, InvalidationSink, PendingInvalidation, TerminalReceipt,
    WorkerFrameReceiver, WorkerFrameSink, CLONE_PROGRESS_QUEUE_EXHAUSTED,
    CLONE_PROGRESS_STREAM_CLOSED, MAX_PENDING_WORKER_FRAMES, WORKER_OUTPUT_QUEUE_EXHAUSTED,
    WORKER_OUTPUT_STREAM_CLOSED,
};

mod ssh_tunnel;
pub use ssh_tunnel::{SshTunnel, SshTunnelConfig, SshTunnelExit};

mod ssh_probe;
pub use ssh_probe::{probe_daemon, DaemonProbeState, SshProbeConfig, SshProbeResult};

mod daemon_artifact;
pub use daemon_artifact::{
    load_daemon_artifact_catalog, verify_daemon_artifact_bundle, VerifiedDaemonArtifact,
    DAEMON_ARTIFACT_TARGETS,
};

mod ssh_launcher;
pub use ssh_launcher::{SshDaemonLauncher, SshLauncherConfig, SshLauncherExit, SshLauncherOutput};

mod ssh_staging;
pub use ssh_staging::{
    append_error, decode_host_capabilities, decode_stage, deliver_staged, discover_ssh_host,
    stage_daemon, SshHostCapabilities, SshStagingConfig, StagedDaemon,
};

mod ssh_bootstrap;
#[cfg(feature = "bootstrap-write-test-support")]
pub use ssh_bootstrap::prepare_and_launch_with_write_gate;
pub use ssh_bootstrap::{deliver_owned, prepare_and_launch, OwnedRemoteDaemon};
#[cfg(feature = "bootstrap-write-test-support")]
pub use ssh_staging::BootstrapWriteGate;

mod remote_consent;
pub use remote_consent::{
    daemon_deployment_consent_request, DaemonDeploymentConsent, DeploymentConsentToken,
};

mod ssh_connect;
pub use ssh_connect::{
    connect_owned_remote, OwnedRemoteConnection, RemoteConnectionParts, SshConnectConfig,
};

mod ssh_capture;
mod ssh_invocation;

mod ssh_config;
pub use ssh_config::{
    list_ssh_config_hosts, list_ssh_config_hosts_at, MAX_FILE_BYTES as MAX_SSH_CONFIG_FILE_BYTES,
    MAX_INCLUDE_DEPTH as MAX_SSH_CONFIG_INCLUDE_DEPTH,
    MAX_INCLUDE_FILES as MAX_SSH_CONFIG_INCLUDE_FILES, MAX_LINE_BYTES as MAX_SSH_CONFIG_LINE_BYTES,
};

mod ssh_directory;
pub use ssh_directory::{
    list_remote_directory, user_known_hosts, user_known_hosts_at, SshDirectoryConfig,
    LISTING_LIMIT as REMOTE_DIRECTORY_LISTING_LIMIT,
};

mod ssh_host_specs;
pub use ssh_host_specs::{
    probe_host_specs, SshHostSpecsConfig, PROBE_LIMIT as REMOTE_HOST_SPECS_PROBE_LIMIT,
};
