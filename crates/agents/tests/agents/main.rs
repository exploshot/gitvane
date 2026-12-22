mod account_pool;
#[path = "backend.rs"]
mod backend;
#[path = "guest_mcp.rs"]
mod guest_mcp;
#[cfg(target_os = "macos")]
mod identity;
#[cfg(target_os = "linux")]
mod linux_backend;
#[cfg(target_os = "linux")]
mod linux_identity;
#[path = "../../../../tools/benchmarks/microvm/live_guest.rs"]
mod live_guest;
#[cfg(target_os = "linux")]
#[path = "live_linux.rs"]
mod live_linux;
#[path = "measurement.rs"]
mod measurement;
#[path = "../../../../tools/benchmarks/microvm/harness.rs"]
mod measurement_harness;
mod model_lanes;
mod os_sandbox;
#[path = "overlay.rs"]
mod overlay;
mod preview_poll;
mod preview_svelte;
#[path = "protocol.rs"]
mod protocol;
#[path = "session.rs"]
mod session;
#[path = "share.rs"]
mod share;
#[path = "task_protocol.rs"]
mod task_protocol;
mod vendor_auth_probe;
