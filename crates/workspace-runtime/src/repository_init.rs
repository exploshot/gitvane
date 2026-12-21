use git_engine::INIT_OPERATION;
pub use git_engine::{InitRepositoryOptions, RepositoryObjectFormat};
use shared_errors::Result;
use std::path::PathBuf;

pub async fn init_repository(path: PathBuf, options: InitRepositoryOptions) -> Result<PathBuf> {
    crate::blocking::run_blocking(INIT_OPERATION, move || {
        git_engine::init_repository(&path, &options)
    })
    .await
}
