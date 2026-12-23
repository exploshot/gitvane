use agents::{
    AgentRunFuture, AgentRunner, RunContext, RunHandle, RunnerLiveness, RunnerStopReport,
};
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{AgentRunId, IsolationClass};

pub struct LostRunner;

fn lost<T: Send + 'static>(run_id: AgentRunId) -> AgentRunFuture<T> {
    Box::pin(async move {
        Err(Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } })
    })
}

impl AgentRunner for LostRunner {
    git_fixtures::recover_nothing!();
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }
    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        lost(context.run_id)
    }
    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        lost(handle.run_id())
    }
    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        lost(handle.run_id())
    }
}
