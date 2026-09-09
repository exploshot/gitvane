#[cfg(target_os = "linux")]
#[path = "prepare_bootstrap_linux.rs"]
mod linux;

pub fn run() -> Result<(), shared_errors::DaemonBootstrapError> {
    #[cfg(target_os = "linux")]
    {
        linux::run()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(shared_errors::DaemonBootstrapError::ExecutableMismatch)
    }
}
