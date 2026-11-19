use std::sync::Arc;

use providers::contract::{
    identity,
    time::{Clock, SystemClock},
};
use providers::review_capture::{
    ProviderReviewCapture as CapturedReview, ReviewCaptureOutcome, ReviewCaptureRefusal,
    ReviewInventoryTruncation,
};
use providers::review_repository::{CachedReviewRepository, ReviewRepositoryIdentity};
use review_analysis::{
    ProviderReviewCapture, ReviewAnalysisCallbacks, ReviewAnalysisPhaseDurations,
    ReviewOrderRuleInput, reconcile_review_capture,
};
use shared_errors::{
    Error, ReviewCaptureRejection, ReviewOrderRuleSource, ReviewRepositoryRejection,
};
use shared_types::{
    DiffFile, ImageBlobRead, InboxRanking, JobId, MAX_REVIEW_NODE_EXPANSION_BATCH, ReviewAnalysis,
    ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisScope, ReviewAnalysisStage,
    ReviewDensity, ReviewNodeExpansion, ReviewNodeId, ReviewOrderRuleTable, ReviewOrderRules,
    ReviewRepositoryPhase, ReviewRepositoryProgress, SetReviewDensityRequest,
    SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest, WorkspaceReview,
};
use tauri::{State, ipc::Channel};

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::blocking_ipc;
use crate::ipc::dispatch::managed_review::{
    RemoteEntry, ReviewCommitFetch, list_remotes, managed_request, missing_review_commits,
};
use crate::ipc::dispatch::{
    GitOperationKind, RepositoryCredentials, run_repository_operation,
    run_repository_review_commit_fetch, scheduler,
};
use crate::provider_commands::ProviderService;
use crate::review_repository::{
    ResolvedReviewRepository, ReviewRepositoryService, linked_repository, managed_identity,
    progress as send_review_progress, refused as repository_refused,
};
use gitvane_core::review_hotspots::ReviewHotspotWindow;
use workspace_runtime::review_inventory::{
    ReviewInventoryFence, ReviewInventorySelection, ReviewInventorySnapshot,
    select_review_inventory,
};
use workspace_runtime::review_precompute::{
    ReviewPrecomputeCancellation, ReviewPrecomputeProgressSink, ReviewPrecomputeQueue,
};

const REVIEW_NUMBER_OUT_OF_RANGE: &str = "Review pull request number is out of range";
const REVIEW_REMOTE_UNRESOLVED: &str =
    "No git remote in this repository matches the review provider repository";
const REVIEW_COMMITS_UNAVAILABLE: &str =
    "The review commits are not available from the provider remote";
const REVIEW_CACHE_HEAL_RETRIES: usize = 1;
const REVIEW_ANALYSIS_PHASE_DURATIONS_PREFIX: &str = "review analysis phase durations";
const DEPENDENCY_REVISION_MISMATCH: &str =
    "Dependency analysis revisions do not match the current review";
const REVIEW_IMAGE_REVISION_MISMATCH: &str =
    "Image preview revisions do not match the current review";
const REVIEW_IMAGE_PATH_UNAVAILABLE: &str = "Image preview repository path is unavailable";

fn log_review_analysis_phase_durations(durations: &ReviewAnalysisPhaseDurations) {
    tracing::info!(
        "{REVIEW_ANALYSIS_PHASE_DURATIONS_PREFIX}: setup_ms={} authoritative_diff_ms={} \
         file_build_ms={} relation_graph_ms={} stack_grouping_ms={} node_ordering_ms={} \
         validation_ms={}",
        durations.setup.as_millis(),
        durations.authoritative_diff.as_millis(),
        durations.file_build.as_millis(),
        durations.relation_graph.as_millis(),
        durations.stack_grouping.as_millis(),
        durations.node_ordering.as_millis(),
        durations.validation.as_millis(),
    );
}

fn send_analysis_progress(
    channel: &Channel<ReviewRepositoryProgress>,
    files_done: u32,
    files_total: u32,
    stacks_done: Option<u32>,
    stacks_total: Option<u32>,
    stacks_persisted: Option<u32>,
) -> Result<(), IpcError> {
    channel
        .send(ReviewRepositoryProgress {
            phase: ReviewRepositoryPhase::Analyzing,
            stage: Some(ReviewAnalysisStage::ProcessingFiles),
            files_done: Some(files_done),
            files_total: Some(files_total),
            stacks_done,
            stacks_total,
            stacks_persisted,
        })
        .map_err(|_| IpcError::from(repository_refused(ReviewRepositoryRejection::Interrupted)))
}

struct ResolvedReviewTarget {
    account: store::ProviderAccountRecord,
    repository: store::ProviderRepositoryRecord,
    pull_request: store::PullRequestRecord,
    repository_access: Option<Arc<ResolvedReviewRepository>>,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn rejected(reason: ReviewCaptureRejection) -> Error {
    Error::ReviewCapture { reason }
}

fn current_time() -> Result<i64, Error> {
    let clock = SystemClock;
    clock.unix_seconds()
}

fn selector(target: &ResolvedReviewTarget) -> store::ReviewPublicationSelector {
    store::ReviewPublicationSelector {
        provider_account_id: target.account.id.as_str().to_string(),
        provider_repository_id: target.repository.id.as_str().to_string(),
        pull_request_id: target.pull_request.id.as_str().to_string(),
    }
}

async fn stored_review_order_rules(
    store: &Arc<store::SqlStore>,
) -> Result<ReviewOrderRules, IpcError> {
    let store = Arc::clone(store);
    match blocking_ipc(move || store::get_app_settings(store.as_ref())).await? {
        Some(settings) => Ok(settings.review_order),
        None => Ok(ReviewOrderRules::default()),
    }
}

async fn review_order_table_for(
    target: &ResolvedReviewTarget,
    store: &Arc<store::SqlStore>,
) -> Result<(ReviewOrderRuleTable, ReviewOrderRuleSource), IpcError> {
    let stored = stored_review_order_rules(store).await?;
    let (table, source) = stored.resolve(&target.repository.remote_repository_id);
    Ok((table.clone(), source))
}

async fn resolve_review_target(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<ResolvedReviewTarget, IpcError> {
    let (account, repository, pull_request) =
        gitvane_core::review_analysis::resolve_review_record(review, store, provider)
            .await
            .map_err(IpcError::from)?;
    let repository_access = linked_repository(store, &repository.id).await?.map(Arc::new);
    Ok(ResolvedReviewTarget { account, repository, pull_request, repository_access })
}

pub(crate) async fn resolve_review_pull_request_id_impl(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<String, IpcError> {
    gitvane_core::review_analysis::resolve_review_pull_request_id(review, store, provider)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_review_pull_request_id(
    review: WorkspaceReview,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<String, IpcError> {
    resolve_review_pull_request_id_impl(&review, store.inner(), &provider).await
}

fn repository_access(
    target: &ResolvedReviewTarget,
) -> Result<&Arc<ResolvedReviewRepository>, IpcError> {
    target
        .repository_access
        .as_ref()
        .ok_or_else(|| IpcError::from(repository_refused(ReviewRepositoryRejection::MissingCommit)))
}

fn cached_scope(target: &ResolvedReviewTarget) -> Result<ReviewAnalysisScope, IpcError> {
    let base = target.pull_request.base_oid.as_ref().ok_or_else(|| {
        IpcError::from(repository_refused(ReviewRepositoryRejection::MissingCommit))
    })?;
    Ok(ReviewAnalysisScope {
        provider_kind: match target.account.provider_kind {
            store::StoredProviderKind::GitHub => shared_types::provider::ProviderKind::GitHub,
            store::StoredProviderKind::GitLab => shared_types::provider::ProviderKind::GitLab,
        },
        provider_account_id: target.account.id.as_str().to_owned(),
        provider_repository_id: target.repository.id.as_str().to_owned(),
        pull_request_id: target.pull_request.id.as_str().to_owned(),
        base_oid: base.as_str().to_owned(),
        head_oid: target.pull_request.head_oid.as_str().to_owned(),
    })
}

pub(crate) async fn dependency_repository(
    review: &WorkspaceReview,
    dependency_scope: &shared_types::DependencyAnalysisScope,
    store: &store::SqlStore,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<Arc<ResolvedReviewRepository>, IpcError> {
    let mut target = resolve_review_target(review, store, provider).await?;
    crate::ipc::dispatch::dependency_insights::validate_review_revisions(dependency_scope)
        .map_err(IpcError::from)?;
    let review_scope = cached_scope(&target)?;
    if dependency_scope.head_revision != review_scope.head_oid
        || dependency_scope.base_revision.as_deref() != Some(review_scope.base_oid.as_str())
    {
        return Err(IpcError::from(invalid(DEPENDENCY_REVISION_MISMATCH)));
    }
    if target.repository_access.is_none() {
        let connection = provider
            .review_capture_connection(&review.connection_id)
            .await
            .map_err(IpcError::from)?;
        prepare_repository(&mut target, &connection, review_scope, service, None, None).await?;
    }
    let repository = Arc::clone(repository_access(&target)?);
    revalidate_repository(review, &target, store, provider).await?;
    Ok(repository)
}

async fn prepare_repository(
    target: &mut ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
    scope: ReviewAnalysisScope,
    service: &ReviewRepositoryService,
    progress: Option<&Channel<ReviewRepositoryProgress>>,
    cancellation: Option<&ReviewPrecomputeCancellation>,
) -> Result<(), IpcError> {
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    if target.repository_access.is_some() {
        return Ok(());
    }
    if let Some(progress) = progress {
        send_review_progress(progress, ReviewRepositoryPhase::PreparingRepository)?;
    }
    let identity = managed_identity(connection, &target.account, &target.repository)
        .map_err(IpcError::from)?;
    let number = u64::try_from(target.pull_request.number)
        .map_err(|_| IpcError::from(invalid(REVIEW_NUMBER_OUT_OF_RANGE)))?;
    let request = managed_request(&identity, &scope, number).map_err(IpcError::from)?;
    if let Some(repository) = service.find(request.clone(), scope.clone()).await? {
        target.repository_access = Some(Arc::new(repository));
        return Ok(());
    }
    let login = target.account.login.as_deref().ok_or_else(|| {
        IpcError::from(repository_refused(ReviewRepositoryRejection::CredentialUnavailable))
    })?;
    let credentials = connection
        .adapter
        .review_repository_credentials(&identity, login)
        .await
        .map_err(IpcError::from)?;
    let repository = service.prepare(request, scope, Arc::new(credentials), cancellation).await?;
    target.repository_access = Some(Arc::new(repository));
    Ok(())
}

async fn revalidate_repository(
    review: &WorkspaceReview,
    target: &ResolvedReviewTarget,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<(), IpcError> {
    require_current_connection_ownership(provider, &review.connection_id, target).await?;
    provider
        .require_connection_registered_account(&review.connection_id, &target.account.id)
        .await
        .map_err(IpcError::from)?;
    let current = resolve_review_target(review, store, provider).await?;
    require_stable_review_identity(target, &current).map_err(IpcError::from)?;
    let access = repository_access(target)?;
    let same = match (access.as_ref(), current.repository_access.as_ref()) {
        (ResolvedReviewRepository::Linked { .. }, Some(linked)) => access.same_identity(linked),
        (ResolvedReviewRepository::Managed { .. }, None) => {
            target.repository == current.repository && target.account == current.account
        }
        _ => false,
    };
    if !same
        || target.pull_request.head_oid != current.pull_request.head_oid
        || target.pull_request.base_oid != current.pull_request.base_oid
    {
        return Err(IpcError::from(repository_refused(
            ReviewRepositoryRejection::IdentityMismatch,
        )));
    }
    access.validate(&cached_scope(target)?).await
}

async fn require_current_connection_ownership(
    provider: &ProviderService,
    connection_id: &str,
    target: &ResolvedReviewTarget,
) -> Result<(), IpcError> {
    let current = provider
        .connected_account_identity_from_connection(connection_id)
        .await
        .map_err(IpcError::from)?;
    if current.provider_kind != target.account.provider_kind
        || current.deployment != target.account.deployment
        || current.host != target.account.host
        || current.remote_account_id != target.account.remote_account_id
    {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::ConnectionAccountChanged)));
    }
    Ok(())
}

fn require_captured_target(
    target: &ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
    captured: &CapturedReview,
) -> Result<(), Error> {
    require_captured_identity(target, connection, captured)?;
    if captured.before.head_oid != target.pull_request.head_oid.as_str() {
        return Err(rejected(ReviewCaptureRejection::HeadMoved));
    }
    Ok(())
}

fn require_captured_identity(
    target: &ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
    captured: &CapturedReview,
) -> Result<(), Error> {
    let scope = connection.adapter.scope();
    if captured.identity.provider_kind != scope.instance().kind() {
        return Err(rejected(ReviewCaptureRejection::ProviderKindMismatch));
    }
    if captured.identity.account_scope != *scope {
        return Err(rejected(ReviewCaptureRejection::AccountScopeMismatch));
    }
    if captured.identity.target_repository_id.as_str() != target.repository.remote_repository_id {
        return Err(rejected(ReviewCaptureRejection::RepositoryMismatch));
    }
    if captured.identity.change_request_id != target.pull_request.remote_pull_request_id {
        return Err(rejected(ReviewCaptureRejection::ChangeRequestMismatch));
    }
    let number = u64::try_from(target.pull_request.number)
        .map_err(|_| rejected(ReviewCaptureRejection::NumberOutOfRange))?;
    if captured.identity.number != number {
        return Err(rejected(ReviewCaptureRejection::NumberMismatch));
    }
    if captured.before.target_repository_id != captured.identity.target_repository_id {
        return Err(rejected(ReviewCaptureRejection::BeforeFenceRepositoryMismatch));
    }
    if captured.after.target_repository_id != captured.identity.target_repository_id {
        return Err(rejected(ReviewCaptureRejection::AfterFenceRepositoryMismatch));
    }
    if captured.before != captured.after {
        return Err(rejected(ReviewCaptureRejection::FenceChangedDuringCapture));
    }
    Ok(())
}

fn captured_review(
    target: &ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
    captured: CapturedReview,
    prefer_local: bool,
) -> Result<(ProviderReviewCapture, store::ReviewComparisonCapture), Error> {
    require_captured_target(target, connection, &captured)?;
    gitvane_core::review_analysis_start::map_review_capture(
        &captured,
        target.account.id.as_str(),
        target.repository.id.as_str(),
        target.pull_request.id.as_str(),
        prefer_local,
        current_time()?,
    )
}

fn refusal_rejection(refusal: &ReviewCaptureRefusal) -> ReviewCaptureRejection {
    match refusal {
        ReviewCaptureRefusal::CandidateBaseUnavailable => {
            ReviewCaptureRejection::CandidateBaseUnavailable
        }
        ReviewCaptureRefusal::GitlabDiffBaseUnavailable => {
            ReviewCaptureRejection::GitlabDiffBaseUnavailable
        }
        ReviewCaptureRefusal::ChangedDuringCapture { .. } => {
            ReviewCaptureRejection::FenceChangedDuringCapture
        }
        ReviewCaptureRefusal::DuplicatePath { .. } => ReviewCaptureRejection::DuplicatePath,
        ReviewCaptureRefusal::InventoryTruncated(truncation) => match truncation {
            ReviewInventoryTruncation::ProviderTruncated => {
                ReviewCaptureRejection::InventoryProviderTruncated
            }
            ReviewInventoryTruncation::LocalInventorySelected => {
                ReviewCaptureRejection::LocalRepositoryRequired
            }
            ReviewInventoryTruncation::ProtocolBytesExceeded => {
                ReviewCaptureRejection::InventoryProtocolBytesExceeded
            }
            ReviewInventoryTruncation::RepeatedCursor => {
                ReviewCaptureRejection::InventoryCursorRepeated
            }
            ReviewInventoryTruncation::ExpectedCountMismatch => {
                ReviewCaptureRejection::InventoryCountMismatch
            }
        },
    }
}

fn accepted_capture(outcome: ReviewCaptureOutcome) -> Result<CapturedReview, Error> {
    match outcome {
        ReviewCaptureOutcome::Captured(captured) => Ok(*captured),
        ReviewCaptureOutcome::Refused(refusal) => Err(rejected(refusal_rejection(&refusal))),
    }
}

struct ReviewPublicationContext<'a> {
    review: &'a WorkspaceReview,
    store: &'a Arc<store::SqlStore>,
    provider: &'a ProviderService,
    prefer_local: bool,
}

struct CapturedReviewPublication<'a> {
    target: &'a ResolvedReviewTarget,
    baseline: store::ReviewPublicationBaseline,
    connection: Arc<crate::provider_commands::Connection>,
    captured: CapturedReview,
    table: &'a ReviewOrderRuleTable,
    table_source: &'a ReviewOrderRuleSource,
    publication: ReviewPublicationContext<'a>,
    progress: &'a Channel<ReviewRepositoryProgress>,
    cancellation: Option<&'a ReviewPrecomputeCancellation>,
}

async fn complete_captured_review_publication(
    store: &store::SqlStore,
    access: &ResolvedReviewRepository,
    scope: ReviewAnalysisScope,
    generation: String,
    comparison: store::ReviewComparisonCapture,
) -> Result<(), IpcError> {
    store
        .complete_review_analysis_publication(scope, generation, comparison, access.expected_link())
        .await
        .map_err(IpcError::from)
}

async fn publish_captured_review(
    request: CapturedReviewPublication<'_>,
) -> Result<ReviewAnalysisScope, IpcError> {
    let CapturedReviewPublication {
        target,
        baseline,
        connection,
        captured,
        table,
        table_source,
        publication,
        progress,
        cancellation,
    } = request;
    let (capture, comparison) =
        captured_review(target, &connection, captured, publication.prefer_local)
            .map_err(IpcError::from)?;
    let access = repository_access(target)?;
    let workdir = access.path_string().map_err(IpcError::from)?;
    let table = table.clone();
    let table_source = table_source.clone();
    let analysis_progress = progress.clone();
    let publication_store = Arc::clone(publication.store);
    let handle = tokio::runtime::Handle::current();
    let saved_at = current_time().map_err(IpcError::from)?;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    revalidate_repository(publication.review, target, publication.store, publication.provider)
        .await?;
    let worker_cancellation = cancellation.cloned();
    let mut completed_comparison = comparison.clone();
    let analysis_request = (
        capture.scope.clone(),
        capture.candidate_base_oid.clone(),
        table.digest(),
        capture
            .files
            .iter()
            .map(|file| (file.path.clone(), file.previous_path.clone()))
            .collect::<Vec<_>>(),
    );
    let (scope, generation, reconciliation_digest) = access
        .run(&analysis_request, move |_| -> shared_errors::Result<_> {
            if let Some(cancellation) = &worker_cancellation {
                cancellation.checkpoint()?;
            }
            let reconciled = reconcile_review_capture(&workdir, capture)?;
            let inventory = reconciled.inventory;
            let local_evidence = reconciled.local_evidence;
            let mut comparison = comparison;
            comparison.reconciliation_digest = reconciled.proof.digest;
            let persisted = std::cell::Cell::new(0_u32);
            let mut report = |files_done: usize,
                              files_total: usize,
                              stacks_done: Option<usize>,
                              stacks_total: Option<usize>| {
                if let Some(cancellation) = &worker_cancellation {
                    cancellation.checkpoint()?;
                }
                let files_done = u32::try_from(files_done)
                    .map_err(|_| invalid("review file count exceeds progress range"))?;
                let files_total = u32::try_from(files_total)
                    .map_err(|_| invalid("review file count exceeds progress range"))?;
                let stacks_done = stacks_done
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| invalid("review stack count exceeds progress range"))?;
                let stacks_total = stacks_total
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| invalid("review stack count exceeds progress range"))?;
                analysis_progress
                    .send(ReviewRepositoryProgress {
                        phase: ReviewRepositoryPhase::Analyzing,
                        stage: Some(if stacks_done.is_some() {
                            ReviewAnalysisStage::BuildingStacks
                        } else if files_done == files_total {
                            ReviewAnalysisStage::Grouping
                        } else {
                            ReviewAnalysisStage::ProcessingFiles
                        }),
                        files_done: Some(files_done),
                        files_total: Some(files_total),
                        stacks_done,
                        stacks_total,
                        stacks_persisted: Some(persisted.get()),
                    })
                    .map_err(|error| Error::Ipc { detail: error.to_string() })
            };
            let mut generation = None;
            let begin_store = Arc::clone(&publication_store);
            let begin_handle = handle.clone();
            let mut begin =
                |partition: &ReviewAnalysis| {
                    if let Some(cancellation) = &worker_cancellation {
                        cancellation.checkpoint()?;
                    }
                    let manifest =
                        begin_handle.block_on(begin_store.begin_review_analysis_publication(
                            baseline.clone(),
                            partition.clone(),
                            inventory.clone(),
                            comparison.clone(),
                            saved_at,
                        ))?;
                    generation = Some(manifest.generation.clone());
                    analysis_progress
                        .send(ReviewRepositoryProgress {
                            phase: ReviewRepositoryPhase::Analyzing,
                            stage: Some(ReviewAnalysisStage::BuildingStacks),
                            files_done: Some(u32::try_from(inventory.files.len()).map_err(
                                |_| invalid("review file count exceeds progress range"),
                            )?),
                            files_total: Some(u32::try_from(inventory.files.len()).map_err(
                                |_| invalid("review file count exceeds progress range"),
                            )?),
                            stacks_done: Some(0),
                            stacks_total: Some(u32::try_from(manifest.stack_ids.len()).map_err(
                                |_| invalid("review stack count exceeds progress range"),
                            )?),
                            stacks_persisted: Some(0),
                        })
                        .map_err(|error| Error::Ipc { detail: error.to_string() })?;
                    Ok(manifest.generation)
                };
            let publish_store = Arc::clone(&publication_store);
            let publish_handle = handle.clone();
            let publish_progress = analysis_progress.clone();
            let mut publish = |page: shared_types::ReviewAnalysisPage| {
                if let Some(cancellation) = &worker_cancellation {
                    cancellation.checkpoint()?;
                }
                let scope = inventory.scope.clone();
                let file_count = u32::try_from(inventory.files.len())
                    .map_err(|_| invalid("review file count exceeds progress range"))?;
                let published = publish_handle
                    .block_on(publish_store.publish_review_analysis_stack(scope, page))?;
                let stack_count = u32::try_from(published.stack_ids.len())
                    .map_err(|_| invalid("review stack count exceeds progress range"))?;
                let pending = u32::try_from(published.pending_stack_ids.len())
                    .map_err(|_| invalid("review pending stack count exceeds progress range"))?;
                let completed = stack_count
                    .checked_sub(pending)
                    .ok_or_else(|| invalid("review pending stack count is invalid"))?;
                persisted.set(completed);
                publish_progress
                    .send(ReviewRepositoryProgress {
                        phase: ReviewRepositoryPhase::Analyzing,
                        stage: Some(ReviewAnalysisStage::Saving),
                        files_done: Some(file_count),
                        files_total: Some(file_count),
                        stacks_done: Some(completed),
                        stacks_total: Some(stack_count),
                        stacks_persisted: Some(completed),
                    })
                    .map_err(|error| Error::Ipc { detail: error.to_string() })
            };
            let (analysis, durations) =
                gitvane_core::review_hotspots::analyze_with_repository_hotspots(
                    &workdir,
                    &inventory,
                    ReviewOrderRuleInput { table: &table, source: &table_source },
                    ReviewHotspotWindow {
                        analyzed_at: saved_at,
                        checkpoint: &|| {
                            if let Some(cancellation) = &worker_cancellation {
                                cancellation.checkpoint()?;
                            }
                            Ok(())
                        },
                    },
                    local_evidence,
                    ReviewAnalysisCallbacks {
                        progress: &mut report,
                        begin: &mut begin,
                        publish: &mut publish,
                    },
                )?;
            if let Some(cancellation) = &worker_cancellation {
                cancellation.checkpoint()?;
            }
            log_review_analysis_phase_durations(&durations);
            let generation = generation
                .ok_or_else(|| invalid("review analysis publication generation is missing"))?;
            Ok((analysis.scope, generation, comparison.reconciliation_digest))
        })
        .await?;
    completed_comparison.reconciliation_digest = reconciliation_digest;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    revalidate_repository(publication.review, target, publication.store, publication.provider)
        .await?;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    complete_captured_review_publication(
        publication.store,
        access,
        scope.clone(),
        generation,
        completed_comparison,
    )
    .await?;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    Ok(scope)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewCacheDecision {
    Analyze,
    Heal,
    Refuse,
}

pub(crate) fn review_cache_decision(
    cached_head: &str,
    cached_base: Option<&str>,
    captured_head: &str,
    captured_base: &str,
    retries: usize,
) -> ReviewCacheDecision {
    if cached_head == captured_head && cached_base == Some(captured_base) {
        return ReviewCacheDecision::Analyze;
    }
    if retries >= REVIEW_CACHE_HEAL_RETRIES {
        return ReviewCacheDecision::Refuse;
    }
    ReviewCacheDecision::Heal
}

fn healed_fence_settled(
    target: &ResolvedReviewTarget,
    head: &store::CommitOid,
    base: &store::CommitOid,
) -> bool {
    target.pull_request.head_oid == *head && target.pull_request.base_oid.as_ref() == Some(base)
}

fn captured_fence_oids(
    captured: &CapturedReview,
) -> Result<(store::CommitOid, store::CommitOid), Error> {
    let head = store::CommitOid::parse(&captured.before.head_oid)?;
    let base = store::CommitOid::parse(&captured.before.target_tip)?;
    Ok((head, base))
}

fn require_stable_review_identity(
    previous: &ResolvedReviewTarget,
    current: &ResolvedReviewTarget,
) -> Result<(), Error> {
    if previous.account.id != current.account.id {
        return Err(rejected(ReviewCaptureRejection::ConnectionAccountChanged));
    }
    if previous.repository.id != current.repository.id {
        return Err(rejected(ReviewCaptureRejection::RepositoryMismatch));
    }
    if previous.pull_request.id != current.pull_request.id {
        return Err(rejected(ReviewCaptureRejection::ChangeRequestMismatch));
    }
    Ok(())
}

async fn heal_cached_review_target(
    review: &WorkspaceReview,
    target: ResolvedReviewTarget,
    head: store::CommitOid,
    base: store::CommitOid,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<ResolvedReviewTarget, IpcError> {
    let mut record = target.pull_request.clone();
    record.head_oid = head;
    record.base_oid = Some(base);
    record.fetched_at = current_time().map_err(IpcError::from)?;
    store.upsert_pull_request(record).await.map_err(IpcError::from)?;
    let healed = resolve_review_target(review, store, provider).await?;
    require_stable_review_identity(&target, &healed).map_err(IpcError::from)?;
    let same_repository = match (&target.repository_access, &healed.repository_access) {
        (Some(previous), Some(current)) => previous.same_identity(current),
        (None, None) => true,
        _ => false,
    };
    if !same_repository {
        return Err(IpcError::from(repository_refused(
            ReviewRepositoryRejection::IdentityMismatch,
        )));
    }
    Ok(healed)
}

fn provider_remote_name(
    remotes: &[RemoteEntry],
    host: &str,
    full_path: &str,
) -> Result<Option<String>, Error> {
    let mut invalid_remote = None;
    for entry in remotes {
        let identity = match providers::parse_remote_repository_identity(&entry.sanitized_url) {
            Ok(identity) => identity,
            Err(error) => {
                if invalid_remote.is_none() {
                    invalid_remote = Some(invalid(format!(
                        "review remote '{}' has an invalid URL: {error}",
                        entry.name
                    )));
                }
                continue;
            }
        };
        if remote_names_repository(&identity, host, full_path) {
            return Ok(Some(entry.name.clone()));
        }
    }
    if let Some(error) = invalid_remote {
        return Err(error);
    }
    Ok(None)
}

fn remote_names_repository(
    identity: &providers::RemoteRepositoryIdentity,
    host: &str,
    full_path: &str,
) -> bool {
    identity.host().eq_ignore_ascii_case(host)
        && identity.full_path().eq_ignore_ascii_case(full_path)
}

async fn review_remote_name(
    target: &ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
) -> Result<String, IpcError> {
    let listing_path = repository_access(target)?.path_string().map_err(IpcError::from)?;
    let remotes = run_repository_operation(
        repository_access(target)?.path_string().map_err(IpcError::from)?,
        GitOperationKind::Read,
        move || list_remotes(&listing_path),
    )
    .await?;
    let host = connection.adapter.scope().instance().web_origin().host().to_string();
    provider_remote_name(&remotes, &host, &target.repository.full_path)
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::from(invalid(REVIEW_REMOTE_UNRESOLVED)))
}

async fn require_review_commits_present(
    target: &ResolvedReviewTarget,
    connection: &crate::provider_commands::Connection,
    number: u64,
    captured: &CapturedReview,
    credentials: &Arc<dyn RepositoryCredentials>,
) -> Result<(), IpcError> {
    let commit_oids = vec![
        store::CommitOid::parse(&captured.comparison_candidate.oid)
            .map_err(IpcError::from)?
            .as_str()
            .to_string(),
        store::CommitOid::parse(&captured.before.head_oid)
            .map_err(IpcError::from)?
            .as_str()
            .to_string(),
    ];
    let access = repository_access(target)?;
    if matches!(access.as_ref(), ResolvedReviewRepository::Managed { .. }) {
        return access.validate(&cached_scope(target)?).await;
    }
    let probe_path = access.path_string().map_err(IpcError::from)?;
    let probe = commit_oids.clone();
    let missing = run_repository_operation(
        repository_access(target)?.path_string().map_err(IpcError::from)?,
        GitOperationKind::Read,
        move || missing_review_commits(&probe_path, &probe),
    )
    .await?;
    if missing.is_empty() {
        return Ok(());
    }
    let request = ReviewCommitFetch {
        remote_name: review_remote_name(target, connection).await?,
        source_ref: providers::review_capture::change_request_head_ref(
            connection.adapter.scope().instance().kind(),
            number,
        ),
        commit_oids,
    };
    let outstanding = run_repository_review_commit_fetch(
        access.path_string().map_err(IpcError::from)?,
        request,
        Arc::clone(credentials),
    )
    .await?;
    if outstanding.is_empty() {
        return Ok(());
    }
    Err(IpcError::from(invalid(REVIEW_COMMITS_UNAVAILABLE)))
}

async fn run_review_analysis(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    credentials: &Arc<dyn RepositoryCredentials>,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
    cancellation: Option<&ReviewPrecomputeCancellation>,
) -> Result<ReviewAnalysisScope, IpcError> {
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    send_review_progress(progress, ReviewRepositoryPhase::Resolving)?;
    let mut target = resolve_review_target(&review, store, provider).await?;
    let connection =
        provider.review_capture_connection(&review.connection_id).await.map_err(IpcError::from)?;
    require_current_connection_ownership(provider, &review.connection_id, &target).await?;
    let (table, table_source) = review_order_table_for(&target, store).await?;
    let repository = identity::RepositoryIdentity::new(
        connection.adapter.scope().clone(),
        identity::RemoteRepositoryId::new(&target.repository.remote_repository_id)
            .map_err(IpcError::from)?,
        identity::RepositoryLocator::parse(&target.repository.full_path).map_err(IpcError::from)?,
    );
    let mut retries = 0usize;
    let captured = loop {
        let capture = connection.adapter.capture_review_inventory(&repository, review.number);
        let outcome = if let Some(cancellation) = cancellation {
            cancellation.race(capture).await.map_err(IpcError::from)?
        } else {
            capture.await
        }
        .map_err(IpcError::from)?;
        if let Some(cancellation) = cancellation {
            cancellation.checkpoint().map_err(IpcError::from)?;
        }
        let captured = accepted_capture(outcome).map_err(IpcError::from)?;
        require_captured_identity(&target, &connection, &captured).map_err(IpcError::from)?;
        let (head, base) = captured_fence_oids(&captured).map_err(IpcError::from)?;
        match review_cache_decision(
            target.pull_request.head_oid.as_str(),
            target.pull_request.base_oid.as_ref().map(store::CommitOid::as_str),
            head.as_str(),
            base.as_str(),
            retries,
        ) {
            ReviewCacheDecision::Analyze => break captured,
            ReviewCacheDecision::Refuse => {
                return Err(IpcError::from(rejected(ReviewCaptureRejection::HeadMoved)));
            }
            ReviewCacheDecision::Heal => {
                target = heal_cached_review_target(
                    &review,
                    target,
                    head.clone(),
                    base.clone(),
                    store,
                    provider,
                )
                .await?;
                if healed_fence_settled(&target, &head, &base) {
                    break captured;
                }
                retries += 1;
            }
        }
    };
    let linked_path = target
        .repository_access
        .as_ref()
        .map(|access| access.path_string())
        .transpose()
        .map_err(IpcError::from)?;
    let selection_fence = ReviewInventoryFence {
        base_oid: captured.comparison_candidate.oid.clone(),
        before: ReviewInventorySnapshot {
            repository_id: captured.before.target_repository_id.as_str().to_owned(),
            target_ref: captured.before.target_ref.clone(),
            target_tip: captured.before.target_tip.clone(),
            head_oid: captured.before.head_oid.clone(),
        },
        after: ReviewInventorySnapshot {
            repository_id: captured.after.target_repository_id.as_str().to_owned(),
            target_ref: captured.after.target_ref.clone(),
            target_tip: captured.after.target_tip.clone(),
            head_oid: captured.after.head_oid.clone(),
        },
        provider_complete: matches!(
            captured.inventory_completeness,
            providers::review_capture::ReviewInventoryCompleteness::Complete
        ),
    };
    let commits_fetched_before_selection =
        linked_path.is_some() && !selection_fence.provider_complete;
    if commits_fetched_before_selection {
        require_review_commits_present(&target, &connection, review.number, &captured, credentials)
            .await?;
    }
    let selection = if let Some(path) = linked_path {
        let operation_path = path.clone();
        run_repository_operation(operation_path, GitOperationKind::BackgroundRead, move || {
            select_review_inventory(&selection_fence, Some(&path))
        })
        .await?
    } else {
        select_review_inventory(&selection_fence, None).map_err(IpcError::from)?
    };
    let prefer_local = matches!(selection, ReviewInventorySelection::Local { .. });
    let (capture, _) = captured_review(&target, &connection, captured.clone(), prefer_local)
        .map_err(IpcError::from)?;
    prepare_repository(
        &mut target,
        &connection,
        capture.scope,
        service,
        Some(progress),
        cancellation,
    )
    .await?;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    if !commits_fetched_before_selection {
        require_review_commits_present(&target, &connection, review.number, &captured, credentials)
            .await?;
    }
    send_review_progress(progress, ReviewRepositoryPhase::Analyzing)?;
    let expected_file_count = u32::try_from(captured.inventory_provenance.expected_file_count)
        .map_err(|_| IpcError::from(invalid("review file count exceeds progress range")))?;
    send_analysis_progress(progress, 0, expected_file_count, None, None, Some(0))?;
    if let Some(scope) =
        store.current_review_analysis_scope(selector(&target)).await.map_err(IpcError::from)?
        && let Some(manifest) =
            store.get_review_analysis_manifest(scope.clone()).await.map_err(IpcError::from)?
        && manifest.complete
        && manifest.order_rule_digest == table.digest()
        && published_scope_matches_capture(&scope, &captured).map_err(IpcError::from)?
    {
        revalidate_repository(&review, &target, store, provider).await?;
        repository_access(&target)?.analyzed(&cached_scope(&target)?).await?;
        if let Some(cancellation) = cancellation {
            cancellation.checkpoint().map_err(IpcError::from)?;
        }
        send_review_progress(progress, ReviewRepositoryPhase::Complete)?;
        return Ok(scope);
    }
    let baseline =
        store.snapshot_review_publication(selector(&target)).await.map_err(IpcError::from)?;
    let scope = publish_captured_review(CapturedReviewPublication {
        target: &target,
        baseline,
        connection,
        captured,
        table: &table,
        table_source: &table_source,
        publication: ReviewPublicationContext { review: &review, store, provider, prefer_local },
        progress,
        cancellation,
    })
    .await?;
    repository_access(&target)?.analyzed(&cached_scope(&target)?).await?;
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint().map_err(IpcError::from)?;
    }
    send_review_progress(progress, ReviewRepositoryPhase::Complete)?;
    Ok(scope)
}

pub(crate) async fn review_precompute_work(
    review: WorkspaceReview,
    progress_sink: ReviewPrecomputeProgressSink,
    cancellation: ReviewPrecomputeCancellation,
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    credentials: Arc<dyn RepositoryCredentials>,
    service: Arc<ReviewRepositoryService>,
) -> Result<(), Error> {
    if !service.has_custom_driver() {
        let progress: gitvane_core::review_analysis_start::ReviewProgressSink =
            Arc::new(move |update| progress_sink.update(update));
        return gitvane_core::review_analysis_start::start_review_analysis(
            review,
            service.app_data_dir().to_path_buf(),
            &store,
            &provider,
            crate::ipc::dispatch::repository_scope_handle(),
            gitvane_core::review_analysis_start::ReviewObservers { progress, pages: None },
            Some(&cancellation),
        )
        .await
        .map(|_| ());
    }
    let progress = Channel::new(move |body| {
        let update: ReviewRepositoryProgress = match body {
            tauri::ipc::InvokeResponseBody::Json(json) => serde_json::from_str(&json)?,
            tauri::ipc::InvokeResponseBody::Raw(bytes) => serde_json::from_slice(&bytes)?,
        };
        progress_sink
            .update(update)
            .map_err(|error| tauri::Error::Io(std::io::Error::other(error.to_string())))
    });
    run_review_analysis(
        review,
        &store,
        &provider,
        &credentials,
        &service,
        &progress,
        Some(&cancellation),
    )
    .await
    .map(|_| ())
    .map_err(IpcError::into_shared_error)
}

pub(crate) fn published_scope_matches_capture(
    published: &ReviewAnalysisScope,
    captured: &CapturedReview,
) -> Result<bool, Error> {
    let head = store::CommitOid::parse(&captured.before.head_oid)?;
    let base = store::CommitOid::parse(&captured.comparison_candidate.oid)?;
    Ok(published.head_oid == head.as_str() && published.base_oid == base.as_str())
}

#[tauri::command]
#[specta::specta]
pub async fn analyze_pull_request(
    review: WorkspaceReview,
    progress: Channel<ReviewRepositoryProgress>,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    credentials: State<'_, Arc<dyn RepositoryCredentials>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
    queue: State<'_, Arc<ReviewPrecomputeQueue>>,
) -> Result<Option<ReviewAnalysisManifest>, IpcError> {
    let target = resolve_review_target(&review, &store, &provider).await?;
    let (table, _) = review_order_table_for(&target, &store).await?;
    let head_oid = target.pull_request.head_oid.as_str().to_owned();
    send_review_progress(&progress, ReviewRepositoryPhase::Resolving)?;
    let work_store = Arc::clone(&store);
    let work_provider = Arc::clone(&provider);
    let work_credentials = Arc::clone(&credentials);
    let work_service = Arc::clone(&service);
    queue
        .enqueue_current_with_progress(
            &store,
            target.account.id.as_str().to_owned(),
            target.pull_request.id.as_str().to_owned(),
            head_oid,
            table.digest(),
            move |sink, cancellation| {
                review_precompute_work(
                    review,
                    sink,
                    cancellation,
                    work_store,
                    work_provider,
                    work_credentials,
                    work_service,
                )
            },
        )
        .await
        .map_err(IpcError::from)?;
    Ok(None)
}

async fn load_review_analysis_manifest(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    _service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
    emit_resolving: bool,
) -> Result<ReviewAnalysisManifest, IpcError> {
    if emit_resolving {
        send_review_progress(progress, ReviewRepositoryPhase::Resolving)?;
    }
    gitvane_core::review_analysis::get_review_analysis_manifest(&review, store, provider)
        .await
        .map_err(IpcError::from)
}

async fn get_review_analysis_manifest_with_progress(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
    emit_resolving: bool,
) -> Result<ReviewAnalysisManifest, IpcError> {
    let manifest =
        load_review_analysis_manifest(review, store, provider, service, progress, emit_resolving)
            .await?;
    if manifest.complete {
        send_review_progress(progress, ReviewRepositoryPhase::Complete)?;
    }
    Ok(manifest)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_analysis_manifest(
    review: WorkspaceReview,
    progress: Channel<ReviewRepositoryProgress>,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
    credentials: State<'_, Arc<dyn RepositoryCredentials>>,
    queue: State<'_, Arc<ReviewPrecomputeQueue>>,
) -> Result<Option<ReviewAnalysisManifest>, IpcError> {
    let target = resolve_review_target(&review, &store, &provider).await?;
    let (table, _) = review_order_table_for(&target, &store).await?;
    let order_rule_digest = table.digest();
    let running = queue
        .has_job(
            target.pull_request.id.as_str(),
            target.pull_request.head_oid.as_str(),
            &order_rule_digest,
        )
        .map_err(IpcError::from)?;
    let result = get_review_analysis_manifest_with_progress(
        review.clone(),
        store.inner(),
        &provider,
        &service,
        &progress,
        !running,
    )
    .await;
    if manifest_poll_needs_precompute(
        &queue,
        target.pull_request.id.as_str(),
        target.pull_request.head_oid.as_str(),
        &order_rule_digest,
        running,
        &result,
    )? {
        let key = target.pull_request.id.as_str().to_owned();
        let head_oid = target.pull_request.head_oid.as_str().to_owned();
        let account_id = target.account.id.as_str().to_owned();
        let queued = queue
            .enqueue_current_if_not_failed_with_progress(
                &store,
                account_id,
                key.clone(),
                head_oid.clone(),
                order_rule_digest.clone(),
                |sink, cancellation| {
                    review_precompute_work(
                        review,
                        sink,
                        cancellation,
                        Arc::clone(&store),
                        Arc::clone(&provider),
                        Arc::clone(&credentials),
                        Arc::clone(&service),
                    )
                },
            )
            .await;
        if let Err(error) = queued {
            if matches!(&error, Error::ReviewPrecomputeFailed { .. }) {
                return Err(IpcError::from(error));
            }
            queue
                .record_failure_for_revision(&key, &head_oid, &order_rule_digest, error)
                .map_err(IpcError::from)?;
            let failure =
                queue.failure(&key, &head_oid).map_err(IpcError::from)?.ok_or_else(|| {
                    IpcError::from(invalid("review precompute failure was not retained"))
                })?;
            return Err(IpcError::from(failure));
        }
    }
    optional_review_analysis_manifest(result)
}

fn manifest_poll_needs_precompute(
    queue: &ReviewPrecomputeQueue,
    key: &str,
    head_oid: &str,
    order_rule_digest: &str,
    running: bool,
    result: &Result<ReviewAnalysisManifest, IpcError>,
) -> Result<bool, IpcError> {
    let missing = matches!(result, Err(error) if error.code == IpcErrorCode::NotFound);
    let incomplete = matches!(result, Ok(manifest) if !manifest.complete);
    if !missing && !incomplete {
        return Ok(false);
    }
    if running {
        return Ok(false);
    }
    if let Some(failure) =
        queue.failure_for_revision(key, head_oid, order_rule_digest).map_err(IpcError::from)?
    {
        return Err(IpcError::from(failure));
    }
    Ok(true)
}

fn optional_review_analysis_manifest(
    result: Result<ReviewAnalysisManifest, IpcError>,
) -> Result<Option<ReviewAnalysisManifest>, IpcError> {
    match result {
        Err(error) if error.code == IpcErrorCode::NotFound => Ok(None),
        other => other.map(Some),
    }
}

pub(crate) async fn get_review_analysis_page_impl(
    review: WorkspaceReview,
    ordinal: u32,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    _service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
) -> Result<ReviewAnalysisPage, IpcError> {
    send_review_progress(progress, ReviewRepositoryPhase::Resolving)?;
    let page =
        gitvane_core::review_analysis::get_review_analysis_page(&review, ordinal, store, provider)
            .await
            .map_err(IpcError::from)?;
    send_review_progress(progress, ReviewRepositoryPhase::Complete)?;
    Ok(page)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_analysis_page(
    review: WorkspaceReview,
    ordinal: u32,
    progress: Channel<ReviewRepositoryProgress>,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<ReviewAnalysisPage, IpcError> {
    get_review_analysis_page_impl(review, ordinal, store.inner(), &provider, &service, &progress)
        .await
}

async fn store_review_density(
    request: SetReviewDensityRequest,
    store: &store::SqlStore,
) -> Result<ReviewDensity, IpcError> {
    let provider_account_id = request.provider_account_id.clone();
    store.set_review_density(request).await.map_err(IpcError::from)?;
    store
        .review_density(provider_account_id)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found("Review density is missing after storage"))
}

pub(crate) async fn set_review_density_impl(
    request: SetReviewDensityRequest,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<ReviewDensity, IpcError> {
    provider
        .require_registered_provider_account(&request.provider_account_id)
        .await
        .map_err(IpcError::from)?;
    store_review_density(request, store).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_review_density(
    request: SetReviewDensityRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewDensity, IpcError> {
    set_review_density_impl(request, &store, &provider).await
}

pub(crate) async fn get_review_density_impl(
    provider_account_id: String,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<Option<ReviewDensity>, IpcError> {
    provider
        .require_registered_provider_account(&provider_account_id)
        .await
        .map_err(IpcError::from)?;
    store.review_density(provider_account_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_density(
    provider_account_id: String,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<Option<ReviewDensity>, IpcError> {
    get_review_density_impl(provider_account_id, &store, &provider).await
}

async fn require_scope_account(
    provider: &ProviderService,
    scope: &ReviewAnalysisScope,
) -> Result<(), Error> {
    provider.require_registered_provider_account(&scope.provider_account_id).await.map(|_| ())
}

pub(crate) async fn get_review_file_diff_impl(
    scope: ReviewAnalysisScope,
    file_id: String,
    job: JobId,
    store: &Arc<store::SqlStore>,
    provider: &Arc<ProviderService>,
    service: &Arc<ReviewRepositoryService>,
) -> Result<Option<shared_types::DiffFile>, IpcError> {
    let repository = std::path::PathBuf::from(&scope.provider_repository_id);
    let store = Arc::clone(store);
    let provider = Arc::clone(provider);
    let service = Arc::clone(service);
    scheduler()?
        .run_read_async_scoped(job, repository, move |context| async move {
            get_review_file_diff_within(scope, file_id, &store, &provider, &service, context).await
        })
        .await
        .map_err(IpcError::from)
}

async fn get_review_file_diff_within(
    scope: ReviewAnalysisScope,
    file_id: String,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    context: crate::ipc::dispatch::JobContext,
) -> Result<Option<DiffFile>, Error> {
    context.checkpoint()?;
    let projection_context = context.clone();
    let diff = gitvane_core::review_analysis::get_review_file_diff_for_review(
        scope,
        file_id,
        service.app_data_dir().to_path_buf(),
        store,
        provider,
        crate::ipc::dispatch::repository_scope_handle(),
        Arc::new(move || projection_context.checkpoint()),
    )
    .await?;
    context.checkpoint()?;
    Ok(diff)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_file_diff(
    scope: ReviewAnalysisScope,
    file_id: String,
    job: JobId,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<Option<DiffFile>, IpcError> {
    get_review_file_diff_impl(scope, file_id, job, &store, &provider, &service).await
}

struct PreparedImageRepository {
    access: Arc<ResolvedReviewRepository>,
    scope: ReviewAnalysisScope,
    account_scope: identity::AccountScope,
    account_id: String,
}

fn image_provider_base_oid(captured: &CapturedReview) -> &str {
    match captured.identity.provider_kind {
        identity::ProviderKind::GitHub => &captured.before.target_tip,
        identity::ProviderKind::GitLab => &captured.comparison_candidate.oid,
    }
}

async fn prepare_image_repository(
    review: &WorkspaceReview,
    base_oid: Option<&str>,
    head_oid: &str,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<PreparedImageRepository, IpcError> {
    let connection =
        provider.review_capture_connection(&review.connection_id).await.map_err(IpcError::from)?;
    let account_scope = connection.adapter.scope().clone();
    let requested_repository = identity::RepositoryIdentity::new(
        account_scope.clone(),
        identity::RemoteRepositoryId::new(&review.remote_id).map_err(IpcError::from)?,
        identity::RepositoryLocator::parse(&review.full_path).map_err(IpcError::from)?,
    );
    let resolved = connection
        .adapter
        .repository(requested_repository.locator())
        .await
        .map_err(IpcError::from)?;
    if resolved.remote_id != *requested_repository.remote_id()
        || !resolved.full_path.eq_ignore_ascii_case(&requested_repository.locator().full_path())
    {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::RepositoryMismatch)));
    }
    let repository = identity::RepositoryIdentity::new(
        account_scope.clone(),
        resolved.remote_id,
        identity::RepositoryLocator::parse(&resolved.full_path).map_err(IpcError::from)?,
    );
    let captured = accepted_capture(
        connection
            .adapter
            .capture_review_inventory_with_local(&repository, review.number, true)
            .await
            .map_err(IpcError::from)?,
    )
    .map_err(IpcError::from)?;
    if captured.identity.provider_kind != account_scope.instance().kind()
        || captured.identity.account_scope != account_scope
    {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::AccountScopeMismatch)));
    }
    if captured.identity.target_repository_id.as_str() != review.remote_id
        || captured.before.target_repository_id != captured.identity.target_repository_id
    {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::RepositoryMismatch)));
    }
    if captured.identity.number != review.number {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::NumberMismatch)));
    }
    if captured.before != captured.after {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::FenceChangedDuringCapture)));
    }
    if captured.before.head_oid != head_oid {
        return Err(IpcError::from(rejected(ReviewCaptureRejection::HeadMoved)));
    }
    if base_oid.is_some_and(|oid| image_provider_base_oid(&captured) != oid) {
        return Err(IpcError::from(invalid(REVIEW_IMAGE_REVISION_MISMATCH)));
    }
    let full_path = repository.locator().full_path();
    let segments: Vec<_> = full_path.split('/').collect();
    let web_origin = account_scope.instance().web_origin();
    let web_url = web_origin.resolve(&segments, &[]).map_err(IpcError::from)?;
    let cached = CachedReviewRepository {
        scope: account_scope.clone(),
        host: web_origin.host().to_owned(),
        remote_id: review.remote_id.clone(),
        full_path: full_path.to_owned(),
    };
    let identity =
        ReviewRepositoryIdentity::derive(&cached, &account_scope, &repository, web_url.as_str())
            .map_err(IpcError::from)?;
    let scope = ReviewAnalysisScope {
        provider_kind: match captured.identity.provider_kind {
            identity::ProviderKind::GitHub => shared_types::provider::ProviderKind::GitHub,
            identity::ProviderKind::GitLab => shared_types::provider::ProviderKind::GitLab,
        },
        provider_account_id: connection.account.account_id.clone(),
        provider_repository_id: review.remote_id.clone(),
        pull_request_id: captured.identity.change_request_id,
        base_oid: captured.comparison_candidate.oid,
        head_oid: head_oid.to_owned(),
    };
    let request = managed_request(&identity, &scope, review.number).map_err(IpcError::from)?;
    let access = match service.find(request.clone(), scope.clone()).await? {
        Some(access) => Arc::new(access),
        None => {
            let credentials = connection
                .adapter
                .review_repository_credentials(&identity, &connection.account.login)
                .await
                .map_err(IpcError::from)?;
            Arc::new(service.prepare(request, scope.clone(), Arc::new(credentials), None).await?)
        }
    };
    Ok(PreparedImageRepository {
        access,
        scope,
        account_scope,
        account_id: connection.account.account_id.clone(),
    })
}

async fn revalidate_image_repository(
    review: &WorkspaceReview,
    prepared: &PreparedImageRepository,
    provider: &ProviderService,
) -> Result<(), IpcError> {
    let current =
        provider.review_capture_connection(&review.connection_id).await.map_err(IpcError::from)?;
    if current.adapter.scope() != &prepared.account_scope
        || current.account.account_id != prepared.account_id
    {
        return Err(IpcError::from(repository_refused(
            ReviewRepositoryRejection::IdentityMismatch,
        )));
    }
    prepared.access.validate(&prepared.scope).await
}

struct ReviewImageDiffInput {
    review: WorkspaceReview,
    base_oid: Option<String>,
    head_oid: String,
    path: String,
    previous_path: Option<String>,
}

async fn get_review_image_diff_impl(
    input: ReviewImageDiffInput,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<Option<DiffFile>, IpcError> {
    let ReviewImageDiffInput { review, base_oid, head_oid, path, previous_path } = input;
    let prepared =
        prepare_image_repository(&review, base_oid.as_deref(), &head_oid, provider, service)
            .await?;
    let request = (
        review.clone(),
        prepared.scope.base_oid.clone(),
        head_oid.clone(),
        path.clone(),
        previous_path.clone(),
    );
    let diff = get_review_image_diff_within(
        &prepared.access,
        &request,
        prepared.scope.base_oid.clone(),
        head_oid,
        path,
        previous_path,
    )
    .await?;
    revalidate_image_repository(&review, &prepared, provider).await?;
    Ok(diff)
}

async fn get_review_image_diff_within(
    access: &Arc<ResolvedReviewRepository>,
    request: &impl serde::Serialize,
    comparison_base_oid: String,
    head_oid: String,
    path: String,
    previous_path: Option<String>,
) -> Result<Option<DiffFile>, IpcError> {
    access
        .run(request, move |repository_path| {
            let repository_path =
                repository_path.to_str().ok_or_else(|| invalid(REVIEW_IMAGE_PATH_UNAVAILABLE))?;
            git_engine::checked_review_file_diff(
                repository_path,
                &comparison_base_oid,
                &head_oid,
                &path,
                previous_path.as_deref(),
                &|| Ok(()),
            )
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_image_diff(
    review: WorkspaceReview,
    base_oid: Option<String>,
    head_oid: String,
    path: String,
    previous_path: Option<String>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<Option<DiffFile>, IpcError> {
    get_review_image_diff_impl(
        ReviewImageDiffInput { review, base_oid, head_oid, path, previous_path },
        &provider,
        &service,
    )
    .await
}

pub(crate) async fn read_review_image_blob_impl(
    review: WorkspaceReview,
    base_oid: Option<String>,
    head_oid: String,
    oid: String,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<ImageBlobRead, IpcError> {
    let prepared =
        prepare_image_repository(&review, base_oid.as_deref(), &head_oid, provider, service)
            .await?;
    let request = (review.clone(), base_oid, head_oid, oid.clone());
    let image = read_review_image_blob_within(&prepared.access, &request, oid).await?;
    revalidate_image_repository(&review, &prepared, provider).await?;
    Ok(image)
}

async fn read_review_image_blob_within(
    access: &Arc<ResolvedReviewRepository>,
    request: &impl serde::Serialize,
    oid: String,
) -> Result<ImageBlobRead, IpcError> {
    access
        .run(request, move |repository_path| {
            let repository_path =
                repository_path.to_str().ok_or_else(|| invalid(REVIEW_IMAGE_PATH_UNAVAILABLE))?;
            git_engine::read_image_blob(repository_path, &oid)
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn read_review_image_blob(
    review: WorkspaceReview,
    base_oid: Option<String>,
    head_oid: String,
    oid: String,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<ImageBlobRead, IpcError> {
    read_review_image_blob_impl(review, base_oid, head_oid, oid, &provider, &service).await
}

pub(crate) async fn set_review_node_expanded_impl(
    request: SetReviewNodeExpandedRequest,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<ReviewNodeExpansion, IpcError> {
    require_scope_account(provider, &request.scope).await?;
    let delta =
        ReviewNodeExpansion { node_id: request.node_id.clone(), expanded: request.expanded };
    store.set_review_node_expanded(request).await.map_err(IpcError::from)?;
    Ok(delta)
}

#[tauri::command]
#[specta::specta]
pub async fn set_review_node_expanded(
    request: SetReviewNodeExpandedRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewNodeExpansion, IpcError> {
    set_review_node_expanded_impl(request, &store, &provider).await
}

pub(crate) async fn set_review_nodes_expanded_impl(
    request: SetReviewNodesExpandedRequest,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<Vec<ReviewNodeExpansion>, IpcError> {
    if request.node_ids.is_empty() || request.node_ids.len() > MAX_REVIEW_NODE_EXPANSION_BATCH {
        return Err(IpcError::from(invalid(format!(
            "review node expansion batch must contain 1..={MAX_REVIEW_NODE_EXPANSION_BATCH} nodes"
        ))));
    }
    require_scope_account(provider, &request.scope).await?;
    store.set_review_nodes_expanded(request.clone()).await.map_err(IpcError::from)?;
    Ok(request
        .node_ids
        .into_iter()
        .map(|node_id| ReviewNodeExpansion { node_id, expanded: request.expanded })
        .collect())
}

#[tauri::command]
#[specta::specta]
pub async fn set_review_nodes_expanded(
    request: SetReviewNodesExpandedRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<Vec<ReviewNodeExpansion>, IpcError> {
    set_review_nodes_expanded_impl(request, &store, &provider).await
}

pub(crate) async fn get_review_node_expansions_impl(
    scope: ReviewAnalysisScope,
    ordinal: u32,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<Option<Vec<ReviewNodeId>>, IpcError> {
    require_scope_account(provider, &scope).await?;
    store.load_review_node_expansions(scope, ordinal).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_node_expansions(
    scope: ReviewAnalysisScope,
    ordinal: u32,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<Option<Vec<ReviewNodeId>>, IpcError> {
    get_review_node_expansions_impl(scope, ordinal, &store, &provider).await
}

pub(crate) async fn rank_pull_request_inbox_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<InboxRanking, IpcError> {
    gitvane_core::review_analysis::rank_pull_request_inbox(store, provider)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn rank_pull_request_inbox(
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<InboxRanking, IpcError> {
    rank_pull_request_inbox_impl(&store, &provider).await
}

#[cfg(test)]
#[path = "../tests/unit/review_analysis_commands.rs"]
mod review_analysis_commands_tests;
