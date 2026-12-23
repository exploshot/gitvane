use agents::{LeaseResult, PublicationPermit, RepositoryLeaseGrant, RepositoryLeasePermit};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use store::AgentRunRecord;

pub struct TestPublication;

impl PublicationPermit for TestPublication {
    fn checkpoint(&self) -> LeaseResult<()> {
        Ok(())
    }
    fn release(self) -> LeaseResult<()> {
        Ok(())
    }
}

pub struct TestPermit(pub RepositoryLeaseGrant);

impl RepositoryLeasePermit for TestPermit {
    type Publication<'permit>
        = TestPublication
    where
        Self: 'permit;
    fn grant(&self) -> &RepositoryLeaseGrant {
        &self.0
    }
    fn enter_publication(&self) -> LeaseResult<Self::Publication<'_>> {
        Ok(TestPublication)
    }
    fn release(self) -> LeaseResult<()> {
        Ok(())
    }
}

pub fn queued_record(
    run_id: AgentRunId,
    group: &str,
    repository: &str,
    task: &str,
    now: i64,
) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(group.to_owned()).expect("group"),
            repository_id: repository.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: task.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}
