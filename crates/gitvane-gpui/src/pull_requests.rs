use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gitvane_core::cli_provider::{CreatedPullRequest, LinkedAccount};
use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequests, load_dashboard_pull_requests, poll_dashboard_pull_requests,
    restore_dashboard_accounts, sweep_dashboard_pull_requests,
};
use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, list_saved_pr_inbox_filters_impl,
    upsert_saved_pr_inbox_filter_impl,
};
use gitvane_core::pr_fact_refresh::{FactRefreshEmitter, PrFactRefreshEvent};
use gitvane_core::provider_commands::repository_browser_url;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::{PROVIDER_ACCOUNT_NOT_CONNECTED, ProviderService};
use gitvane_core::pull_request_inbox_watch::{PrInboxChangeReceiver, PrInboxWatchSink};
use gitvane_core::pull_request_snapshots::{
    ProviderOfflineSyncer, SnapshotServiceTarget, execute_snapshot_operation,
};
use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_views_impl, preview_saved_pr_view_matches_impl,
    reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use providers::avatar::AvatarOrigin;
use providers::contract::identity::{ProviderInstance, RepositoryLocator};
use providers::contract::time::{Clock, SystemClock};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{SpendCaller, run_background_pass};
use shared_errors::{Error, Result};
use shared_types::flow::FlowExecution;
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanApprovalReceipt, MultiplanAskRequest,
    MultiplanBuildWindow, MultiplanPr, MultiplanQuestionTransitionRequest, MultiplanQueuedBuild,
    ProviderPrIdentity,
};
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEntry, OutboxState,
};
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::pull_request_inbox::{PrInboxFilter, SavedPrInboxFilterInput};
use shared_types::saved_pr_view_ipc::{
    SavedPrViewInput, SavedPrViewMatchPreview, SavedPrViewOrigin,
};
use shared_types::stack::StackListing;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, Notify};
use workspace_runtime::multiplan::{analyse_multiplan_at_revision, multiplan_history, now_ms};
use workspace_runtime::multiplan_actions::{
    QuestionCommand, apply_question_command, create, goal_set, mark_read_now, window_set,
};
use workspace_runtime::multiplan_imports::{
    add_providers, create_from_stack, current_analysis, nearby,
};
use workspace_runtime::multiplan_questions::ask_question;
use workspace_runtime::pull_request_offline::{
    OfflinePullRequestRef, OfflineRelease, OfflineReport, OfflineSelection,
    find_offline_repository, release_offline, take_offline,
};
use workspace_runtime::pull_request_snapshot::list_pull_request_snapshots;
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult,
};

use crate::copy;
use crate::model::{
    OfflineMarks, OutboxAction, OutboxResolution, RepositoryOfflineMarks, ReviewTarget,
    SavedSnapshot, SavedViewEntry,
};
use crate::runtime::{RepositoryRuntime, RuntimeFuture, run_on};

const POLL_RETRY_INITIAL_SECONDS: u64 = 5;
const POLL_RETRY_MAX_SECONDS: u64 = 60;
const POLL_RETRY_FACTOR: u32 = 2;
const REFRESH_CHANNEL_CLOSED: &str = "pull request refresh channel closed";

pub const PROGRAMME_ANALYSIS_LIMIT: usize = 20;
pub const PROGRAMME_SUMMARY_RETRY_LIMIT: usize = 3;
pub const PROGRAMME_SUMMARY_RETRY_INTERVAL: Duration = Duration::from_secs(5);

pub type ProgrammeSummaries = (Vec<Multiplan>, Vec<Result<MultiplanAnalysis>>);

pub fn now_seconds() -> Result<i64> {
    SystemClock.unix_seconds()
}

fn forward_fact_refreshes(events: UnboundedSender<PrFactRefreshEvent>) -> FactRefreshEmitter {
    Arc::new(move |event| {
        events.send(event).map_err(|_| Error::Ipc { detail: REFRESH_CHANNEL_CLOSED.to_owned() })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProviderRequestMode {
    Interactive,
    Background,
}

impl ProviderRequestMode {
    pub async fn run<F: Future>(self, request: F) -> F::Output {
        match self {
            Self::Interactive => request.await,
            Self::Background => run_background_pass(request).await,
        }
    }
}

pub enum OfflineSet {
    Selections(Vec<OfflineSelection>),
    ReviewTargets(Vec<ReviewTarget>),
}

impl OfflineSet {
    async fn resolve(self, provider: &ProviderService) -> (Vec<OfflineSelection>, Vec<Error>) {
        let targets = match self {
            Self::Selections(selections) => return (selections, Vec::new()),
            Self::ReviewTargets(targets) => targets,
        };
        let mut selections = Vec::with_capacity(targets.len());
        let mut failed = Vec::new();
        for target in targets {
            match provider.connected_account_id(&target.connection_id).await {
                Some(provider_account_id) => selections.push(OfflineSelection {
                    provider_account_id,
                    repository_remote_id: target.remote_id,
                    pull_request: OfflinePullRequestRef::Number(target.number),
                }),
                None => failed
                    .push(Error::Validation { reason: PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned() }),
            }
        }
        (selections, failed)
    }
}

pub struct PullRequestRuntime {
    handle: Handle,
    environment: Arc<ProviderEnvironment>,
    sink: Arc<PrInboxWatchSink>,
    changes: PrInboxChangeReceiver,
    refreshes: Arc<Mutex<UnboundedReceiver<PrFactRefreshEvent>>>,
    emitter: FactRefreshEmitter,
    poll_wake: Arc<Notify>,
    interactive_wake: Arc<AtomicBool>,
    repositories: Option<RepositoryRuntime>,
}

impl PullRequestRuntime {
    pub fn new(handle: Handle, environment: Arc<ProviderEnvironment>) -> Self {
        let (sink, changes) = PrInboxWatchSink::channel();
        let (events, refreshes) = unbounded_channel();
        Self {
            handle,
            environment,
            sink: Arc::new(sink),
            changes,
            refreshes: Arc::new(Mutex::new(refreshes)),
            emitter: forward_fact_refreshes(events),
            poll_wake: Arc::new(Notify::new()),
            interactive_wake: Arc::new(AtomicBool::new(false)),
            repositories: None,
        }
    }

    pub fn with_repositories(mut self, repositories: RepositoryRuntime) -> Self {
        self.repositories = Some(repositories);
        self
    }

    pub fn repositories(&self) -> Result<&RepositoryRuntime> {
        self.repositories
            .as_ref()
            .ok_or_else(|| Error::Validation { reason: copy::PR_ACTION_NO_REPOSITORY.to_owned() })
    }

    pub fn emitter(&self) -> FactRefreshEmitter {
        Arc::clone(&self.emitter)
    }

    pub fn refreshes(&self) -> Arc<Mutex<UnboundedReceiver<PrFactRefreshEvent>>> {
        Arc::clone(&self.refreshes)
    }

    pub fn restore(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            restore_dashboard_accounts(&environment, emitter).await.map(|_| ())
        })
    }

    pub fn load(
        &self,
        filter: PrInboxFilter,
        state: PrQueryState,
    ) -> RuntimeFuture<DashboardPullRequests> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            load_dashboard_pull_requests(&environment, &state, &filter).await
        })
    }

    pub fn saved(&self) -> RuntimeFuture<SavedSnapshot> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_saved(environment.store()).await })
    }

    pub fn multiplans(&self) -> RuntimeFuture<Vec<Multiplan>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { workspace_runtime::multiplan::list(environment.store()) })
    }

    pub fn multiplan_summaries(&self) -> RuntimeFuture<ProgrammeSummaries> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let multiplans = workspace_runtime::multiplan::list(environment.store())?;
            let mut analyses = Vec::new();
            for multiplan in multiplans.iter().take(PROGRAMME_ANALYSIS_LIMIT) {
                analyses.push(current_analysis(environment.store(), &multiplan.id, None).await);
            }
            Ok((multiplans, analyses))
        })
    }

    pub fn multiplan_analysis(&self, id: String) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { current_analysis(environment.store(), &id, None).await })
    }

    pub fn multiplan_history(&self, id: String) -> RuntimeFuture<Vec<i64>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { multiplan_history(environment.store(), &id) })
    }

    pub fn multiplan_analysis_at(
        &self,
        id: String,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            analyse_multiplan_at_revision(environment.store(), &id, revision)
        })
    }

    pub fn multiplan_review_target(
        &self,
        identity: ProviderPrIdentity,
    ) -> RuntimeFuture<ReviewTarget> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { resolve_review_target(&environment, identity).await })
    }

    pub fn multiplan_nearby(&self, id: String) -> RuntimeFuture<Vec<MultiplanPr>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { nearby(environment.store(), &id).await })
    }

    pub fn add_multiplan_providers(
        &self,
        id: String,
        identities: Vec<ProviderPrIdentity>,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            add_providers(environment.store(), &id, identities, revision, now_ms()?).await
        })
    }

    pub fn set_multiplan_window(
        &self,
        id: String,
        window: MultiplanBuildWindow,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            window_set(environment.store(), &id, window, revision, now_ms()?).await
        })
    }

    pub fn set_multiplan_goal(
        &self,
        id: String,
        goal: String,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            goal_set(environment.store(), &id, &goal, revision, now_ms()?).await
        })
    }

    pub fn create_multiplan(&self, title: String) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { create(environment.store(), title, now_ms()?) })
    }

    pub fn take_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineReport> {
        let syncer = self.offline_syncer();
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let syncer = syncer?;
            let (selections, unresolved) = set.resolve(environment.provider()).await;
            let mut report = if selections.is_empty() && !unresolved.is_empty() {
                OfflineReport { failed: Vec::new() }
            } else {
                take_offline(environment.store(), &syncer, selections, now_seconds()?).await?
            };
            report.failed.extend(unresolved);
            Ok(report)
        })
    }

    pub fn offline_marks(
        &self,
        repositories: Vec<(String, String)>,
    ) -> RuntimeFuture<RepositoryOfflineMarks> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_offline_marks(&environment, repositories).await })
    }

    pub fn release_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineRelease> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let (selections, unresolved) = set.resolve(environment.provider()).await;
            let mut release = if selections.is_empty() && !unresolved.is_empty() {
                OfflineRelease { released: 0, failed: Vec::new() }
            } else {
                release_offline(environment.store(), selections).await?
            };
            release.failed.extend(unresolved);
            Ok(release)
        })
    }

    pub fn outbox_entries(
        &self,
        connection_id: String,
        repository_remote_id: String,
        number: u64,
    ) -> RuntimeFuture<Vec<OutboxEntry>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let account = connected_account(&environment, &connection_id).await?;
            let store = environment.store();
            let record = find_offline_repository(store, &account, &repository_remote_id).await?;
            let mut entries = Vec::new();
            for (entry_number, entry) in store.list_repository_outbox(record.id).await? {
                if pull_request_number(entry_number)? == number {
                    entries.push(entry);
                }
            }
            Ok(entries)
        })
    }

    pub fn resolve_outbox(
        &self,
        connection_id: String,
        repository_remote_id: String,
        action: OutboxAction,
    ) -> RuntimeFuture<OutboxEntry> {
        let environment = Arc::clone(&self.environment);
        let target = self.repositories().and_then(|repositories| {
            Ok(SnapshotServiceTarget {
                scheduler: repositories.session.scheduler(),
                app_data_dir: workspace_runtime::app_data::app_data_dir()?,
                store: Arc::clone(environment.store()),
            })
        });
        run_on(&self.handle, async move {
            let target = target?;
            let linked =
                linked_account(&environment, &connection_id, &repository_remote_id).await?;
            let operation = snapshot_operation(action);
            let result = execute_snapshot_operation(
                target,
                &linked,
                None,
                SpendCaller::ManualRefresh,
                operation,
            )
            .await?;
            match result {
                PullRequestSnapshotResult::OutboxTransitioned(entry) => Ok(entry),
                _ => Err(Error::Validation { reason: copy::OUTBOX_RESULT_UNEXPECTED.to_owned() }),
            }
        })
    }

    fn offline_syncer(&self) -> Result<ProviderOfflineSyncer> {
        Ok(ProviderOfflineSyncer {
            scheduler: self.repositories()?.session.scheduler(),
            app_data_dir: workspace_runtime::app_data::app_data_dir()?,
            store: Arc::clone(self.environment.store()),
            provider: Arc::clone(self.environment.provider()),
        })
    }

    pub fn recent_local_paths(&self) -> Result<Vec<String>> {
        Ok(self.repositories()?.recent_local_paths())
    }

    pub fn stack_listing(&self, path: PathBuf) -> RuntimeFuture<StackListing> {
        match self.repositories() {
            Ok(repositories) => repositories.read_stack_listing(path),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    pub fn create_multiplan_from_stack(
        &self,
        title: String,
        repository_path: String,
        stack_id: String,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            create_from_stack(environment.store(), title, &repository_path, &stack_id, now_ms()?)
                .await
        })
    }

    pub fn approve_multiplan(
        &self,
        id: String,
        pr_key: String,
        revision: i64,
        content_hash: String,
    ) -> RuntimeFuture<MultiplanApprovalReceipt> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            workspace_runtime::multiplan::approve(
                environment.store(),
                &id,
                &pr_key,
                revision,
                &content_hash,
            )
        })
    }

    pub fn question_command(
        &self,
        transition: MultiplanQuestionTransitionRequest,
        command: QuestionCommand,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            apply_question_command(environment.store(), transition, command).await
        })
    }

    pub fn ask_multiplan_question(
        &self,
        request: MultiplanAskRequest,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let multiplan_id = request.multiplan_id.clone();
            ask_question(environment.store(), request, now_ms()?)?;
            current_analysis(environment.store(), &multiplan_id, None).await
        })
    }

    pub fn mark_multiplan_read(
        &self,
        id: String,
        pr_id: String,
        revision: i64,
        content_hash: String,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            mark_read_now(environment.store(), &id, &pr_id, revision, &content_hash).await
        })
    }

    pub fn queued_multiplan_builds(&self, id: String) -> RuntimeFuture<Vec<MultiplanQueuedBuild>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            workspace_runtime::multiplan::load_queued_builds(environment.store(), &id).await
        })
    }

    pub fn start_multiplan_build(
        &self,
        id: String,
        pr_key: String,
        repository_id: String,
        target_branch: String,
    ) -> RuntimeFuture<FlowExecution> {
        match &self.repositories {
            Some(repositories) => {
                repositories.start_multiplan_build(id, pr_key, repository_id, target_branch)
            }
            None => Box::pin(async {
                Err(Error::Validation { reason: copy::MULTIPLAN_BUILD_UNAVAILABLE.to_owned() })
            }),
        }
    }

    pub fn open_multiplan_pull_request(
        &self,
        id: String,
        pr_key: String,
        revision: i64,
        content_hash: String,
    ) -> RuntimeFuture<CreatedPullRequest> {
        match &self.repositories {
            Some(repositories) => {
                repositories.open_multiplan_pull_request(id, pr_key, revision, content_hash)
            }
            None => Box::pin(async {
                Err(Error::Validation { reason: copy::MULTIPLAN_OPEN_PR_UNAVAILABLE.to_owned() })
            }),
        }
    }

    pub fn save_filter(&self, input: SavedPrInboxFilterInput) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            upsert_saved_pr_inbox_filter_impl(environment.store(), input, &SystemClock)
                .await
                .map(|_| ())
        })
    }

    pub fn delete_filter(&self, id: String) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            delete_saved_pr_inbox_filter_impl(environment.store(), id).await
        })
    }

    pub fn save_view(&self, account_id: String, input: SavedPrViewInput) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            upsert_saved_pr_view_impl(environment.store(), account_id, input, &SystemClock)
                .await
                .map(|_| ())
        })
    }

    pub fn delete_view(&self, account_id: String, id: String) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            delete_saved_pr_view_impl(environment.store(), account_id, id).await
        })
    }

    pub fn reorder_views(&self, account_id: String, ordered_ids: Vec<String>) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            reorder_saved_pr_views_impl(environment.store(), account_id, ordered_ids, &SystemClock)
                .await
        })
    }

    pub fn preview_view(
        &self,
        account_id: String,
        query: PrQuery,
    ) -> RuntimeFuture<SavedPrViewMatchPreview> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            preview_saved_pr_view_matches_impl(environment.store(), account_id, query).await
        })
    }

    pub fn sweep(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            sweep_dashboard_pull_requests(&environment, emitter).await.map(|_| ())
        })
    }

    pub fn wake_poller(&self) {
        self.interactive_wake.store(true, Ordering::Release);
        self.poll_wake.notify_one();
    }

    pub fn changes(&self) -> PrInboxChangeReceiver {
        self.changes.clone()
    }

    pub fn start_polling(&self, health: UnboundedSender<PollHealth>) {
        let environment = Arc::clone(&self.environment);
        let sink = Arc::clone(&self.sink);
        let emitter = Arc::clone(&self.emitter);
        let wake = Arc::clone(&self.poll_wake);
        let interactive_wake = Arc::clone(&self.interactive_wake);
        self.handle.spawn(poll_with_backoff(PollBackoff::DEFAULT, health, wake, move || {
            let environment = Arc::clone(&environment);
            let sink = Arc::clone(&sink);
            let emitter = Arc::clone(&emitter);
            let mode = if interactive_wake.swap(false, Ordering::AcqRel) {
                ProviderRequestMode::Interactive
            } else {
                ProviderRequestMode::Background
            };
            async move {
                mode.run(poll_dashboard_pull_requests(&environment, &sink, emitter))
                    .await
                    .map(|outcome| Duration::from_secs(u64::from(outcome.next_poll_after_seconds)))
            }
        }));
    }
}

fn snapshot_operation(action: OutboxAction) -> PullRequestSnapshotOperation {
    let OutboxAction { pull_request_id, idempotency_key, resolution } = action;
    match resolution {
        OutboxResolution::ReAnchor => PullRequestSnapshotOperation::OutboxResolve {
            pull_request_id,
            idempotency_key,
            resolution: OutboxAnchorResolution::ReAnchor,
        },
        OutboxResolution::SendAsGeneral => PullRequestSnapshotOperation::OutboxResolve {
            pull_request_id,
            idempotency_key,
            resolution: OutboxAnchorResolution::SendAsGeneral,
        },
        OutboxResolution::Retry => {
            PullRequestSnapshotOperation::OutboxRetry { pull_request_id, idempotency_key }
        }
        OutboxResolution::Discard => {
            PullRequestSnapshotOperation::OutboxDiscard { pull_request_id, idempotency_key }
        }
    }
}

fn pull_request_number(number: i32) -> Result<u64> {
    u64::try_from(number)
        .map_err(|_| Error::Validation { reason: copy::REPO_PR_NUMBER_INVALID.to_owned() })
}

async fn connected_account(
    environment: &ProviderEnvironment,
    connection_id: &str,
) -> Result<String> {
    environment
        .provider()
        .connected_account_id(connection_id)
        .await
        .ok_or_else(|| Error::Validation { reason: PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned() })
}

async fn linked_account(
    environment: &ProviderEnvironment,
    connection_id: &str,
    repository_remote_id: &str,
) -> Result<LinkedAccount> {
    let provider_account_id = connected_account(environment, connection_id).await?;
    let store = environment.store();
    let repository =
        find_offline_repository(store, &provider_account_id, repository_remote_id).await?;
    let account = store
        .find_provider_account(store::RecordId::parse(&provider_account_id)?)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_ACCOUNT_TABLE,
            detail: PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned(),
        })?;
    let profile = store::list_provider_profiles(store)?
        .profiles
        .into_iter()
        .find(|profile| profile.account.connection_id == connection_id)
        .ok_or_else(|| Error::Validation { reason: copy::OUTBOX_PROFILE_MISSING.to_owned() })?;
    Ok(LinkedAccount {
        profile,
        account,
        full_path: repository.full_path,
        linked_remote_id: Some(repository.remote_repository_id),
    })
}

pub async fn load_offline_marks(
    environment: &ProviderEnvironment,
    repositories: Vec<(String, String)>,
) -> Result<RepositoryOfflineMarks> {
    let store = environment.store();
    let mut repository_marks = RepositoryOfflineMarks::new();
    for (connection_id, remote_id) in repositories {
        let Some(account) = environment.provider().connected_account_id(&connection_id).await
        else {
            continue;
        };
        let record = match find_offline_repository(store, &account, &remote_id).await {
            Ok(record) => record,
            Err(Error::RecordNotFound { .. }) => continue,
            Err(error) => return Err(error),
        };
        let mut marks = OfflineMarks::new();
        for status in list_pull_request_snapshots(store, record.id.as_str().to_owned()).await? {
            let mark = marks.entry(status.manifest.key.number).or_default();
            mark.ready = status.available_offline;
            mark.synced_at =
                status.manifest.resources.iter().filter_map(|state| state.fetched_at).min();
        }
        for (number, entry) in store.list_repository_outbox(record.id).await? {
            let number = pull_request_number(number)?;
            match entry.state {
                OutboxState::Queued => marks.entry(number).or_default().queued += 1,
                OutboxState::Conflict(reason) if reason != OutboxConflictReason::Discarded => {
                    marks.entry(number).or_default().conflicts += 1;
                }
                OutboxState::Sending
                | OutboxState::Uncertain
                | OutboxState::Conflict(_)
                | OutboxState::Sent => {}
            }
        }
        repository_marks.entry(connection_id).or_default().insert(remote_id, marks);
    }
    Ok(repository_marks)
}

fn review_unresolved() -> Error {
    Error::Validation { reason: copy::MULTIPLAN_REVIEW_UNRESOLVED.to_owned() }
}
async fn resolve_review_target(
    environment: &ProviderEnvironment,
    identity: ProviderPrIdentity,
) -> Result<ReviewTarget> {
    let account = environment
        .provider()
        .accounts()
        .await?
        .accounts
        .into_iter()
        .find(|account| account.provider_account_id == identity.provider_account_id)
        .ok_or_else(review_unresolved)?;
    let store = environment.store();
    let repository = store
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(&identity.provider_account_id)?,
            identity.repository_remote_id.clone(),
        )
        .await?
        .ok_or_else(review_unresolved)?;
    let record = store
        .find_pull_request_by_provider_repository_and_remote_id(
            repository.id,
            identity.remote_pull_request_id,
        )
        .await?
        .ok_or_else(review_unresolved)?;
    let instance = ProviderInstance::new(
        account.kind,
        account.deployment,
        InstanceOrigin::parse(&account.api_origin)?,
        InstanceOrigin::parse(&account.web_origin)?,
    );
    let web_url =
        repository_browser_url(&instance, &RepositoryLocator::parse(&repository.full_path)?)?;
    Ok(ReviewTarget {
        connection_id: account.connection_id,
        remote_id: identity.repository_remote_id,
        full_path: repository.full_path,
        avatar_origin: AvatarOrigin::for_connection(account.kind, &web_url),
        web_url: Some(web_url),
        can_write: None,
        number: u64::try_from(record.number).map_err(|_| review_unresolved())?,
        title: record.title,
        state: None,
        summary: None,
        stack_designation: None,
    })
}

async fn load_saved(store: &store::SqlStore) -> Result<SavedSnapshot> {
    let filters = list_saved_pr_inbox_filters_impl(store).await?;
    let mut snapshot = SavedSnapshot {
        filters: filters.filters,
        rejected_filters: filters.rejected,
        ..SavedSnapshot::default()
    };
    for account in store.list_provider_accounts().await? {
        let account_id = account.id.as_str().to_owned();
        let primary = snapshot.accounts.is_empty();
        let page = list_saved_pr_views_impl(store, account_id.clone(), &SystemClock).await?;
        let kept = |origin| primary || origin == SavedPrViewOrigin::Custom;
        for view in page.views.into_iter().filter(|view| kept(view.origin)) {
            let matches =
                preview_saved_pr_view_matches_impl(store, account_id.clone(), view.filter.clone())
                    .await?;
            snapshot.owners.insert(view.id.clone(), account_id.clone());
            snapshot.views.push(SavedViewEntry { view, matches });
        }
        for rejected in page.rejected.into_iter().filter(|rejected| kept(rejected.origin)) {
            snapshot.owners.insert(rejected.id.clone(), account_id.clone());
            snapshot.rejected_views.push(rejected);
        }
        snapshot.views_truncated |= page.truncated;
        snapshot.accounts.push(account_id);
    }
    Ok(snapshot)
}

pub enum PollHealth {
    Failed(Error),
    Recovered,
}

#[derive(Debug, Clone, Copy)]
pub struct PollBackoff {
    pub initial: Duration,
    pub max: Duration,
}

impl PollBackoff {
    pub const DEFAULT: Self = Self {
        initial: Duration::from_secs(POLL_RETRY_INITIAL_SECONDS),
        max: Duration::from_secs(POLL_RETRY_MAX_SECONDS),
    };

    pub fn next(&self, current: Duration) -> Duration {
        current.saturating_mul(POLL_RETRY_FACTOR).min(self.max)
    }
}

pub async fn poll_with_backoff<Poll, Polling>(
    backoff: PollBackoff,
    health: UnboundedSender<PollHealth>,
    wake: Arc<Notify>,
    mut poll: Poll,
) where
    Poll: FnMut() -> Polling,
    Polling: Future<Output = Result<Duration>>,
{
    let mut failing = false;
    let mut retry = backoff.initial;
    loop {
        let delay = match poll().await {
            Ok(next) => {
                if failing {
                    failing = false;
                    if health.send(PollHealth::Recovered).is_err() {
                        return;
                    }
                }
                retry = backoff.initial;
                next
            }
            Err(error) => {
                if !failing {
                    failing = true;
                    if health.send(PollHealth::Failed(error)).is_err() {
                        return;
                    }
                }
                let wait = retry;
                retry = backoff.next(retry);
                wait
            }
        };
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = wake.notified() => retry = backoff.initial,
        }
    }
}
