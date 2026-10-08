use shared_errors::Error;
use std::path::PathBuf;

pub const DATA_DIR_ENV_VAR: &str = "GITVANE_DATA_DIR";
pub const APP_IDENTIFIER: &str = "dev.gitvane.app";

const HOME_ENV_VAR: &str = "HOME";
#[cfg(target_os = "macos")]
const MACOS_DATA_SUBDIRECTORY: [&str; 2] = ["Library", "Application Support"];
#[cfg(target_os = "linux")]
const XDG_DATA_HOME_ENV_VAR: &str = "XDG_DATA_HOME";
#[cfg(target_os = "linux")]
const LINUX_DATA_SUBDIRECTORY: [&str; 2] = [".local", "share"];

const EMPTY_DATA_DIR_ENV_VALUE: &str = "GITVANE_DATA_DIR must not be empty";
const NON_UNICODE_DATA_DIR_ENV_VALUE: &str = "GITVANE_DATA_DIR must be valid UTF-8";
const MISSING_HOME_DIRECTORY: &str = "HOME environment variable is not set or empty";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const UNSUPPORTED_PLATFORM: &str = "no app data directory is defined for this platform";

pub fn app_data_dir() -> Result<PathBuf, Error> {
    match std::env::var(DATA_DIR_ENV_VAR) {
        Ok(value) if value.is_empty() => {
            Err(Error::Validation { reason: EMPTY_DATA_DIR_ENV_VALUE.to_owned() })
        }
        Ok(value) => Ok(PathBuf::from(value)),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: NON_UNICODE_DATA_DIR_ENV_VALUE.to_owned() })
        }
        Err(std::env::VarError::NotPresent) => platform_default_data_dir(),
    }
}

pub fn run_data_directory(
    owned: bool,
    owned_directory: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<PathBuf, Error> {
    if owned { owned_directory() } else { app_data_dir() }
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn home_directory() -> Result<PathBuf, Error> {
    non_empty_env_path(HOME_ENV_VAR)
        .ok_or_else(|| Error::Validation { reason: MISSING_HOME_DIRECTORY.to_owned() })
}

fn joined(base: PathBuf, segments: [&str; 2]) -> PathBuf {
    segments.iter().fold(base, |path, segment| path.join(segment)).join(APP_IDENTIFIER)
}

#[cfg(target_os = "macos")]
fn platform_default_data_dir() -> Result<PathBuf, Error> {
    Ok(joined(home_directory()?, MACOS_DATA_SUBDIRECTORY))
}

#[cfg(target_os = "linux")]
fn platform_default_data_dir() -> Result<PathBuf, Error> {
    match non_empty_env_path(XDG_DATA_HOME_ENV_VAR).filter(|path| path.is_absolute()) {
        Some(xdg_data_home) => Ok(xdg_data_home.join(APP_IDENTIFIER)),
        None => Ok(joined(home_directory()?, LINUX_DATA_SUBDIRECTORY)),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_default_data_dir() -> Result<PathBuf, Error> {
    Err(Error::Validation { reason: UNSUPPORTED_PLATFORM.to_owned() })
}
