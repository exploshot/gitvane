#[path = "../client_shutdown.rs"]
mod client_shutdown;
#[path = "../clone_progress.rs"]
mod clone_progress;
#[path = "../support/discovery.rs"]
mod discovery;
#[path = "../host_credentials.rs"]
mod host_credentials;
#[path = "../lease_transport.rs"]
mod lease_transport;
#[path = "../remote_consent_gate.rs"]
mod remote_consent_gate;
#[path = "../remote_host_specs_protocol.rs"]
mod remote_host_specs_protocol;
#[path = "../repository_transport.rs"]
mod repository_transport;
#[path = "../ssh_capture.rs"]
mod ssh_capture;
#[cfg(unix)]
#[path = "../../src/ssh_capture.rs"]
mod ssh_capture_source;
#[path = "../ssh_config.rs"]
mod ssh_config;
#[path = "../ssh_host_specs.rs"]
mod ssh_host_specs;
#[path = "../ssh_invocation.rs"]
mod ssh_invocation;
#[path = "../ssh_staging.rs"]
mod ssh_staging;
#[path = "../ssh_tunnel_owned.rs"]
mod ssh_tunnel_owned;
#[path = "../transport.rs"]
mod transport;
#[path = "../worker_transport.rs"]
mod worker_transport;
