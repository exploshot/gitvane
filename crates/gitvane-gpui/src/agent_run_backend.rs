use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::machine_terminal::{machine_session, machine_size, watch_session};
use gitvane_core::agent_run_setup::{AgentTaskStart, agent_task_request};
use gitvane_core::antigravity;
use gitvane_core::model_providers::{
    AgentSetupGap, ModelProviderAccount, agent_settings_status, agent_setup_gaps,
    model_provider_profile_root, pool_observability, snapshot_with_probe,
};
use gitvane_core::notifications::WatchedRun;
use gitvane_core::run_host::{self, RunOwner, RunOwners};
use gitvane_core::waiting_tool_calls::{
    HostedToolCall, calls_waiting_elsewhere, calls_waiting_here, shown_call,
};
use gitvane_terminal::{GridSize, Session};
use shared_errors::{Error, Result, RunHostUnavailableReason};
use shared_types::account_registry::{AccountId, AccountRegistry, KeyAccountUse};
use shared_types::agent_bus::{BusDeliveryId, BusPageRequest, BusPrincipalId, MailboxMode};
use shared_types::agent_history::{AgentArtifactChunk, AgentRunDetail};
use shared_types::agent_run_changes::AgentRunChanges;
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::{AgentRunInput, AgentRunReplay, AgentWorktreeOwnershipSnapshot};
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, RunToolGrantPreview, SavedToolApproval, ToolApprovalScope,
    ToolCallAnswerer, WaitingToolCall,
};
use shared_types::flow::FlowExecution;
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::{RepositoryAgentRunStats, RepositoryAgentRunStatsOutcome};
use shared_types::review_target::ReviewTarget;
use shared_types::{
    AgentRun, AgentRunId, AgentWorktreeLease, BranchRef, ListLocalCheckDefinitionsRequest,
    LocalCheckDefinition, PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest,
    RepositoryAgentChoice,
};
use store::ProfileChangeFeed;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use workspace_runtime::agent_author::{AuthorPublishOutcome, RunBrief};
use workspace_runtime::agent_bus::{BUS_MAX_PAGE, BusService};
use workspace_runtime::agent_environment::{
    AgentEnvironmentStatus, AgentHostApprovalStatus, EnvironmentTarget, enabled_pool_concurrency,
    environment_host_approval, environment_status, environment_target, prune_environment,
    rebuild_environment,
};
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_accounts::{account_usable, tool_for_cli};
use workspace_runtime::agent_runs::{
    AGENT_ARTIFACT_CHUNK_BYTES, AgentRunOverview, RunOutputRead, RunServices,
};
use workspace_runtime::agent_stats::repository_agent_run_stats;
use workspace_runtime::agent_tooling::TakeBack;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::automatic_review::is_automatic_review;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::flow_service;
use workspace_runtime::local_checks;
use workspace_runtime::operational_settings::{app_settings, cli_for_role};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::vm_sign_ins::queued_sign_in_demand;

use crate::model::{
    AccountPreferenceQuestion, ExtraBusPages, ModelSignIn, RunAccount, RunBusSnapshot,
    RunToolingSnapshot, TaskSubmission, run_accounts, throughput_window_start_ms,
};
use crate::runtime::{RepositoryRuntime, RuntimeFuture, resolve_revision, run_on, run_read_on};

pub type RunOwnerSet = HashMap<PathBuf, Arc<RunOwner>>;

#[derive(Clone)]
pub struct AgentRunBackend {
    handle: Handle,
    store: Arc<store::SqlStore>,
    engine: Option<RepositoryRuntime>,
}

async fn listed_checks(
    store: &store::SqlStore,
    repository_path: String,
) -> Result<Vec<LocalCheckDefinition>> {
    let request = ListLocalCheckDefinitionsRequest { repository_path };
    local_checks::list_local_check_definitions(store, request).await
}

const ENVIRONMENT_OPERATION: &str = "agent environment";

fn host_unavailable() -> Error {
    Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::InitializationFailed }
}

impl AgentRunBackend {
    pub fn new(
        handle: Handle,
        store: Arc<store::SqlStore>,
        engine: Option<RepositoryRuntime>,
    ) -> Self {
        Self { handle, store, engine }
    }

    pub fn watched_runs(&self, ended_since_ms: Option<i64>) -> RuntimeFuture<Vec<WatchedRun>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let mut runs = Vec::new();
            let mut cursor = None;
            loop {
                let page = store
                    .list_agent_runs_open_or_ended_since(
                        ended_since_ms,
                        cursor,
                        store::AGENT_RUN_PAGE_LIMIT,
                    )
                    .await?;
                for record in page.rows {
                    runs.push(WatchedRun {
                        automatic: is_automatic_review(&record.task_ref)?,
                        run: record.run,
                        repository: record.source_worktree_path,
                    });
                }
                cursor = page.next_cursor;
                if cursor.is_none() {
                    return Ok(runs);
                }
            }
        })
    }

    pub fn local_waiting_calls(&self) -> RuntimeFuture<Vec<WaitingToolCall>> {
        self.with_services(|services| async move {
            Ok(calls_waiting_here(&services)?.into_iter().map(|held| held.call).collect())
        })
    }

    pub fn changes(&self) -> ProfileChangeFeed {
        self.store.profile_change_feed()
    }

    pub fn changed_within(
        &self,
        mut changes: ProfileChangeFeed,
        limit: Duration,
    ) -> RuntimeFuture<(ProfileChangeFeed, bool)> {
        run_read_on(&self.handle, async move {
            let changed = changes.changed_within(limit).await?;
            Ok((changes, changed))
        })
    }

    pub fn model_pool(&self, run_id: AgentRunId) -> RuntimeFuture<ModelPoolObservability> {
        run_on(&self.handle, pool_observability(Arc::clone(&self.store), run_id))
    }

    pub fn refused_sign_in(&self, run_id: AgentRunId) -> RuntimeFuture<Option<ModelSignIn>> {
        let pool = self.model_pool(run_id);
        let accounts = self.model_accounts();
        run_on(&self.handle, async move {
            let ModelPoolObservability::Available { bindings, .. } = pool.await? else {
                return Ok(None);
            };
            let Some(last) = bindings
                .into_iter()
                .filter(|binding| binding.run_id == run_id)
                .max_by_key(|binding| binding.generation)
            else {
                return Ok(None);
            };
            Ok(ModelSignIn::again(&accounts.await?, last.account_id.as_str()))
        })
    }

    pub fn full_sign_in(
        &self,
        queued: Vec<AgentRunId>,
    ) -> RuntimeFuture<Option<(ModelSignIn, String)>> {
        let accounts = self.model_accounts();
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let demand = queued_sign_in_demand(Arc::clone(&store), &queued).await?;
            let mut tools = Vec::with_capacity(demand.waiting.len());
            for run_id in demand.waiting {
                let record = store.get_agent_run(run_id).await?;
                let selected = record.input.as_ref().and_then(AgentRunInput::selected_cli);
                let cli = match selected {
                    Some(cli) => cli,
                    None => cli_for_role(&app_settings(store.as_ref())?, record.run.kind)?,
                };
                tools.push(tool_for_cli(cli));
            }
            Ok(ModelSignIn::beside_full(&accounts.await?, &tools, &demand.held))
        })
    }

    fn model_accounts(&self) -> RuntimeFuture<Vec<ModelProviderAccount>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let root = model_provider_profile_root(&app_data_dir()?);
            Ok(snapshot_with_probe(store, &root).await?.accounts)
        })
    }

    pub fn flow_of(&self, run_id: AgentRunId) -> RuntimeFuture<Option<FlowExecution>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            flow_service::get_flow_execution_for_run(&store, run_id.to_hex()).await
        })
    }

    fn with_engine<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(RepositoryRuntime) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let engine = self.engine.clone();
        run_on(&self.handle, async move { operation(engine.ok_or_else(host_unavailable)?).await })
    }

    pub fn has_engine(&self) -> bool {
        self.engine.is_some()
    }

    fn with_services<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(Arc<RunServices>) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        self.with_engine(move |engine| async move { operation(engine.agent_run_services()?).await })
    }

    pub fn overview(&self, home: Option<String>) -> RuntimeFuture<AgentRunOverview> {
        self.with_services(move |services| async move { services.overview(home).await })
    }

    pub fn metrics(
        &self,
        run_ids: Vec<AgentRunId>,
    ) -> RuntimeFuture<Vec<(AgentRunId, AgentRunMetrics)>> {
        self.with_services(move |services| async move { services.metrics_across(run_ids).await })
    }

    pub fn branches(&self, path: PathBuf) -> RuntimeFuture<Vec<BranchRef>> {
        self.with_engine(move |engine| async move {
            engine.session.read(path, ReadOperation::Branches {}).await?.into_branches()
        })
    }

    pub fn accounts(&self) -> RuntimeFuture<Vec<RunAccount>> {
        self.with_blocking(|store, data_dir| {
            let registry = store.load_configured_account_registry()?;
            run_accounts(&registry, antigravity::availability(data_dir)?)
        })
    }

    pub fn account_preference_question_for(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<AccountPreferenceQuestion>> {
        let choice = self.repository_choice(path);
        let question = self.account_preference_question();
        run_on(&self.handle, async move {
            match choice.await? {
                Some(choice) if choice != RepositoryAgentChoice::NotAllowed => question.await,
                Some(_) | None => Ok(None),
            }
        })
    }

    pub fn account_preference_question(&self) -> RuntimeFuture<Option<AccountPreferenceQuestion>> {
        self.with_blocking(|store, _data_dir| {
            let registry = store.load_configured_account_registry()?;
            let key_accounts: Vec<RunAccount> = registry
                .accounts()
                .iter()
                .filter(|account| {
                    account.enabled
                        && account.paid_by_key()
                        && account.key_account_use == KeyAccountUse::Unasked
                        && account_usable(account)
                })
                .map(|account| RunAccount::of(account, None))
                .collect::<Result<_>>()?;
            if key_accounts.is_empty() {
                return Ok(None);
            }
            let has_subscription =
                registry.accounts().iter().any(|account| account.enabled && !account.paid_by_key());
            Ok(Some(AccountPreferenceQuestion { key_accounts, has_subscription }))
        })
    }

    pub fn set_account_preference(
        &self,
        accounts: Vec<AccountId>,
        key_account_use: KeyAccountUse,
    ) -> RuntimeFuture<()> {
        self.with_blocking(move |store, _data_dir| {
            let (_, mut revision) = store.load_configured_account_registry_revision()?;
            for account in accounts {
                let mutation =
                    store::AccountRegistryMutation::SetKeyAccountUse { account, key_account_use };
                let (_, next_revision) =
                    store.mutate_configured_account_registry(revision, mutation)?;
                revision = next_revision;
            }
            Ok(())
        })
    }

    pub fn submit(
        &self,
        path: PathBuf,
        submission: TaskSubmission,
        admitted: oneshot::Sender<AgentRun>,
    ) -> RuntimeFuture<AgentRun> {
        self.with_engine(move |engine| async move {
            let TaskSubmission { title, instructions, review, base_branch, account, flow: _ } =
                submission;
            let services = engine.agent_run_services()?;
            let review = match review {
                Some(ReviewTarget::CommitRange { base_oid, head_oid }) => {
                    Some(ReviewTarget::CommitRange {
                        base_oid: resolve_revision(&engine.session, &path, base_oid).await?,
                        head_oid: resolve_revision(&engine.session, &path, head_oid).await?,
                    })
                }
                other => other,
            };
            let brief =
                RunBrief { title: &title, instructions: &instructions, account: account.as_ref() };
            let task = AgentTaskStart {
                path,
                base_branch: base_branch.as_deref(),
                review: review.as_ref(),
                brief,
            };
            let request = agent_task_request(&engine.session, &services, task).await?;
            let announce = |run: &AgentRun| drop(admitted.send(run.clone()));
            services.submit_announced(request, announce).await
        })
    }

    pub fn detail(
        &self,
        run_id: AgentRunId,
        after_step: Option<u64>,
        after_artifact: Option<String>,
    ) -> RuntimeFuture<AgentRunDetail> {
        self.with_services(move |services| async move {
            services.detail(run_id, after_step, after_artifact, store::AGENT_RUN_PAGE_LIMIT).await
        })
    }

    pub fn publish(
        &self,
        path: PathBuf,
        run_id: AgentRunId,
        replace: bool,
    ) -> RuntimeFuture<AuthorPublishOutcome> {
        self.with_engine(move |engine| async move {
            let admission = Arc::new(engine.session.repository_scope().admit(&path)?);
            engine.agent_run_services()?.publish_author(admission, run_id, replace).await
        })
    }

    pub fn artifact_text(&self, run_id: AgentRunId, artifact_id: String) -> RuntimeFuture<String> {
        self.with_services(move |services| async move {
            let mut bytes = Vec::new();
            loop {
                let offset = bytes.len() as u64;
                let chunk = services
                    .read_artifact_chunk(
                        run_id,
                        artifact_id.clone(),
                        offset,
                        AGENT_ARTIFACT_CHUNK_BYTES,
                    )
                    .await?;
                bytes.extend_from_slice(&chunk.bytes);
                if chunk.eof || chunk.bytes.is_empty() {
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        })
    }

    pub fn replay(&self, sequence: u64) -> RuntimeFuture<AgentRunReplay> {
        self.with_services(move |services| async move {
            services.replay_all_events_since(sequence).await
        })
    }

    fn with_bus<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(Arc<RunServices>, BusService) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        self.with_services(move |services| async move {
            let bus = services.bus().cloned().ok_or_else(host_unavailable)?;
            operation(services, bus).await
        })
    }

    pub fn bus_snapshot(
        &self,
        run_id: AgentRunId,
        extra: ExtraBusPages,
    ) -> RuntimeFuture<Option<RunBusSnapshot>> {
        self.with_services(move |services| async move {
            let Some(bus) = services.bus().cloned() else {
                return Ok(None);
            };
            let mailboxes = services.get_run_bus_mailboxes(bus.clone(), run_id).await?;
            let mut conversation = Vec::new();
            let mut more_conversation = false;
            let mut before_seq = None;
            for _ in 0..=extra.conversation {
                let page = bus.gui_run_conversation(run_id, before_seq).await?;
                before_seq = page.rows.first().map(|entry| entry.message.seq);
                conversation.splice(0..0, page.rows);
                more_conversation = page.has_more;
                if !more_conversation {
                    break;
                }
            }
            let mut held = Vec::new();
            let mut more_held = false;
            for mailbox in mailboxes.iter().filter(|mailbox| mailbox.mode == MailboxMode::Hold) {
                let mut rows = Vec::new();
                let mut after_seq = 0;
                for loaded in 0..=extra.held {
                    let request = BusPageRequest {
                        recipient: mailbox.principal_id.clone(),
                        after_seq,
                        limit: BUS_MAX_PAGE,
                    };
                    let page = services.held_run_bus_page(&bus, run_id, request).await?;
                    rows.extend(page.rows);
                    after_seq = page.next_seq;
                    if !page.has_more {
                        break;
                    }
                    more_held |= loaded == extra.held;
                }
                held.push((mailbox.principal_id.clone(), rows));
            }
            Ok(Some(RunBusSnapshot { mailboxes, conversation, more_conversation, held, more_held }))
        })
    }

    pub fn steer(
        &self,
        run_id: AgentRunId,
        recipients: Vec<BusPrincipalId>,
        body: String,
        idempotency_key: String,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |_, bus| async move {
            bus.steer_run(run_id, None, recipients, body, idempotency_key).await
        })
    }

    pub fn set_mailbox_mode(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |services, bus| async move {
            services.set_run_bus_mailbox_mode(bus, run_id, principal, mode).await
        })
    }

    pub fn release_held(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |services, bus| async move {
            services.release_held_run_bus_delivery(bus, run_id, principal, delivery_id).await?;
            Ok(())
        })
    }

    fn with_tooling<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation:
            FnOnce(gitvane_core::agent_tooling::SharedToolingService) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        self.with_engine(move |engine| async move { operation(engine.agent_tooling()).await })
    }

    pub fn tooling_snapshot(
        &self,
        path: String,
        run_id: AgentRunId,
        live: bool,
    ) -> RuntimeFuture<RunToolingSnapshot> {
        self.with_tooling(move |tooling| async move {
            let status =
                tooling.get_tooling_configuration_status(&path, live.then_some(run_id)).await?;
            let calls = tooling.list_run_tool_calls(&path, run_id).await?;
            Ok(RunToolingSnapshot { live, status, calls })
        })
    }

    pub fn saved_tool_approvals(&self) -> RuntimeFuture<Vec<SavedToolApproval>> {
        self.with_tooling(|tooling| async move { tooling.list_saved_tool_approvals().await })
    }

    pub fn tool_preview(
        &self,
        path: String,
        run_id: AgentRunId,
    ) -> RuntimeFuture<RunToolGrantPreview> {
        self.with_tooling(move |tooling| async move {
            tooling.preview_run_tool_grant(&path, run_id).await
        })
    }

    pub fn tool_approve(
        &self,
        path: String,
        run_id: AgentRunId,
        tools: Vec<GitVaneTool>,
    ) -> RuntimeFuture<RunToolGrant> {
        self.with_tooling(move |tooling| async move {
            tooling.approve_run_tool_grant(&path, run_id, &tools).await
        })
    }

    pub fn common_directory(&self, path: PathBuf) -> RuntimeFuture<PathBuf> {
        self.with_engine(move |engine| async move { engine.session.granted_common(&path) })
    }

    pub fn waiting_tool_calls(
        &self,
        commons: Vec<PathBuf>,
        mut owners: RunOwnerSet,
    ) -> RuntimeFuture<(RunOwnerSet, Vec<HostedToolCall>)> {
        self.with_engine(move |engine| async move {
            let known = RunOwners::default();
            let mut asked = Vec::with_capacity(commons.len());
            for common in commons {
                let owner = match owners.get(&common) {
                    Some(owner) => Arc::clone(owner),
                    None => known.shared(&common).await,
                };
                asked.push(Arc::clone(&owner));
                owners.insert(common, owner);
            }
            let mut waiting = calls_waiting_here(&engine.agent_run_services()?)?;
            waiting.extend(calls_waiting_elsewhere(&asked).await);
            Ok((owners, waiting))
        })
    }

    pub fn answer_tool_call(
        &self,
        common: PathBuf,
        owners: RunOwnerSet,
        call: WaitingToolCall,
        approve: bool,
    ) -> RuntimeFuture<()> {
        let backend = self.clone();
        run_on(&self.handle, async move {
            let (_, waiting) = backend.waiting_tool_calls(vec![common], owners).await?;
            let shown = shown_call(waiting, &call.call_id, &call.argument_sha256)?;
            shown.answer(approve, ToolCallAnswerer::App).await
        })
    }

    pub fn tool_scope(&self, scope: ToolApprovalScope) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.set_tool_approval_scope(scope).await?;
            Ok(())
        })
    }

    pub fn tool_take_back(&self, selection: TakeBack) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.take_back_tool_approvals(selection).await?;
            Ok(())
        })
    }

    pub fn tool_activation(
        &self,
        path: String,
        server_id: String,
        definition_digest: String,
        active: bool,
    ) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.set_mcp_server_activation(&path, server_id, definition_digest, active).await?;
            Ok(())
        })
    }

    pub fn pause(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            run_host::pause(&services, run_id, revision, |_| Ok(())).await
        })
    }

    pub fn resume(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            services.give_back(run_id)?;
            run_host::resume(&services, run_id, revision, |_| Ok(())).await
        })
    }

    pub fn take_over(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            let paused = run_host::pause(&services, run_id, revision, |_| Ok(())).await?;
            services.take_over(run_id, paused.revision).await
        })
    }

    pub fn give_back(&self, run_id: AgentRunId) -> RuntimeFuture<()> {
        self.with_services(move |services| async move { services.give_back(run_id) })
    }

    pub fn watch_output(&self, run_id: AgentRunId, size: GridSize) -> RuntimeFuture<Session> {
        self.with_services(move |services| async move {
            watch_session(services.watch_run(run_id).await?, size)
        })
    }

    pub fn rerun(
        &self,
        run_id: AgentRunId,
        admitted: oneshot::Sender<AgentRun>,
    ) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            let request = services.rerun_request(run_id).await?;
            let announce = |run: &AgentRun| drop(admitted.send(run.clone()));
            services.submit_announced(request, announce).await
        })
    }

    pub fn set_repository_choice(
        &self,
        path: PathBuf,
        choice: RepositoryAgentChoice,
    ) -> RuntimeFuture<()> {
        self.with_engine(move |engine| engine.set_repository_agent_choice(path, choice))
    }

    pub fn repository_choice(&self, path: PathBuf) -> RuntimeFuture<Option<RepositoryAgentChoice>> {
        self.with_engine(move |engine| engine.repository_agent_choice(path))
    }

    pub fn confirm_fork_run(&self, path: PathBuf, head_commit: String) -> RuntimeFuture<()> {
        self.with_engine(move |engine| engine.confirm_fork_run(path, head_commit))
    }

    pub fn finish(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            run_host::finish(&services, run_id, revision, |_| Ok(())).await
        })
    }

    pub fn cancel(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            run_host::cancel(&services, run_id, revision, |_| Ok(())).await
        })
    }

    pub fn open_machine_terminal(
        &self,
        run_id: AgentRunId,
        size: GridSize,
    ) -> RuntimeFuture<Session> {
        self.with_services(move |services| async move {
            let shell = services.open_vm_terminal(run_id, machine_size(size)).await?;
            machine_session(shell, size)
        })
    }

    pub fn current_output(&self, run_id: AgentRunId) -> RuntimeFuture<RunOutputRead> {
        self.with_services(move |services| async move {
            run_host::current_output(&services, run_id).await
        })
    }

    pub fn stored_output(&self, run_id: AgentRunId) -> RuntimeFuture<Option<String>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            AgentHistoryService::new(store, app_data_dir()?).run_output_text(run_id).await
        })
    }

    pub fn run_changes(&self, run_id: AgentRunId) -> RuntimeFuture<AgentRunChanges> {
        self.with_services(move |services| async move { services.run_changes(run_id).await })
    }

    pub fn artifact_chunk(
        &self,
        run_id: AgentRunId,
        artifact_id: String,
        offset: u64,
    ) -> RuntimeFuture<AgentArtifactChunk> {
        self.with_services(move |services| async move {
            services
                .read_artifact_chunk(run_id, artifact_id, offset, AGENT_ARTIFACT_CHUNK_BYTES)
                .await
        })
    }

    pub fn stats(&self, folders: Vec<String>) -> RuntimeFuture<Vec<RepositoryAgentRunStats>> {
        self.with_services(move |services| async move {
            let since = throughput_window_start_ms()?;
            let mut stats = Vec::with_capacity(folders.len());
            for folder in folders {
                match repository_agent_run_stats(&services, folder, Some(since)).await {
                    Ok(RepositoryAgentRunStatsOutcome::Ready(ready)) => stats.push(ready),
                    Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable)
                    | Err(Error::RepositoryNotInSession { .. }) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(stats)
        })
    }

    pub fn local_checks(
        &self,
        repository_path: String,
    ) -> RuntimeFuture<Vec<LocalCheckDefinition>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move { listed_checks(&store, repository_path).await })
    }

    pub fn save_local_check(
        &self,
        repository_path: String,
        definition: LocalCheckDefinition,
    ) -> RuntimeFuture<Vec<LocalCheckDefinition>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let request = PutLocalCheckDefinitionRequest {
                repository_path: repository_path.clone(),
                definition,
            };
            local_checks::put_local_check_definition(&store, request).await?;
            listed_checks(&store, repository_path).await
        })
    }

    pub fn remove_local_check(
        &self,
        repository_path: String,
        name: String,
    ) -> RuntimeFuture<Vec<LocalCheckDefinition>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let request = RemoveLocalCheckDefinitionRequest {
                repository_path: repository_path.clone(),
                name,
            };
            local_checks::remove_local_check_definition(&store, request).await?;
            listed_checks(&store, repository_path).await
        })
    }

    pub fn ownership(&self, repository: String) -> RuntimeFuture<AgentWorktreeOwnershipSnapshot> {
        self.with_services(move |services| async move {
            services.list_worktree_ownership(repository).await
        })
    }

    pub fn leases(&self, path: PathBuf) -> RuntimeFuture<Vec<AgentWorktreeLease>> {
        self.with_engine(move |engine| engine.agent_leases(path))
    }

    fn with_blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&store::SqlStore, &Path) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            run_blocking(ENVIRONMENT_OPERATION, move || operation(&store, &app_data_dir()?)).await
        })
    }

    fn with_target<T: Send + 'static>(
        &self,
        path: PathBuf,
        revision: Option<String>,
        operation: impl FnOnce(&store::SqlStore, &Path, &EnvironmentTarget) -> Result<T>
        + Send
        + 'static,
    ) -> RuntimeFuture<T> {
        let backend = self.clone();
        self.with_engine(move |engine| async move {
            let head = match revision {
                Some(revision) => Some(revision),
                None => match engine.head_oid(path.clone()).await {
                    Err(Error::RevisionNotFound { .. }) => None,
                    head => Some(head?),
                },
            };
            backend
                .with_blocking(move |store, data_dir| {
                    operation(store, data_dir, &environment_target(&path, head)?)
                })
                .await
        })
    }

    pub fn environment(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<(AgentEnvironmentStatus, AgentHostApprovalStatus)> {
        self.with_target(path, None, |store, data_dir, target| {
            Ok((
                environment_status(target, data_dir)?,
                environment_host_approval(target, data_dir, store, None)?,
            ))
        })
    }

    pub fn rebuild_environment(&self, path: PathBuf) -> RuntimeFuture<String> {
        self.with_target(path, None, |_, data_dir, target| rebuild_environment(target, data_dir))
    }

    pub fn prune_environment(&self) -> RuntimeFuture<usize> {
        self.with_blocking(|_, data_dir| prune_environment(data_dir))
    }

    pub fn environment_approval(
        &self,
        path: PathBuf,
        commit: String,
    ) -> RuntimeFuture<AgentHostApprovalStatus> {
        self.with_target(path, Some(commit), |store, data_dir, target| {
            environment_host_approval(target, data_dir, store, None)
        })
    }

    pub fn approve_hosts(
        &self,
        path: PathBuf,
        commit: Option<String>,
        digest: String,
    ) -> RuntimeFuture<AgentHostApprovalStatus> {
        self.with_target(path, commit, move |store, data_dir, target| {
            environment_host_approval(target, data_dir, store, Some(&digest))
        })
    }

    pub fn pool(&self) -> RuntimeFuture<(AccountRegistry, usize)> {
        self.with_blocking(|store, _| {
            let registry = store.load_configured_account_registry_revision()?.0;
            let concurrency = enabled_pool_concurrency(&registry)?;
            Ok((registry, concurrency))
        })
    }

    pub fn setup_gaps(
        &self,
        repository_choice: Option<shared_types::RepositoryAgentChoice>,
    ) -> RuntimeFuture<Vec<AgentSetupGap>> {
        let backend = self.clone();
        run_on(&self.handle, async move {
            let (registry, _) = backend.pool().await?;
            let status = agent_settings_status(&app_data_dir()?, repository_choice).await?;
            agent_setup_gaps(&registry, &status, repository_choice).await
        })
    }
}
