#![cfg(unix)]

mod host_credentials;
pub use host_credentials::HostSshAgent;

mod client;
mod connection;
mod host_paths;
mod server;

pub use client::{RemoteClient, shutdown_driver};
pub use connection::{AuthSecret, Cancellation, TransportLimits};
pub use host_paths::HostPaths;
pub use server::{ReadHandler, RemoteServer};

mod events;
pub use events::{
    CLONE_PROGRESS_QUEUE_EXHAUSTED, CLONE_PROGRESS_STREAM_CLOSED, ClientCloneProgress,
    ClientInvalidations, ClientWorkerOutput, CloneProgressReceiver, CloneProgressSink,
    InvalidationDiscontinuitySource, InvalidationReceiver, InvalidationSink,
    MAX_PENDING_WORKER_FRAMES, PendingInvalidation, TerminalReceipt, WORKER_OUTPUT_QUEUE_EXHAUSTED,
    WORKER_OUTPUT_STREAM_CLOSED, WorkerFrameReceiver, WorkerFrameSink, clone_progress_channel,
    invalidation_channel, worker_frame_channel,
};

mod ssh_tail;
pub use ssh_tail::{SshStderrTail, TAIL_TEXT_BYTES, loss_tail};

mod ssh_tunnel;
pub use ssh_tunnel::{SshTunnel, SshTunnelConfig, SshTunnelExit};

mod ssh_probe;
pub use ssh_probe::{DaemonProbeState, SshProbeConfig, SshProbeResult, probe_daemon};

mod daemon_artifact;
mod resource_bundle;
pub use daemon_artifact::{
    DAEMON_ARTIFACT_TARGETS, DaemonArtifactCatalog, RejectedDaemonArtifact, VerifiedDaemonArtifact,
    daemon_artifact_unavailability, load_daemon_artifact_catalog,
    load_daemon_artifact_catalog_for_targets, select_daemon_artifact,
    verify_daemon_artifact_bundle,
};
pub use resource_bundle::VerifiedResourceBundle;
#[cfg(feature = "test-support")]
pub use resource_bundle::{clear_resource_bundle_test_pin, register_resource_bundle_test_pin};

mod ssh_launcher;
pub use ssh_launcher::{
    APPARMOR_EXEC_MISSING_EXIT, APPARMOR_EXEC_MISSING_MARKER, APPARMOR_PROFILE_LABEL,
    APPARMOR_REFUSAL_EXIT, APPARMOR_REFUSAL_MARKER, APPARMOR_REQUIRED_ENV, DAEMON_READY_LINE,
    DAEMON_READY_NONCE_ENV, DAEMON_READY_NONCE_HEX_BYTES, OWNED_DATA_BUSY_EXIT,
    OWNED_DATA_BUSY_MARKER, SshDaemonLauncher, SshLauncherConfig, SshLauncherExit,
    SshLauncherOutput, daemon_ready_line,
};

mod ssh_staging;
pub use ssh_staging::{
    ResourceStagedObserver, STAGING_UPLOAD_CONCURRENCY, SshHostCapabilities, SshStagingConfig,
    StagedDaemon, StagedFiles, append_error, decode_host_capabilities, decode_stage,
    deliver_staged, discover_ssh_host, discover_ssh_host_for_consent, stage_daemon,
    stage_remote_resources,
};

mod ssh_bootstrap;
pub use ssh_bootstrap::{
    OwnedRemoteDaemon, cancel_prepared_runtime, deliver_owned, prepare_and_launch,
    prepare_and_launch_with_resources,
};

mod remote_consent;
pub use remote_consent::{
    DaemonDeploymentConsent, DeploymentConsentToken, daemon_deployment_consent_request,
};

mod ssh_connect;
mod ssh_connect_trace;
pub use ssh_connect::{
    ConnectedDeployment, OwnedRemoteConnection, RemoteConnectionParts, SshConnectConfig,
    bounded_shutdown_retry, connect_owned_remote, connect_owned_remote_with_resources,
};

mod ssh_capture;
mod ssh_invocation;
#[cfg(feature = "test-support")]
pub use ssh_invocation::{SshInvocationError as TestSshInvocationError, validate_identity};
mod ssh_spawn;

mod ssh_destination;
pub use ssh_destination::resolve_ssh_deployment_target;

mod ssh_config;
pub use ssh_config::{
    MAX_FILE_BYTES as MAX_SSH_CONFIG_FILE_BYTES, MAX_INCLUDE_DEPTH as MAX_SSH_CONFIG_INCLUDE_DEPTH,
    MAX_INCLUDE_FILES as MAX_SSH_CONFIG_INCLUDE_FILES, MAX_LINE_BYTES as MAX_SSH_CONFIG_LINE_BYTES,
    list_ssh_config_hosts, list_ssh_config_hosts_at,
};

mod ssh_directory;
pub use ssh_directory::{
    LISTING_LIMIT as REMOTE_DIRECTORY_LISTING_LIMIT, SshDirectoryConfig, list_remote_directory,
    user_known_hosts, user_known_hosts_at,
};

mod ssh_host_specs;
pub use ssh_host_specs::{
    PROBE_LIMIT as REMOTE_HOST_SPECS_PROBE_LIMIT, SshHostSpecsConfig, probe_host_specs,
};
