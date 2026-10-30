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
    os_sandbox: Option<(Arc<dyn AgentRunner>, Arc<RunLifecycle>)>,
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
            os_sandbox: None,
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
        self.os_sandbox = None;
    }

    pub(crate) fn attach_micro_vm(&mut self, store: &Arc<SqlStore>, runner: Arc<MicroVmRunner>) {
        let digest = runner.manifest_digest().to_owned();
        self.attach_runner(store, runner, Some(digest));
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn attach_micro_vm_runner_for_test(
        &mut self,
        store: &Arc<SqlStore>,
        runner: Arc<dyn AgentRunner>,
    ) {
        self.attach_runner(store, runner, None);
    }

    fn attach_runner(
        &mut self,
        store: &Arc<SqlStore>,
        runner: Arc<dyn AgentRunner>,
        manifest_digest: Option<String>,
    ) {
        if self.runner.isolation() == IsolationClass::OsSandbox {
            self.os_sandbox = Some((Arc::clone(&self.runner), Arc::clone(&self.lifecycle)));
        }
        self.manifest_digest = manifest_digest;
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
        self.os_sandbox.as_ref().and_then(|(runner, _)| {
            runner.supports_isolation(isolation).then(|| Arc::clone(runner))
        })
    }

    pub(crate) fn lifecycle_for(&self, isolation: IsolationClass) -> Option<Arc<RunLifecycle>> {
        if self.runner_configured && self.runner.supports_isolation(isolation) {
            return Some(Arc::clone(&self.lifecycle));
        }
        self.os_sandbox.as_ref().and_then(|(runner, lifecycle)| {
            runner.supports_isolation(isolation).then(|| Arc::clone(lifecycle))
        })
    }
}

pub enum MicroVmDetection {
    Available(Arc<MicroVmRunner>),
    Refused(MicroVmRefusal),
    Unchanged,
}

pub type MicroVmRedetector = dyn Fn(Option<&str>) -> MicroVmDetection + Send + Sync;
