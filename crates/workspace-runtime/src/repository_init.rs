use engine_git::INIT_OPERATION;
pub use engine_git::{InitRepositoryOptions, RepositoryObjectFormat};
use shared_errors::Result;
use std::path::PathBuf;

pub async fn init_repository(path: PathBuf, options: InitRepositoryOptions) -> Result<PathBuf> {
    crate::blocking::run_blocking(INIT_OPERATION, move || {
        engine_git::init_repository(&path, &options)
    })
    .await
}
