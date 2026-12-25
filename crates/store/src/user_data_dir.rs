use std::path::PathBuf;

use shared_errors::{Error, Result};

pub const APP_IDENTIFIER: &str = "dev.gitvane.app";

const HOME_ENV_VAR: &str = "HOME";
#[cfg(target_os = "macos")]
const MACOS_DATA_SUBDIRECTORY: [&str; 2] = ["Library", "Application Support"];
#[cfg(target_os = "linux")]
const XDG_DATA_HOME_ENV_VAR: &str = "XDG_DATA_HOME";
#[cfg(target_os = "linux")]
const LINUX_DATA_SUBDIRECTORY: [&str; 2] = [".local", "share"];

const MISSING_HOME_DIRECTORY: &str = "HOME environment variable is not set or empty";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const UNSUPPORTED_PLATFORM: &str = "no app data directory is defined for this platform";

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn home_directory() -> Result<PathBuf> {
    non_empty_env_path(HOME_ENV_VAR)
        .ok_or_else(|| Error::Validation { reason: MISSING_HOME_DIRECTORY.to_owned() })
}

fn joined(base: PathBuf, segments: [&str; 2]) -> PathBuf {
    segments.iter().fold(base, |path, segment| path.join(segment)).join(APP_IDENTIFIER)
}

#[cfg(target_os = "macos")]
pub fn user_data_dir() -> Result<PathBuf> {
    Ok(joined(home_directory()?, MACOS_DATA_SUBDIRECTORY))
}

#[cfg(target_os = "linux")]
pub fn user_data_dir() -> Result<PathBuf> {
    match non_empty_env_path(XDG_DATA_HOME_ENV_VAR).filter(|path| path.is_absolute()) {
        Some(xdg_data_home) => Ok(xdg_data_home.join(APP_IDENTIFIER)),
        None => Ok(joined(home_directory()?, LINUX_DATA_SUBDIRECTORY)),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn user_data_dir() -> Result<PathBuf> {
    Err(Error::Validation { reason: UNSUPPORTED_PLATFORM.to_owned() })
}
