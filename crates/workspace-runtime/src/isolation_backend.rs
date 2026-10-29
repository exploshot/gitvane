use agents::microvm::session::MicroVmRunner;
use agents::{AgentRunner, RunLifecycle};
use shared_errors::MicroVmRefusal;
use std::sync::Arc;
use store::SqlStore;

#[derive(Clone)]
pub(crate) struct IsolationBackend {
    pub(crate) runner: Arc<dyn AgentRunner>,
    pub(crate) lifecycle: Arc<RunLifecycle>,
    pub(crate) runner_configured: bool,
    pub(crate) micro_vm_runner_attached: bool,
    pub(crate) micro_vm_refusal: Option<MicroVmRefusal>,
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
    }

    pub(crate) fn attach_micro_vm(&mut self, store: &Arc<SqlStore>, runner: Arc<MicroVmRunner>) {
        self.replace_runner(store, runner, true);
        self.micro_vm_runner_attached = true;
        self.micro_vm_refusal = None;
    }
}

pub enum MicroVmDetection {
    Available(Arc<MicroVmRunner>),
    Refused(MicroVmRefusal),
}

pub type MicroVmRedetector = dyn Fn() -> MicroVmDetection + Send + Sync;
