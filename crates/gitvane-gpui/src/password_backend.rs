use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::Result;
use store::SqlStore;
use tokio::runtime::Handle;
use workspace_runtime::blocking::run_blocking;

use crate::runtime::{RuntimeFuture, run_on};

const OPERATION: &str = "password_manager";

#[derive(Clone)]
pub struct PasswordBackend {
    handle: Handle,
    store: Arc<SqlStore>,
    directories: Arc<[PathBuf]>,
}

impl PasswordBackend {
    pub fn new(handle: Handle, store: Arc<SqlStore>, directories: Vec<PathBuf>) -> Self {
        Self { handle, store, directories: Arc::from(directories) }
    }

    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&[PathBuf], &SqlStore) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        let (store, directories) = (Arc::clone(&self.store), Arc::clone(&self.directories));
        run_on(&self.handle, run_blocking(OPERATION, move || work(&directories, &store)))
    }
}
