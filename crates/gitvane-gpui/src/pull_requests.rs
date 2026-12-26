use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gitvane_core::check_watch::{
    HeadCache, HeadKey, HeadState, PushedHead, pushed_head, read_head_checks,
};
use gitvane_core::cli_provider::{
    CreatedPullRequest, LinkedAccount, linked_account_for_repository,
};
use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestGroup, DashboardPullRequests, load_dashboard_pull_request_page,
    load_dashboard_pull_requests, load_pull_request_scan, poll_dashboard_pull_requests,
    restore_dashboard_accounts, revalidate_dashboard_pull_requests, sweep_dashboard_pull_requests,
};
use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, list_saved_pr_inbox_filters_impl,
    upsert_saved_pr_inbox_filter_impl,
};
use gitvane_core::notifications::PullRequestScan;
use gitvane_core::pr_fact_refresh::{FactRefreshEmitter, PrFactRefreshEvent};
use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_pull_request_lookup::resolve_provider_pull_request;
use gitvane_core::provider_restore::ProviderRestoreOutcome;
use gitvane_core::pull_request_deferrals::{
    PullRequestDeferral, defer_pull_request, last_defer_minutes, list_deferrals,
    undefer_pull_request,
};
use gitvane_core::pull_request_inbox_watch::{PrInboxChangeReceiver, PrInboxWatchSink};
use gitvane_core::pull_request_snapshots::{
    ProviderOfflineSyncer, SnapshotServiceTarget, execute_snapshot_operation,
};
use gitvane_core::pull_request_teams::{ConnectionViewerTeams, load_stored_viewer_teams};
use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_views_impl, preview_saved_pr_view_matches_impl,
    reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use gitvane_core::team_document_endpoint::local_key_vault;
use providers::avatar::AvatarOrigin;
use providers::contract::time::{Clock, SystemClock};
use providers::transport::{SpendCaller, run_background_pass};
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::flow::FlowExecution;
use shared_types::multiplan::{
    Multiplan, MultiplanAgentQuestionsRequest, MultiplanAnalysis, MultiplanApprovalReceipt,
    MultiplanAskRequest, MultiplanBuildWindow, MultiplanEdit, MultiplanPr,
    MultiplanQuestionTransitionRequest, MultiplanQueuedBuild, ProviderPrIdentity,
};
use shared_types::outbox::{OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState};
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::provider::{ProviderAccountListing, ProviderRepository};
use shared_types::pull_request_inbox::{PrInboxFilter, SavedPrInboxFilterInput};
use shared_types::pull_request_ipc::NormalizedPullRequest;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::saved_pr_view_ipc::{
    SavedPrViewInput, SavedPrViewMatchPreview, SavedPrViewOrigin,
};
use shared_types::stack::StackListing;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, Notify};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::multiplan::{
    analyse_multiplan_at_revision, delete_multiplan, multiplan_history, now_ms,
};
use workspace_runtime::multiplan_actions::{
    QuestionCommand, apply_question_command, create, goal_set, mark_read_now, window_set,
};
use workspace_runtime::multiplan_edit::{edit, registered_repository, undo};
use workspace_runtime::multiplan_imports::{
    add_providers, create_from_stack, current_analysis, nearby,
};
use workspace_runtime::multiplan_questions::{ask_question, set_agent_questions_enabled};
use workspace_runtime::open_reviews::OpenReviews;
use workspace_runtime::pull_request_offline::{
    OfflinePullRequestRef, OfflineRelease, OfflineReport, OfflineSelection,
    find_offline_repository, release_offline, repository_offline_selections, take_offline,
};
use workspace_runtime::pull_request_snapshot::list_pull_request_snapshots;
use workspace_runtime::pull_request_snapshot::open_pull_request_snapshot;
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult,
};
use workspace_runtime::pull_request_sync_coordinator::PullRequestSyncCoordinator;
use workspace_runtime::space_programmes::{SharedProgramme, shared_programmes};

use crate::copy;
use crate::messages::escape_control;
use crate::model::{
    OfflineMarks, RepositoryOfflineMarks, ReviewTarget, SavedSnapshot, SavedViewEntry,
    ShownAnalysis,
};
use crate::runtime::PullRequestTextAccess;
use crate::runtime::companion::CompanionRuntime;
use crate::runtime::{RepositoryRuntime, RuntimeFuture, SyncTick, TeamDocumentRuntime, run_on};

const POLL_RETRY_INITIAL_SECONDS: u64 = 5;
const POLL_RETRY_MAX_SECONDS: u64 = 60;
const POLL_RETRY_FACTOR: u32 = 2;
const SHARED_ANALYSIS_OPERATION: &str = "shared_programme_analysis";
const REFRESH_CHANNEL_CLOSED: &str = "pull request refresh channel closed";

pub const PROGRAMME_ANALYSIS_LIMIT: usize = 20;
pub const PROGRAMME_SUMMARY_RETRY_LIMIT: usize = 3;
pub const PROGRAMME_SUMMARY_RETRY_INTERVAL: Duration = Duration::from_secs(5);

pub struct ProgrammeList {
    pub multiplans: Vec<Multiplan>,
    pub shared: Result<Vec<Arc<SharedProgramme>>>,
}

pub type ProgrammeSummaries = (ProgrammeList, Vec<Result<MultiplanAnalysis>>);

async fn shared_in_spaces(store: &Arc<store::SqlStore>) -> Result<Vec<Arc<SharedProgramme>>> {
    let shared = shared_programmes(Arc::clone(store), Arc::new(local_key_vault())).await?;
    Ok(shared.into_iter().map(readable).map(Arc::new).collect())
}

fn readable(mut programme: SharedProgramme) -> SharedProgramme {
    let SharedProgramme { snapshot, authors, plans, .. } = &mut programme;
    let headings = [&mut snapshot.multiplan.title].into_iter().chain(&mut snapshot.multiplan.goal);
    let groups = snapshot.groups.iter_mut().map(|group| &mut group.label);
    let prs = snapshot.prs.iter_mut().flat_map(|pr| {
        let steps = pr.steps.iter_mut().map(|step| &mut step.label);
        [&mut pr.key, &mut pr.title, &mut pr.repository.owner, &mut pr.repository.name]
            .into_iter()
            .chain(steps)
    });
    let reporters = plans.values_mut().flat_map(|report| {
        let reporter = report.facts.as_mut().map(|facts| &mut facts.reporter);
        std::iter::once(&mut report.author).chain(reporter)
    });
    let labels = authors.iter_mut().chain(reporters).filter_map(|author| author.label.as_mut());
    for line in headings.chain(groups).chain(prs).chain(labels) {
        *line = escape_control(line);
    }
    programme
}

async fn programme_list(store: &Arc<store::SqlStore>) -> Result<ProgrammeList> {
    let multiplans = workspace_runtime::multiplan::list(store)?;
    Ok(ProgrammeList { multiplans, shared: shared_in_spaces(store).await })
}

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
    Repository(ProviderRepository),
}

impl OfflineSet {
    async fn resolve(
        self,
        environment: &ProviderEnvironment,
    ) -> (Vec<OfflineSelection>, Vec<Error>) {
        let targets = match self {
            Self::Selections(selections) => return (selections, Vec::new()),
            Self::Repository(repository) => return repository_set(environment, repository).await,
            Self::ReviewTargets(targets) => targets,
        };
        let mut selections = Vec::with_capacity(targets.len());
        let mut failed = Vec::new();
        for target in targets {
            match environment.provider().connected_account_id(&target.connection_id).await {
                Some(provider_account_id) => selections.push(OfflineSelection {
                    provider_account_id,
                    repository_remote_id: target.remote_id,
                    pull_request: OfflinePullRequestRef::Number(target.number),
                }),
                None => failed.push(Error::ProviderAccountNotConnected),
            }
        }
        (selections, failed)
    }
}

async fn repository_set(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
) -> (Vec<OfflineSelection>, Vec<Error>) {
    let Some(account) =
        environment.provider().connected_account_id(&repository.connection_id).await
    else {
        return (Vec::new(), vec![Error::ProviderAccountNotConnected]);
    };
    match repository_offline_selections(environment.store(), &account, &repository.remote_id).await
    {
        Ok(selections) => (selections, Vec::new()),
        Err(error) => (Vec::new(), vec![error]),
    }
}

pub fn provider_offline_syncer(
    scheduler: GitScheduler,
    environment: &ProviderEnvironment,
    open_reviews: Arc<OpenReviews>,
) -> Result<ProviderOfflineSyncer> {
    Ok(ProviderOfflineSyncer {
        scheduler,
        app_data_dir: workspace_runtime::app_data::app_data_dir()?,
        store: Arc::clone(environment.store()),
        provider: Arc::clone(environment.provider()),
        open_reviews,
    })
}

pub async fn take_offline_set(
    environment: &ProviderEnvironment,
    syncer: &ProviderOfflineSyncer,
    set: OfflineSet,
) -> Result<OfflineReport> {
    let (selections, unresolved) = set.resolve(environment).await;
    let mut report = if selections.is_empty() && !unresolved.is_empty() {
        OfflineReport {
            failed: Vec::new(),
            budget_failed: Vec::new(),
            mirror_failed: Vec::new(),
            fallback: Vec::new(),
        }
    } else {
        take_offline(environment.store(), syncer, selections, now_seconds()?).await?
    };
    report.failed.extend(unresolved);
    Ok(report)
}

pub async fn release_offline_set(
    environment: &ProviderEnvironment,
    set: OfflineSet,
) -> Result<OfflineRelease> {
    let (selections, unresolved) = set.resolve(environment).await;
    let mut release = if selections.is_empty() && !unresolved.is_empty() {
        OfflineRelease { released: 0, failed: Vec::new() }
    } else {
        release_offline(environment.store(), selections).await?
    };
    release.failed.extend(unresolved);
    Ok(release)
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
    team_documents: Arc<TeamDocumentRuntime>,
}

impl PullRequestRuntime {
    pub fn new(handle: Handle, environment: Arc<ProviderEnvironment>) -> Self {
        let (sink, changes) = PrInboxWatchSink::channel();
        let (events, refreshes) = unbounded_channel();
        let team_documents =
            Arc::new(TeamDocumentRuntime::new(handle.clone(), Arc::clone(environment.store())));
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
            team_documents,
        }
    }

    pub fn companion(&self) -> Result<CompanionRuntime> {
        Ok(CompanionRuntime::new(
            self.repositories()?,
            Arc::clone(&self.team_documents),
            Arc::clone(&self.environment),
        ))
    }

    pub fn viewer_teams(&self) -> RuntimeFuture<Vec<ConnectionViewerTeams>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_stored_viewer_teams(&environment).await })
    }

    pub fn team_documents(&self) -> &Arc<TeamDocumentRuntime> {
        &self.team_documents
    }

    pub fn sync_wake(&self) -> Arc<Notify> {
        self.environment.store().multiplan_changes()
    }

    pub fn wait_for_sync(&self) -> RuntimeFuture<()> {
        self.team_documents.wait_for_sync()
    }

    pub fn sync_tick(
        &self,
        programme: String,
        repository: PathBuf,
    ) -> Result<RuntimeFuture<SyncTick>> {
        let dashboard = Arc::clone(&self.repositories()?.session);
        Ok(self.team_documents.sync(programme, repository, dashboard))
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

    pub fn restore(&self) -> RuntimeFuture<Option<CredentialStoreUnavailableReason>> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            let restored = restore_dashboard_accounts(&environment, emitter).await?;
            environment.provider().forget_removed_copies().await?;
            Ok(match restored {
                ProviderRestoreOutcome::Restored(listing) => blocked_credential(&listing),
                ProviderRestoreOutcome::AlreadyClaimed => None,
            })
        })
    }

    pub fn load(
        &self,
        filter: PrInboxFilter,
        state: PrQueryState,
        retained: [usize; 2],
    ) -> RuntimeFuture<DashboardPullRequests> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            load_dashboard_pull_requests(&environment, &state, &filter, retained).await
        })
    }

    pub fn load_page(
        &self,
        filter: PrInboxFilter,
        state: PrQueryState,
        bucket: shared_types::pull_request_inbox::PrInboxBucket,
        offset: usize,
    ) -> RuntimeFuture<DashboardPullRequestGroup> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            load_dashboard_pull_request_page(&environment, &state, &filter, bucket, offset).await
        })
    }

    pub fn deferrals(&self) -> RuntimeFuture<Vec<PullRequestDeferral>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { list_deferrals(environment.store()).await })
    }

    pub fn last_defer_minutes(&self) -> RuntimeFuture<Option<u64>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { last_defer_minutes(environment.store()).await })
    }

    pub fn defer(
        &self,
        key: String,
        now_ms: i64,
        minutes: u64,
    ) -> RuntimeFuture<PullRequestDeferral> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            defer_pull_request(environment.store(), &key, now_ms, minutes).await
        })
    }

    pub fn undefer(&self, key: String) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { undefer_pull_request(environment.store(), &key).await })
    }

    pub fn pane_widths(&self) -> RuntimeFuture<Option<store::SavedPaneWidths>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { store::get_pull_request_panes(environment.store()) })
    }

    pub fn save_pane_widths(&self, widths: store::SavedPaneWidths) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(
            &self.handle,
            async move { store::put_pull_request_panes(environment.store(), &widths) },
        )
    }

    pub fn saved(&self) -> RuntimeFuture<SavedSnapshot> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_saved(environment.store()).await })
    }

    pub fn multiplans(&self) -> RuntimeFuture<ProgrammeList> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { programme_list(environment.store()).await })
    }

    pub fn shared_programmes(&self) -> RuntimeFuture<Vec<Arc<SharedProgramme>>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { shared_in_spaces(environment.store()).await })
    }

    pub fn shared_analysis(&self, shared: Arc<SharedProgramme>) -> RuntimeFuture<ShownAnalysis> {
        run_on(
            &self.handle,
            run_blocking(SHARED_ANALYSIS_OPERATION, move || shared.analysis().map(Into::into)),
        )
    }

    pub fn beside_shared(
        &self,
        own: MultiplanAnalysis,
        shared: Arc<SharedProgramme>,
    ) -> RuntimeFuture<ShownAnalysis> {
        run_on(
            &self.handle,
            run_blocking(SHARED_ANALYSIS_OPERATION, move || {
                let merged = Some(shared.beside(&own.snapshot)?);
                Ok(ShownAnalysis { own, merged })
            }),
        )
    }

    pub fn multiplan_summaries(&self) -> RuntimeFuture<ProgrammeSummaries> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let list = programme_list(environment.store()).await?;
            let mut analyses = Vec::new();
            for multiplan in list.multiplans.iter().take(PROGRAMME_ANALYSIS_LIMIT) {
                analyses.push(current_analysis(environment.store(), &multiplan.id, None).await);
            }
            Ok((list, analyses))
        })
    }

    pub fn multiplan_analysis(&self, id: String) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { current_analysis(environment.store(), &id, None).await })
    }

    pub fn delete_multiplan(&self, id: String) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { delete_multiplan(environment.store(), &id).await })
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
        run_on(&self.handle, async move {
            let remote_id = identity.repository_remote_id.clone();
            let resolved = resolve_provider_pull_request(&environment, identity).await?;
            Ok(ReviewTarget {
                connection_id: resolved.connection_id,
                remote_id,
                full_path: resolved.full_path,
                avatar_origin: AvatarOrigin::for_connection(resolved.kind, &resolved.web_url),
                reference_urls: Some(Arc::new(ReferenceUrls::new(
                    resolved.kind,
                    &resolved.web_url,
                ))),
                web_url: Some(resolved.web_url),
                can_write: None,
                provider_kind: Some(resolved.kind),
                number: resolved.number,
                title: resolved.title,
                state: None,
                summary: None,
                stack_designation: None,
                source: None,
                list: None,
            })
        })
    }

    pub fn notification_scan(&self) -> RuntimeFuture<PullRequestScan> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_pull_request_scan(&environment).await })
    }

    pub fn revalidate_pull_requests(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            revalidate_dashboard_pull_requests(&environment, emitter).await.map(|_| ())
        })
    }

    pub fn pushed_head(
        &self,
        common_directory: PathBuf,
        remote_name: String,
        head_oid: String,
        branch: String,
    ) -> RuntimeFuture<Option<PushedHead>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            pushed_head(environment.store(), &common_directory, &remote_name, head_oid, branch)
                .await
        })
    }

    pub fn head_checks(
        &self,
        head: HeadKey,
        cache: HeadCache,
    ) -> RuntimeFuture<(HeadCache, HeadState)> {
        let environment = Arc::clone(&self.environment);
        run_on(
            &self.handle,
            async move { read_head_checks(environment.provider(), &head, cache).await },
        )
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

    pub fn edit_multiplan(
        &self,
        id: String,
        edits: Vec<MultiplanEdit>,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            edit(environment.store(), &id, edits, revision, now_ms()?).await
        })
    }

    pub fn plan_multiplan_pr(
        &self,
        id: String,
        path: PathBuf,
        title: String,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let repository = registered_repository(environment.store(), &path).await?;
            let repository_id = repository.as_str().to_owned();
            let planned = MultiplanEdit::PlanPr { title, repository_id, branch: None };
            edit(environment.store(), &id, vec![planned], revision, now_ms()?).await
        })
    }

    pub fn undo_multiplan(&self, id: String, revision: i64) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            undo(environment.store(), &id, Some(revision), now_ms()?).await
        })
    }

    pub fn create_multiplan(&self, title: String) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { create(environment.store(), title, now_ms()?) })
    }

    pub fn take_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineReport> {
        let syncer = self.offline_syncer();
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { take_offline_set(&environment, &syncer?, set).await })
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
        run_on(&self.handle, async move { release_offline_set(&environment, set).await })
    }

    pub fn outbox_entries(
        &self,
        connection_id: String,
        repository_remote_id: String,
        number: u64,
    ) -> RuntimeFuture<Vec<OutboxEntry>> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            load_outbox_entries(&environment, &connection_id, &repository_remote_id, number).await
        })
    }

    pub fn resolve_outbox(
        &self,
        connection_id: String,
        repository_remote_id: String,
        operation: PullRequestSnapshotOperation,
    ) -> RuntimeFuture<OutboxEntry> {
        let environment = Arc::clone(&self.environment);
        let repositories = self.repositories().and_then(|repositories| {
            Ok((repositories.session.scheduler(), repositories.open_reviews()?))
        });
        run_on(&self.handle, async move {
            let (scheduler, open_reviews) = repositories?;
            resolve_outbox_operation(
                &environment,
                scheduler,
                open_reviews,
                &connection_id,
                &repository_remote_id,
                operation,
            )
            .await
        })
    }

    fn offline_syncer(&self) -> Result<ProviderOfflineSyncer> {
        let repositories = self.repositories()?;
        provider_offline_syncer(
            repositories.session.scheduler(),
            &self.environment,
            repositories.open_reviews()?,
        )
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

    pub fn multiplan_target_branch(&self, id: String, pr_key: String) -> RuntimeFuture<String> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            workspace_runtime::multiplan::build_target_branch(environment.store(), &id, &pr_key)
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

    pub fn set_multiplan_agent_questions_enabled(
        &self,
        id: String,
        enabled: bool,
        revision: i64,
    ) -> RuntimeFuture<MultiplanAnalysis> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let request = MultiplanAgentQuestionsRequest {
                multiplan_id: id.clone(),
                enabled,
                expected_revision: revision,
            };
            set_agent_questions_enabled(environment.store(), request, now_ms()?)?;
            current_analysis(environment.store(), &id, None).await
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

    pub fn pull_request_text_access(&self) -> PullRequestTextAccess {
        PullRequestTextAccess::new(self.handle.clone(), Arc::clone(&self.environment))
    }

    pub fn open_multiplan_pull_request(
        &self,
        id: String,
        pr_key: String,
        revision: i64,
        content_hash: String,
        draft: bool,
    ) -> RuntimeFuture<CreatedPullRequest> {
        match &self.repositories {
            Some(repositories) => {
                repositories.open_multiplan_pull_request(id, pr_key, revision, content_hash, draft)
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

pub async fn load_outbox_entries(
    environment: &ProviderEnvironment,
    connection_id: &str,
    repository_remote_id: &str,
    number: u64,
) -> Result<Vec<OutboxEntry>> {
    let account = connected_account(environment, connection_id).await?;
    let store = environment.store();
    let record = find_offline_repository(store, &account, repository_remote_id).await?;
    Ok(repository_outbox(store, &record)
        .await?
        .into_iter()
        .filter_map(|(entry_number, entry)| (entry_number == number).then_some(entry))
        .collect())
}

pub async fn sync_listed_pull_requests(
    sync: &Arc<PullRequestSyncCoordinator>,
    items: &[NormalizedPullRequest],
) -> Result<()> {
    sync.on_listed_page(items).await.map(drop)
}

pub async fn open_review_snapshot(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
) -> Result<PullRequestSnapshotKey> {
    let account = connected_account(environment, &repository.connection_id).await?;
    let store = environment.store();
    let record = find_offline_repository(store, &account, &repository.remote_id).await?;
    let key =
        PullRequestSnapshotKey { provider_repository_id: record.id.as_str().to_owned(), number };
    open_pull_request_snapshot(store, key.clone(), account, SystemClock.unix_seconds()?).await?;
    Ok(key)
}

pub async fn resolve_outbox_operation(
    environment: &ProviderEnvironment,
    scheduler: GitScheduler,
    open_reviews: Arc<OpenReviews>,
    connection_id: &str,
    repository_remote_id: &str,
    operation: PullRequestSnapshotOperation,
) -> Result<OutboxEntry> {
    let target = SnapshotServiceTarget {
        scheduler,
        app_data_dir: workspace_runtime::app_data::app_data_dir()?,
        store: Arc::clone(environment.store()),
        open_reviews,
    };
    let linked = linked_account(environment, connection_id, repository_remote_id).await?;
    match execute_snapshot_operation(target, &linked, None, SpendCaller::ManualRefresh, operation)
        .await?
    {
        PullRequestSnapshotResult::OutboxTransitioned(entry) => Ok(entry),
        _ => Err(Error::Validation { reason: copy::OUTBOX_RESULT_UNEXPECTED.to_owned() }),
    }
}

fn pull_request_number(number: i32) -> Result<u64> {
    u64::try_from(number)
        .map_err(|_| Error::Validation { reason: copy::REPO_PR_NUMBER_INVALID.to_owned() })
}

pub fn blocked_credential(
    listing: &ProviderAccountListing,
) -> Option<CredentialStoreUnavailableReason> {
    listing.unavailable.iter().find_map(|account| account.credential_store_reason)
}

pub(crate) async fn connected_account(
    environment: &ProviderEnvironment,
    connection_id: &str,
) -> Result<String> {
    environment
        .provider()
        .connected_account_id(connection_id)
        .await
        .ok_or(Error::ProviderAccountNotConnected)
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
    linked_account_for_repository(store, environment.provider(), &provider_account_id, repository)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_ACCOUNT_TABLE,
            detail: copy::OUTBOX_PROFILE_MISSING.to_owned(),
        })
}

async fn repository_outbox(
    store: &store::SqlStore,
    repository: &store::ProviderRepositoryRecord,
) -> Result<Vec<(u64, OutboxEntry)>> {
    store
        .list_repository_outbox(repository.id.clone())
        .await?
        .into_iter()
        .map(|(number, entry)| Ok((pull_request_number(number)?, entry)))
        .collect()
}

fn review_in_flight(entry: &OutboxEntry) -> bool {
    match entry.operation {
        OutboxOperation::Review(_) => matches!(
            entry.state,
            OutboxState::Queued | OutboxState::Sending | OutboxState::Uncertain
        ),
        OutboxOperation::ReviewDraft { .. } => {
            matches!(entry.state, OutboxState::Sending | OutboxState::Uncertain)
        }
        _ => false,
    }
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
        for (number, entry) in repository_outbox(store, &record).await? {
            let reviewing = review_in_flight(&entry);
            if reviewing {
                marks.entry(number).or_default().reviewing = true;
            }
            match entry.state {
                OutboxState::Queued if !reviewing => marks.entry(number).or_default().queued += 1,
                OutboxState::Conflict(reason) if reason != OutboxConflictReason::Discarded => {
                    marks.entry(number).or_default().conflicts += 1;
                }
                OutboxState::Queued
                | OutboxState::Sending
                | OutboxState::Uncertain
                | OutboxState::Conflict(_)
                | OutboxState::Sent => {}
            }
        }
        repository_marks.entry(connection_id).or_default().insert(remote_id, marks);
    }
    Ok(repository_marks)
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
                    .await;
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
