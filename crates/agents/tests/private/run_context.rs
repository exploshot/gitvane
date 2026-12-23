#[path = "run_fence.rs"]
mod run_fence;
use agents::{
    GuestLaunchProfile, GuestRunLaunch, LeaseService, RepositoryLeaseFence, RunContext,
    SystemLeaseClock, WorkerProcessLimits, WorkerTiming, WorktreeAuthority,
};
use git_engine::AgentWorktreeIdentity;
use run_fence::AllowRunStartFence;
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
const WORKER_CAPACITY: usize = 1;
const OWNER: &str = "agent";
const TASK: &str = "task";

struct TestWorktreeAuthority {
    path: PathBuf,
    common: PathBuf,
}

impl WorktreeAuthority for TestWorktreeAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.common
    }

    fn validate(&self) -> agents::LeaseResult<()> {
        Ok(())
    }

    fn validate_directory(&self, directory: &File) -> agents::LeaseResult<()> {
        assert!(directory.metadata().expect("directory metadata").is_dir());
        Ok(())
    }
}

pub fn context(worktree: AgentWorktreeIdentity, common: PathBuf, program: &Path) -> RunContext {
    let directory = &worktree.canonical_path;
    let service =
        LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock)).expect("lease service");
    let worktree_handle = service
        .register_worktree(Arc::new(TestWorktreeAuthority {
            path: directory.to_path_buf(),
            common,
        }))
        .expect("worktree handle");
    let repository_path = directory.to_string_lossy().into_owned();
    let task = BoundedText::new(TASK.to_owned()).expect("task text");
    RunContext {
        run_id: AgentRunId::generate().expect("run id"),
        attempt: RunAttempt::new(0),
        worktree,
        required_isolation: IsolationClass::Host,
        lease_fence: RepositoryLeaseFence::new(1).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path,
        worktree_handle,
        account_lease: None,
        egress_account_id: None,
        owner: OWNER.to_owned(),
        task: TASK.to_owned(),
        input: AgentRunInput::new(task, Vec::new()).expect("run input"),
        timing: WorkerTiming {
            ttl: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(1),
        },
        launch: GuestRunLaunch {
            profile: GuestLaunchProfile {
                program: program.to_string_lossy().into_owned(),
                arguments: Vec::new(),
                environment_names: Vec::new(),
            },
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: Duration::from_secs(5),
                termination_grace: Duration::from_millis(200),
                drain_deadline: Duration::from_millis(500),
                output_updates: 4,
            },
        },
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
        host_relay: None,
    }
}
