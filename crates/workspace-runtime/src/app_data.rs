pub use crate::data_dir::{APP_IDENTIFIER, DATA_DIR_ENV_VAR};
use shared_errors::Error;
use std::path::{Path, PathBuf};

pub fn app_data_dir() -> Result<PathBuf, Error> {
    crate::data_dir::app_data_dir()
}

pub fn run_data_directory(
    owned: bool,
    owned_directory: impl FnOnce() -> Result<PathBuf, Error>,
) -> Result<PathBuf, Error> {
    if owned { owned_directory() } else { app_data_dir() }
}

#[derive(Clone, Debug)]
pub enum DataDirectory {
    Available(PathBuf),
    Unavailable(Error),
}

impl DataDirectory {
    pub fn path(&self) -> Result<&Path, Error> {
        match self {
            Self::Available(path) => Ok(path),
            Self::Unavailable(error) => Err(error.clone()),
        }
    }
}

impl From<PathBuf> for DataDirectory {
    fn from(path: PathBuf) -> Self {
        Self::Available(path)
    }
}

impl From<Result<PathBuf, Error>> for DataDirectory {
    fn from(resolved: Result<PathBuf, Error>) -> Self {
        match resolved {
            Ok(path) => Self::Available(path),
            Err(error) => Self::Unavailable(error),
        }
    }
}
