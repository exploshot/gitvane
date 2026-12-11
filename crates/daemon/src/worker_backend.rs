use agents::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
};
use shared_errors::{MicroVmSessionId, Result, WorkerError, WorkerResult};
use shared_types::microvm::TeardownReport;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

pub struct LazyWorkerBackend {
    config_directory: PathBuf,
    owned: bool,
    backend: OnceLock<Arc<dyn ContainedWorkerBackend>>,
}

impl LazyWorkerBackend {
    pub fn new(config_directory: PathBuf, owned: bool) -> Self {
        Self { config_directory, owned, backend: OnceLock::new() }
    }

    fn backend(&self) -> Result<&Arc<dyn ContainedWorkerBackend>> {
        if let Some(backend) = self.backend.get() {
            return Ok(backend);
        }
        #[cfg(feature = "test-support")]
        let configured = match super::test_worker_backend::load(&self.config_directory) {
            Some(result) => result?,
            None => super::worker_bundle(&self.config_directory, self.owned)?.worker_backend()?,
        };
        #[cfg(not(feature = "test-support"))]
        let configured =
            super::worker_bundle(&self.config_directory, self.owned)?.worker_backend()?;
        Ok(self.backend.get_or_init(|| configured))
    }
}

impl ContainedWorkerBackend for LazyWorkerBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        self.backend().map_err(WorkerError::Operation)?.preflight(task)
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        self.backend()?.session_id()
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async move { self.backend()?.start(id, launch).await })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move { self.backend()?.stop_start(id).await })
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<()> {
        self.backend()?.force_stop(id)
    }
}
