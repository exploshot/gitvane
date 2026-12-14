use agents::RepositoryLeaseFence;
use git_engine::GitEnvironmentPolicy;
use shared_errors::{AgentToolingRejection, Error, Result, TeamDocumentRejection};
use shared_types::agent_tooling::TeamDocumentEdgeEdit;
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, TeamDocumentEdgeRequest, ToolCallInput, ToolCallOutput, ToolDecision,
};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use store::SqlStore;
use team_docs::KeyVault;
use tokio::sync::watch;
use workspace_runtime::agent_tooling::{RunTooling, ToolingSource};
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read,
};
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::team_identity::{EdgeEdit, EdgeEditRequest, edit_existing_document_edge};

pub const MAX_TOOL_DEADLINE: Duration = Duration::from_secs(30);
const AGENT_ATTRIBUTION_PREFIX: &str = "run:";
const MAX_TEAM_EDGE_EDITS_PER_RUN: usize = 64;

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn now_ms() -> Result<i64> {
    workspace_runtime::unix_millis::now().map_err(|_| rejected(AgentToolingRejection::StaleGrant))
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

    fn edit_team_edge(
        &self,
        _grant: &RunToolGrant,
        _request: &TeamDocumentEdgeRequest,
    ) -> impl Future<Output = Result<String>> + Send {
        async { Err(rejected(AgentToolingRejection::Denied)) }
    }
}

pub struct WorkspaceToolReadSource<S> {
    tooling: Arc<RunTooling<S>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    team_edges: Option<TeamEdgeEditor>,
}

struct TeamEdgeEditor {
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    edits: AtomicUsize,
}

impl<S: ToolingSource> WorkspaceToolReadSource<S> {
    pub fn new(
        tooling: Arc<RunTooling<S>>,
        scope: Arc<RepositoryScope>,
        scheduler: Arc<GitScheduler>,
    ) -> Self {
        Self { tooling, scope, scheduler, team_edges: None }
    }

    pub fn with_team_store(
        mut self,
        store: Arc<SqlStore>,
        vault: Arc<dyn KeyVault + Send + Sync>,
    ) -> Self {
        self.team_edges = Some(TeamEdgeEditor { store, vault, edits: AtomicUsize::new(0) });
        self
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

    async fn edit_team_edge(
        &self,
        grant: &RunToolGrant,
        request: &TeamDocumentEdgeRequest,
    ) -> Result<String> {
        let editor =
            self.team_edges.as_ref().ok_or_else(|| rejected(AgentToolingRejection::Denied))?;
        if editor.edits.fetch_add(1, Ordering::AcqRel) >= MAX_TEAM_EDGE_EDITS_PER_RUN {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        let edit = match request.edit {
            TeamDocumentEdgeEdit::Link => EdgeEdit::Link,
            TeamDocumentEdgeEdit::Unlink => EdgeEdit::Unlink,
        };
        let repository = self.tooling.context(grant.run_id()).await?.repository_identity;
        let store = Arc::clone(&editor.store);
        let vault = Arc::clone(&editor.vault);
        let request = request.clone();
        let agent = format!("{AGENT_ATTRIBUTION_PREFIX}{}", grant.run_id().to_hex());
        let change = tokio::task::spawn_blocking(move || {
            edit_existing_document_edge(
                &store,
                vault.as_ref(),
                EdgeEditRequest {
                    repository: &repository,
                    document: request.document.as_str(),
                    from: request.from.as_str(),
                    to: request.to.as_str(),
                    agent: Some(agent),
                    edit,
                },
            )
        })
        .await
        .map_err(|_| Error::TeamDocument { reason: TeamDocumentRejection::BlockingTaskFailed })??;
        Ok(change.id)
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

async fn confirm_still_authorized<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    tool: GitVaneTool,
    checkpoint: &ReadCheckpoint,
) -> Result<()> {
    if now_ms()? >= grant.expires_at_ms() {
        return Err(rejected(AgentToolingRejection::StaleGrant));
    }
    if broker.source.authorize(grant, tool).await? != ToolDecision::Allowed {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    checkpoint.check()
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
    let tool = input.tool();
    if !grant.approved_tools().contains(&tool) {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    let operation = async {
        let decision = broker.source.authorize(grant, tool).await?;
        checkpoint.check()?;
        if decision != ToolDecision::Allowed {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let persists = tool == GitVaneTool::TeamDocumentEdge;
        if persists {
            confirm_still_authorized(broker, grant, tool, &checkpoint).await?;
        }
        let output =
            crate::tools::execute_tool(&broker.source, grant, input, checkpoint.clone()).await?;
        if !persists {
            confirm_still_authorized(broker, grant, tool, &checkpoint).await?;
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
