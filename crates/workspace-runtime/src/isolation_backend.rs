use agents::microvm::session::MicroVmRunner;
use agents::{AgentRunner, HostRunner, PersistedHostProcessIdentity, RunLifecycle};
use shared_errors::MicroVmRefusal;
use shared_types::agent_runtime::IsolationClass;
use shared_types::durable::MAX_AGENT_OUTPUT_BYTES;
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
    pub(crate) host_runner: Arc<HostRunner>,
    pub(crate) host_lifecycle: Arc<RunLifecycle>,
}

fn host_output_limit() -> shared_errors::Result<u64> {
    Ok(MAX_AGENT_OUTPUT_BYTES)
}

fn host_identity_lookup(store: &Arc<SqlStore>) -> agents::HostIdentityLookup {
    let store = Arc::clone(store);
    Arc::new(move |run_id| {
        let Some(identity) = store::get_agent_run_process_identity(store.as_ref(), run_id)? else {
            return Ok(None);
        };
        Ok(Some(PersistedHostProcessIdentity {
            attempt: identity.attempt,
            fence: identity.fence,
            identity_json: identity.identity_json,
        }))
    })
}

fn host_identity_recorder(store: &Arc<SqlStore>) -> agents::HostIdentityRecorder {
    let store = Arc::clone(store);
    Arc::new(move |run_id, identity| {
        store::put_agent_run_process_identity(
            store.as_ref(),
            run_id,
            identity.attempt,
            identity.fence,
            identity.identity_json,
        )
    })
}

impl IsolationBackend {
    pub(crate) fn new(
        store: &Arc<SqlStore>,
        runner: Arc<dyn AgentRunner>,
        runner_configured: bool,
    ) -> Self {
        let host_runner = Arc::new(HostRunner::new(
            Arc::new(host_output_limit),
            host_identity_lookup(store),
            host_identity_recorder(store),
        ));
        let host_runner_dyn: Arc<dyn AgentRunner> = host_runner.clone();
        let host_lifecycle = Arc::new(RunLifecycle::new(Arc::clone(store), host_runner_dyn));
        Self {
            lifecycle: Arc::new(RunLifecycle::new(Arc::clone(store), Arc::clone(&runner))),
            runner,
            runner_configured,
            micro_vm_runner_attached: false,
            micro_vm_refusal: None,
            manifest_digest: None,
            host_runner,
            host_lifecycle,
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
        match isolation {
            IsolationClass::Host => Some(Arc::clone(&self.host_runner) as Arc<dyn AgentRunner>),
            IsolationClass::MicroVm => self.supports(isolation).then(|| Arc::clone(&self.runner)),
        }
    }

    pub(crate) fn lifecycle_for(&self, isolation: IsolationClass) -> Option<Arc<RunLifecycle>> {
        match isolation {
            IsolationClass::Host => Some(Arc::clone(&self.host_lifecycle)),
            IsolationClass::MicroVm => {
                self.supports(isolation).then(|| Arc::clone(&self.lifecycle))
            }
        }
    }

    fn supports(&self, isolation: IsolationClass) -> bool {
        self.runner_configured && self.runner.supports_isolation(isolation)
    }
}

pub enum MicroVmDetection {
    Available(Arc<MicroVmRunner>),
    Refused(MicroVmRefusal),
    Unchanged,
}

pub type MicroVmRedetector = dyn Fn(Option<&str>) -> MicroVmDetection + Send + Sync;
