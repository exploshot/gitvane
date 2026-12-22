use agents::microvm::session::MicroVmRunner;
use agents::{AgentRunner, RunLifecycle};
use shared_errors::MicroVmRefusal;
use shared_types::agent_runtime::IsolationClass;
use std::sync::Arc;
use store::SqlStore;

#[derive(Clone)]
pub(crate) struct IsolationBackend {
    pub(crate) runner: Arc<dyn AgentRunner>,
    pub(crate) lifecycle: Arc<RunLifecycle>,
    pub(crate) runner_configured: bool,
    pub(crate) micro_vm_runner_attached: bool,
    pub(crate) micro_vm_refusal: Option<MicroVmRefusal>,
    pub(crate) manifest_digest: Option<String>,
}

impl IsolationBackend {
    pub(crate) fn new(
        store: &Arc<SqlStore>,
        runner: Arc<dyn AgentRunner>,
        runner_configured: bool,
    ) -> Self {
        Self {
            lifecycle: Arc::new(RunLifecycle::new(Arc::clone(store), Arc::clone(&runner))),
            runner,
            runner_configured,
            micro_vm_runner_attached: false,
            micro_vm_refusal: None,
            manifest_digest: None,
        }
    }

    pub(crate) fn replace_runner(
        &mut self,
        store: &Arc<SqlStore>,
        runner: Arc<dyn AgentRunner>,
        runner_configured: bool,
    ) {
        self.lifecycle = Arc::new(RunLifecycle::new(Arc::clone(store), Arc::clone(&runner)));
        self.runner = runner;
        self.runner_configured = runner_configured;
        self.micro_vm_runner_attached = false;
        self.manifest_digest = None;
    }

    pub(crate) fn attach_micro_vm(&mut self, store: &Arc<SqlStore>, runner: Arc<MicroVmRunner>) {
        let digest = runner.manifest_digest().to_owned();
        let runner: Arc<dyn AgentRunner> = runner;
        self.manifest_digest = Some(digest);
        self.lifecycle = Arc::new(RunLifecycle::new(Arc::clone(store), Arc::clone(&runner)));
        self.runner = runner;
        self.runner_configured = true;
        self.micro_vm_runner_attached = true;
        self.micro_vm_refusal = None;
    }

    pub(crate) fn runner_for(&self, isolation: IsolationClass) -> Option<Arc<dyn AgentRunner>> {
        if self.runner_configured && self.runner.supports_isolation(isolation) {
            return Some(Arc::clone(&self.runner));
        }
        None
    }

    pub(crate) fn lifecycle_for(&self, isolation: IsolationClass) -> Option<Arc<RunLifecycle>> {
        if self.runner_configured && self.runner.supports_isolation(isolation) {
            return Some(Arc::clone(&self.lifecycle));
        }
        None
    }
}

pub enum MicroVmDetection {
    Available(Arc<MicroVmRunner>),
    Refused(MicroVmRefusal),
    Unchanged,
}

pub type MicroVmRedetector = dyn Fn(Option<&str>) -> MicroVmDetection + Send + Sync;
