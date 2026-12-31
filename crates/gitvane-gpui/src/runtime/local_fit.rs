use std::path::PathBuf;

use gitvane_core::review_analysis::{LocalAnalysis, local_fit};
use shared_types::LocalChange;
use workspace_runtime::blocking::run_blocking;

use super::{RepositoryRuntime, RuntimeFuture, run_on};

const LOCAL_FIT_OPERATION: &str = "local_fit";

impl RepositoryRuntime {
    pub fn local_fit(&self, path: PathBuf, change: LocalChange) -> RuntimeFuture<LocalAnalysis> {
        run_on(&self.handle, async move {
            run_blocking(LOCAL_FIT_OPERATION, move || local_fit(&path.to_string_lossy(), change))
                .await
        })
    }
}
