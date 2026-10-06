use agents::RepositoryLeaseFence;
use git_engine::GitEnvironmentPolicy;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, ToolCallInput, ToolCallOutput, ToolDecision,
};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use workspace_runtime::agent_tooling::{RunTooling, ToolingSource};
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read,
};
use workspace_runtime::repository_scope::RepositoryScope;

pub const MAX_TOOL_DEADLINE: Duration = Duration::from_secs(30);

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn tool_name(input: &ToolCallInput) -> GitVaneTool {
    match input {
        ToolCallInput::RepositoryStatus(_) => GitVaneTool::RepositoryStatus,
        ToolCallInput::CommitDiff(_) => GitVaneTool::CommitDiff,
        ToolCallInput::ReviewSuggestionDraft(_) => GitVaneTool::ReviewSuggestionDraft,
        ToolCallInput::CommitProposal(_) => GitVaneTool::CommitProposal,
        ToolCallInput::ConflictProposal(_) => GitVaneTool::ConflictProposal,
    }
}

fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| rejected(AgentToolingRejection::StaleGrant))
}

#[derive(Clone)]
pub struct ReadCheckpoint {
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl ReadCheckpoint {
    pub fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(rejected(AgentToolingRejection::Cancelled));
        }
        if Instant::now() >= self.deadline {
            return Err(rejected(AgentToolingRejection::TimedOut));
        }
        Ok(())
    }
}

pub trait ToolReadSource: Send + Sync {
    fn authorize_run(&self, grant: &RunToolGrant) -> impl Future<Output = Result<bool>> + Send {
        let _ = grant;
        async { Ok(false) }
    }

    fn authorize(
        &self,
        grant: &RunToolGrant,
        tool: GitVaneTool,
    ) -> impl Future<Output = Result<ToolDecision>> + Send;

    fn read(
        &self,
        grant: &RunToolGrant,
        operation: ReadOperation,
        checkpoint: ReadCheckpoint,
    ) -> impl Future<Output = Result<ReadResult>> + Send;
}

pub struct WorkspaceToolReadSource<S> {
    tooling: Arc<RunTooling<S>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
}

impl<S: ToolingSource> WorkspaceToolReadSource<S> {
    pub fn new(
        tooling: Arc<RunTooling<S>>,
        scope: Arc<RepositoryScope>,
        scheduler: Arc<GitScheduler>,
    ) -> Self {
        Self { tooling, scope, scheduler }
    }
}

impl<S: ToolingSource> ToolReadSource for WorkspaceToolReadSource<S> {
    async fn authorize_run(&self, grant: &RunToolGrant) -> Result<bool> {
        self.tooling.authorize_run_grant(grant, now_ms()?).await
    }

    async fn authorize(&self, grant: &RunToolGrant, tool: GitVaneTool) -> Result<ToolDecision> {
        let context = self.tooling.context(grant.run_id()).await?;
        self.tooling
            .authorize_tool_name(grant, context.fence, &context.effective, tool, now_ms()?)
            .await
    }

    async fn read(
        &self,
        grant: &RunToolGrant,
        operation: ReadOperation,
        checkpoint: ReadCheckpoint,
    ) -> Result<ReadResult> {
        checkpoint.check()?;
        let context = self.tooling.context(grant.run_id()).await?;
        let fence = RepositoryLeaseFence::new(grant.fence())
            .map_err(|_| rejected(AgentToolingRejection::StaleGrant))?;
        if context.run_id != grant.run_id() || context.fence != fence {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        let admission = Arc::new(self.scope.admit(&context.worktree_path)?);
        if admission.canonical() != context.worktree_path.as_path() {
            return Err(rejected(AgentToolingRejection::PathRejected));
        }
        self.scope.validate_repository_admission(&admission)?;
        let authority =
            ReadAuthority::new(Arc::clone(&self.scope), admission, HistoryOwner::in_process());
        execute_admitted_read(
            authority,
            &self.scheduler,
            ReadServices::default(),
            operation,
            None,
            GitEnvironmentPolicy::ScrubInherited,
            move || checkpoint.check(),
        )
        .await
    }
}

pub struct ToolBroker<S> {
    source: S,
    deadline: Duration,
    cancelled: Arc<AtomicBool>,
    cancel_sender: watch::Sender<bool>,
}

impl<S: ToolReadSource> ToolBroker<S> {
    pub fn new(source: S, deadline: Duration) -> Result<Self> {
        if deadline.is_zero() || deadline > MAX_TOOL_DEADLINE {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        let (cancel_sender, _) = watch::channel(false);
        Ok(Self { source, deadline, cancelled: Arc::new(AtomicBool::new(false)), cancel_sender })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.cancel_sender.send_replace(true);
    }

    pub async fn authorize_bus(&self, grant: &RunToolGrant) -> Result<bool> {
        self.source.authorize_run(grant).await
    }

    pub fn cancellation(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut receiver = self.cancel_sender.subscribe();
        async move {
            loop {
                let is_cancelled = *receiver.borrow_and_update();
                if is_cancelled || receiver.changed().await.is_err() {
                    break;
                }
            }
        }
    }
}

pub async fn dispatch_tool_call<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    input: ToolCallInput,
) -> Result<ToolCallOutput> {
    let deadline = Instant::now()
        .checked_add(broker.deadline)
        .ok_or_else(|| rejected(AgentToolingRejection::LimitExceeded))?;
    let checkpoint = ReadCheckpoint { deadline, cancelled: Arc::clone(&broker.cancelled) };
    let cancellation = broker.cancellation();
    checkpoint.check()?;
    if now_ms()? >= grant.expires_at_ms() {
        return Err(rejected(AgentToolingRejection::StaleGrant));
    }
    let tool = tool_name(&input);
    if !grant.approved_tools().contains(&tool) {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    let operation = async {
        let decision = broker.source.authorize(grant, tool).await?;
        checkpoint.check()?;
        if decision != ToolDecision::Allowed {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let output = crate::tools::execute_tool(&broker.source, grant, input, checkpoint).await?;
        if now_ms()? >= grant.expires_at_ms() {
            return Err(rejected(AgentToolingRejection::StaleGrant));
        }
        if broker.source.authorize(grant, tool).await? != ToolDecision::Allowed {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        Ok(output)
    };
    tokio::select! {
        biased;
        _ = cancellation => Err(rejected(AgentToolingRejection::Cancelled)),
        result = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), operation) => {
            result.map_err(|_| rejected(AgentToolingRejection::TimedOut))?
        }
    }
}
