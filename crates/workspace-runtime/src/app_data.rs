pub use crate::data_dir::{APP_IDENTIFIER, DATA_DIR_ENV_VAR};
use shared_errors::Error;
use std::path::PathBuf;

pub fn app_data_dir() -> Result<PathBuf, Error> {
    crate::data_dir::app_data_dir()
}

pub fn run_data_directory(
    owned: bool,
    owned_directory: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<PathBuf, Error> {
    if owned { owned_directory() } else { app_data_dir() }
}
