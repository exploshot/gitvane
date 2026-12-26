use crate::server::CODE_NOTE_TOOL;
use agents::RepositoryLeaseFence;
use git_engine::GitEnvironmentPolicy;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, ToolCallInput, ToolCallOutput, ToolDecision, ToolDecisionSource,
};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{SqlStore, list_tool_calls};
use tokio::sync::watch;
use workspace_runtime::agent_author::ReviewRange;
use workspace_runtime::agent_notes::{
    AgentNoteRequest, AgentNoteWriter, MAX_AGENT_RUN_NOTE_WRITES, agent_mark, agent_notes_allowed,
};
use workspace_runtime::agent_tooling::{RunTooling, ToolingSource};
use workspace_runtime::automatic_review::is_automatic_review;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::code_notes::{AuthoredCodeNote, CodeNotes, KeyVault};
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read,
};
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::waiting_tool_calls::ToolCallPermit;

pub const MAX_TOOL_DEADLINE: Duration = Duration::from_secs(30);
const CODE_NOTES_OPERATION: &str = "tool_code_notes";
const NOTE_WRITE_OPERATION: &str = "tool_code_note_write";

type NoteDocuments = Arc<Mutex<HashMap<String, String>>>;
pub type NoteKeyVault = Arc<dyn KeyVault + Send + Sync>;

fn attached_notes(
    store: &SqlStore,
    vault: &dyn KeyVault,
    documents: &NoteDocuments,
    worktree: &str,
    path: &str,
) -> Result<Option<Vec<AuthoredCodeNote>>> {
    let notes = CodeNotes::new(store, worktree);
    let known = documents
        .lock()
        .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?
        .get(worktree)
        .cloned();
    let document = match known {
        Some(document) => document,
        None => {
            let Some(document) = notes.document()? else { return Ok(None) };
            documents
                .lock()
                .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?
                .insert(worktree.to_owned(), document.clone());
            document
        }
    };
    notes.attached(vault, &document, path).map(Some)
}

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

    fn repository_identity(
        &self,
        grant: &RunToolGrant,
    ) -> impl Future<Output = Result<String>> + Send;

    fn review_range(
        &self,
        grant: &RunToolGrant,
    ) -> impl Future<Output = Result<Option<ReviewRange>>> + Send;

    fn read(
        &self,
        grant: &RunToolGrant,
        operation: ReadOperation,
        checkpoint: ReadCheckpoint,
    ) -> impl Future<Output = Result<ReadResult>> + Send;

    fn code_notes(
        &self,
        grant: &RunToolGrant,
        path: &str,
    ) -> impl Future<Output = Result<Option<Vec<AuthoredCodeNote>>>> + Send {
        let _ = (grant, path);
        async { Ok(Some(Vec::new())) }
    }

    fn note_writing_allowed(
        &self,
        grant: &RunToolGrant,
    ) -> impl Future<Output = Result<bool>> + Send {
        let _ = grant;
        async { Ok(false) }
    }

    fn write_note(
        &self,
        grant: &RunToolGrant,
        request: AgentNoteRequest,
    ) -> impl Future<Output = Result<AuthoredCodeNote>> + Send {
        let _ = (grant, request);
        async { Err(rejected(AgentToolingRejection::Denied)) }
    }
}

struct NoteRun {
    store: Arc<SqlStore>,
    vault: NoteKeyVault,
    repository_identity: String,
    worktree: String,
    agent: String,
}

pub struct WorkspaceToolReadSource<S> {
    tooling: Arc<RunTooling<S>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    services: ReadServices,
    notes: Option<(Arc<SqlStore>, NoteKeyVault)>,
    note_documents: NoteDocuments,
}

impl<S: ToolingSource> WorkspaceToolReadSource<S> {
    pub fn new(
        tooling: Arc<RunTooling<S>>,
        scope: Arc<RepositoryScope>,
        scheduler: Arc<GitScheduler>,
        code_index: Arc<CodeIndexService>,
    ) -> Self {
        let services = ReadServices { code_index: Some(code_index), ..Default::default() };
        let note_documents = NoteDocuments::default();
        Self { tooling, scope, scheduler, services, notes: None, note_documents }
    }

    pub fn with_code_notes(mut self, store: Arc<SqlStore>, vault: NoteKeyVault) -> Self {
        self.notes = Some((store, vault));
        self
    }

    async fn worktree_of(&self, grant: &RunToolGrant) -> Result<(String, String)> {
        let context = self.tooling.context(grant.run_id()).await?;
        let admission = self.scope.admit(&context.worktree_path)?;
        let worktree = admission
            .canonical()
            .to_str()
            .ok_or_else(|| rejected(AgentToolingRejection::PathRejected))?
            .to_owned();
        Ok((worktree, context.repository_identity))
    }

    async fn note_run(&self, grant: &RunToolGrant) -> Result<Option<NoteRun>> {
        let Some((store, vault)) = &self.notes else { return Ok(None) };
        let record = store.get_agent_run(grant.run_id()).await?;
        if is_automatic_review(&record.task_ref)? {
            return Ok(None);
        }
        let (worktree, repository_identity) = self.worktree_of(grant).await?;
        if !agent_notes_allowed(store, &repository_identity)? {
            return Ok(None);
        }
        Ok(Some(NoteRun {
            store: Arc::clone(store),
            vault: Arc::clone(vault),
            repository_identity,
            worktree,
            agent: agent_mark(record.run.provider.as_deref(), grant.run_id()),
        }))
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

    async fn repository_identity(&self, grant: &RunToolGrant) -> Result<String> {
        Ok(self.tooling.context(grant.run_id()).await?.repository_identity)
    }

    async fn review_range(&self, grant: &RunToolGrant) -> Result<Option<ReviewRange>> {
        Ok(self.tooling.context(grant.run_id()).await?.review_range)
    }

    async fn code_notes(
        &self,
        grant: &RunToolGrant,
        path: &str,
    ) -> Result<Option<Vec<AuthoredCodeNote>>> {
        let Some((store, vault)) = &self.notes else {
            return Ok(Some(Vec::new()));
        };
        let (worktree, _) = self.worktree_of(grant).await?;
        let store = Arc::clone(store);
        let vault = Arc::clone(vault);
        let documents = Arc::clone(&self.note_documents);
        let path = path.to_owned();
        run_blocking(CODE_NOTES_OPERATION, move || {
            attached_notes(&store, vault.as_ref(), &documents, &worktree, &path)
        })
        .await
    }

    async fn note_writing_allowed(&self, grant: &RunToolGrant) -> Result<bool> {
        Ok(self.note_run(grant).await?.is_some())
    }

    async fn write_note(
        &self,
        grant: &RunToolGrant,
        request: AgentNoteRequest,
    ) -> Result<AuthoredCodeNote> {
        let run =
            self.note_run(grant).await?.ok_or_else(|| rejected(AgentToolingRejection::Denied))?;
        let attempts = list_tool_calls(&run.store, &grant.run_id())
            .await?
            .iter()
            .filter(|call| {
                call.tool() == CODE_NOTE_TOOL && call.decision() == ToolDecision::Attempted
            })
            .count();
        if attempts > MAX_AGENT_RUN_NOTE_WRITES {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        run_blocking(NOTE_WRITE_OPERATION, move || {
            let writer = AgentNoteWriter {
                store: &run.store,
                repository_identity: &run.repository_identity,
                worktree: &run.worktree,
                agent: &run.agent,
            };
            writer.write(run.vault.as_ref(), request)
        })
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
            self.services.clone(),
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

    pub async fn note_writing_allowed(&self, grant: &RunToolGrant) -> Result<bool> {
        Ok(!self.cancelled.load(Ordering::Acquire)
            && self.source.authorize_run(grant).await?
            && self.source.note_writing_allowed(grant).await?)
    }

    pub async fn write_note(
        &self,
        grant: &RunToolGrant,
        request: AgentNoteRequest,
    ) -> Result<AuthoredCodeNote> {
        if !self.note_writing_allowed(grant).await? {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        self.source.write_note(grant, request).await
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

#[derive(Clone, Copy)]
enum Approval {
    Granted,
    OnceByPermit,
}

impl Approval {
    fn accepts(self, decision: ToolDecision) -> bool {
        match self {
            Self::Granted => decision == ToolDecision::Allowed,
            Self::OnceByPermit => {
                decision == ToolDecision::Denied { source: ToolDecisionSource::UserApproval }
            }
        }
    }
}

async fn confirm_still_authorized<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    tool: GitVaneTool,
    approval: Approval,
    checkpoint: &ReadCheckpoint,
) -> Result<()> {
    if now_ms()? >= grant.expires_at_ms() {
        return Err(rejected(AgentToolingRejection::StaleGrant));
    }
    if !approval.accepts(broker.source.authorize(grant, tool).await?) {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    checkpoint.check()
}

pub async fn dispatch_tool_call<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    input: ToolCallInput,
) -> Result<ToolCallOutput> {
    if !grant.approved_tools().contains(&input.tool()) {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    dispatch_approved_call(broker, grant, input, Approval::Granted).await
}

pub async fn dispatch_permitted_call<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    input: ToolCallInput,
    permit: ToolCallPermit,
) -> Result<ToolCallOutput> {
    if !permit.covers(grant, &input)? {
        return Err(rejected(AgentToolingRejection::Denied));
    }
    dispatch_approved_call(broker, grant, input, Approval::OnceByPermit).await
}

async fn dispatch_approved_call<S: ToolReadSource>(
    broker: &ToolBroker<S>,
    grant: &RunToolGrant,
    input: ToolCallInput,
    approval: Approval,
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
    let operation = async {
        let decision = broker.source.authorize(grant, tool).await?;
        checkpoint.check()?;
        if !approval.accepts(decision) {
            return Err(rejected(AgentToolingRejection::Denied));
        }
        let output =
            crate::tools::execute_tool(&broker.source, grant, input, checkpoint.clone()).await?;
        confirm_still_authorized(broker, grant, tool, approval, &checkpoint).await?;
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
