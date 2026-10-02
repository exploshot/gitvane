#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "prepare_bootstrap_unix.rs"]
mod unix;

pub fn run() -> Result<(), shared_errors::DaemonBootstrapError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        unix::run()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(shared_errors::DaemonBootstrapError::ExecutableMismatch)
    }
}
