use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use providers::contract::{
    dto::FileChangeKind,
    identity,
    time::{Clock, SystemClock},
};
use providers::review_capture::{
    ProviderReviewCapture as CapturedReview, ReviewCaptureOutcome, ReviewCaptureRefusal,
    ReviewComparisonBaseSource, ReviewInventoryTruncation, ReviewPatchCoverage,
};
use review_analysis::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewCapture,
    ProviderReviewFence, ProviderReviewFile, ProviderReviewFileStatus, ReviewAnalysisCallbacks,
    ReviewOrderRuleInput, reconcile_review_capture,
};
use shared_errors::{
    Error, ReviewCaptureRejection, ReviewOrderRuleSource, ReviewRepositoryRejection,
};
use shared_types::{
    ReviewAnalysis, ReviewAnalysisManifest, ReviewAnalysisScope, ReviewAnalysisStage,
    ReviewLineUnavailableReason, ReviewNoTextualChangeReason, ReviewOrderRuleTable,
    ReviewOrderRules, ReviewRepositoryPhase, ReviewRepositoryProgress, WorkspaceReview,
};
use workspace_runtime::repository_scope::{RepositoryAdmission, RepositoryScope};
use workspace_runtime::review_inventory::{
    ReviewCommitFetchOutcome, ReviewInventoryFence, ReviewInventorySelection,
    ReviewInventorySnapshot, fetch_review_commits, select_review_inventory,
};
use workspace_runtime::review_precompute::ReviewPrecomputeCancellation;

use crate::provider_service::{Connection, ProviderService};
use crate::review_analysis::{
    admitted_linked_review_repository, ensure_stored_review_link_available,
    managed_review_identity, resolve_review_record,
};
use crate::review_hotspots::ReviewHotspotWindow;

const REVIEW_NUMBER_OUT_OF_RANGE: &str = "Review pull request number is out of range";
const REVIEW_ANALYSIS_TASK_ENDED: &str = "review analysis task ended";
const REVIEW_HEAD_CHANGED: &str = "review head changed during precompute";
const REVIEW_ANALYSIS_RECORD_TABLE: &str = "review_analysis";
const REVIEW_ANALYSIS_NOT_PUBLISHED: &str = "Review analysis was not published";
const REVIEW_REPOSITORY_PATH_UNAVAILABLE: &str = "review repository path is unavailable";
const REVIEW_PUBLICATION_GENERATION_MISSING: &str =
    "review analysis publication generation is missing";
const REVIEW_FILE_COUNT_OUT_OF_RANGE: &str = "review file count exceeds progress range";
const REVIEW_STACK_COUNT_OUT_OF_RANGE: &str = "review stack count exceeds progress range";
const REVIEW_PENDING_STACK_COUNT_OUT_OF_RANGE: &str =
    "review pending stack count exceeds progress range";
const REVIEW_PENDING_STACK_COUNT_INVALID: &str = "review pending stack count is invalid";
const REVIEW_COMPLETE_PATCH_ABSENT: &str = "Complete provider review patch is absent";
const REVIEW_CACHE_HEAL_RETRIES: usize = 1;
const REVIEW_BRANCH_REF_PREFIX: &str = "refs/heads/";

pub type ReviewProgressSink =
    Arc<dyn Fn(ReviewRepositoryProgress) -> Result<(), Error> + Send + Sync>;

pub type ReviewPageSink =
    Arc<dyn Fn(shared_types::ReviewAnalysisPage) -> Result<(), Error> + Send + Sync>;

pub struct ReviewObservers {
    pub progress: ReviewProgressSink,
    pub pages: Option<ReviewPageSink>,
}

struct AnalysisTarget {
    account: store::ProviderAccountRecord,
    repository: store::ProviderRepositoryRecord,
    pull_request: store::PullRequestRecord,
}

enum PreparedRepository {
    Linked(Box<PreparedLinkedRepository>),
    Managed(Box<PreparedManagedRepository>),
}

struct PreparedLinkedRepository {
    admission: RepositoryAdmission,
    scope: Arc<RepositoryScope>,
    link: store::RepositoryProviderLinkRecord,
}

struct PreparedManagedRepository {
    root: git_engine::ManagedReviewRoot,
    request: git_engine::ManagedReviewRequest,
    lease: git_engine::ManagedReviewLease,
    sandbox_bytes: u64,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn rejected(reason: ReviewCaptureRejection) -> Error {
    Error::ReviewCapture { reason }
}

fn interrupted() -> Error {
    Error::ReviewRepository { reason: ReviewRepositoryRejection::Interrupted }
}

fn checkpoint(cancellation: Option<&ReviewPrecomputeCancellation>) -> Result<(), Error> {
    if let Some(cancellation) = cancellation {
        cancellation.checkpoint()?;
    }
    Ok(())
}

fn progress(sink: &ReviewProgressSink, phase: ReviewRepositoryPhase) -> Result<(), Error> {
    sink(ReviewRepositoryProgress {
        phase,
        stage: None,
        files_done: None,
        files_total: None,
        stacks_done: None,
        stacks_total: None,
        stacks_persisted: None,
    })
}

fn selector(target: &AnalysisTarget) -> store::ReviewPublicationSelector {
    store::ReviewPublicationSelector {
        provider_account_id: target.account.id.as_str().to_owned(),
        provider_repository_id: target.repository.id.as_str().to_owned(),
        pull_request_id: target.pull_request.id.as_str().to_owned(),
    }
}

async fn resolve_target(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<AnalysisTarget, Error> {
    let (account, repository, pull_request) =
        resolve_review_record(review, store, provider).await?;
    Ok(AnalysisTarget { account, repository, pull_request })
}

fn same_target(previous: &AnalysisTarget, current: &AnalysisTarget) -> Result<(), Error> {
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

fn captured_oids(captured: &CapturedReview) -> Result<(store::CommitOid, store::CommitOid), Error> {
    Ok((
        store::CommitOid::parse(&captured.before.head_oid)?,
        store::CommitOid::parse(&captured.before.target_tip)?,
    ))
}

fn captured_identity(
    target: &AnalysisTarget,
    connection: &Connection,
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

fn capture_refusal(refusal: &ReviewCaptureRefusal) -> ReviewCaptureRejection {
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
        ReviewCaptureOutcome::Refused(refusal) => Err(rejected(capture_refusal(&refusal))),
    }
}

async fn capture(
    review: &WorkspaceReview,
    mut target: AnalysisTarget,
    store: &store::SqlStore,
    provider: &ProviderService,
    connection: &Connection,
    cancellation: Option<&ReviewPrecomputeCancellation>,
    local_inventory: bool,
) -> Result<(AnalysisTarget, CapturedReview), Error> {
    let repository = identity::RepositoryIdentity::new(
        connection.adapter.scope().clone(),
        identity::RemoteRepositoryId::new(&target.repository.remote_repository_id)?,
        identity::RepositoryLocator::parse(&target.repository.full_path)?,
    );
    let mut retries = 0usize;
    loop {
        checkpoint(cancellation)?;
        let request = connection.adapter.capture_review_inventory_with_local(
            &repository,
            review.number,
            local_inventory,
        );
        let outcome = match cancellation {
            Some(cancellation) => cancellation.race(request).await??,
            None => request.await?,
        };
        checkpoint(cancellation)?;
        let captured = accepted_capture(outcome)?;
        captured_identity(&target, connection, &captured)?;
        let (head, base) = captured_oids(&captured)?;
        if target.pull_request.head_oid == head
            && target.pull_request.base_oid.as_ref() == Some(&base)
        {
            return Ok((target, captured));
        }
        if retries >= REVIEW_CACHE_HEAL_RETRIES {
            return Err(rejected(ReviewCaptureRejection::HeadMoved));
        }
        let before = target;
        let mut record = before.pull_request.clone();
        record.head_oid = head.clone();
        record.base_oid = Some(base.clone());
        record.fetched_at = SystemClock.unix_seconds()?;
        store.upsert_pull_request(record).await?;
        target = resolve_target(review, store, provider).await?;
        same_target(&before, &target)?;
        if target.pull_request.head_oid == head
            && target.pull_request.base_oid.as_ref() == Some(&base)
        {
            return Ok((target, captured));
        }
        retries += 1;
    }
}

fn capture_source(source: ReviewComparisonBaseSource) -> ProviderReviewCandidateSource {
    match source {
        ReviewComparisonBaseSource::GithubPinnedCompare => {
            ProviderReviewCandidateSource::GithubPinnedCompare
        }
        ReviewComparisonBaseSource::GitlabDiffRefs => ProviderReviewCandidateSource::GitlabDiffRefs,
        ReviewComparisonBaseSource::ForgejoMergeBase => {
            ProviderReviewCandidateSource::ForgejoMergeBase
        }
    }
}

fn candidate_metadata(capture: &CapturedReview) -> String {
    let source = match capture.comparison_candidate.source {
        ReviewComparisonBaseSource::GithubPinnedCompare => "githubPinnedCompare",
        ReviewComparisonBaseSource::GitlabDiffRefs => "gitlabDiffRefs",
        ReviewComparisonBaseSource::ForgejoMergeBase => "forgejoMergeBase",
    };
    match &capture.selected_version {
        Some(version) => {
            format!(r#"{{"candidateSource":"{source}","selectedVersionId":{}}}"#, version.id)
        }
        None => format!(r#"{{"candidateSource":"{source}"}}"#),
    }
}

fn empty_reason(kind: FileChangeKind, binary: Option<bool>) -> ReviewNoTextualChangeReason {
    if binary == Some(true) {
        return ReviewNoTextualChangeReason::Binary;
    }
    match kind {
        FileChangeKind::Renamed => ReviewNoTextualChangeReason::RenameOnly,
        FileChangeKind::Added | FileChangeKind::Removed => ReviewNoTextualChangeReason::Empty,
        FileChangeKind::Modified | FileChangeKind::Copied | FileChangeKind::TypeChanged => {
            ReviewNoTextualChangeReason::ModeOnly
        }
    }
}

fn patch_counts(patch: &str) -> (usize, usize) {
    let mut hunk_count = 0;
    let mut line_count = 0;
    let mut in_hunk = false;
    for raw in patch.as_bytes().split_inclusive(|byte| *byte == b'\n') {
        let line = match raw.strip_suffix(b"\n") {
            Some(line) => line,
            None => raw,
        };
        if line.starts_with(b"@@ ") {
            hunk_count += 1;
            in_hunk = true;
        } else if in_hunk && matches!(line.first(), Some(b' ') | Some(b'+') | Some(b'-')) {
            line_count += 1;
        }
    }
    (hunk_count, line_count)
}

fn coverage(
    file: &providers::review_capture::CapturedReviewFile,
) -> Result<ProviderPatchCoverage, Error> {
    match file.coverage {
        ReviewPatchCoverage::Complete => {
            let patch =
                file.file.patch.as_deref().ok_or_else(|| invalid(REVIEW_COMPLETE_PATCH_ABSENT))?;
            let (hunk_count, line_count) = patch_counts(patch);
            Ok(ProviderPatchCoverage::Complete { hunk_count, line_count })
        }
        ReviewPatchCoverage::Empty => Ok(ProviderPatchCoverage::NoTextualChanges {
            reason: empty_reason(file.file.kind, file.file.binary),
        }),
        ReviewPatchCoverage::ProviderOmitted => Ok(ProviderPatchCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderOmitted,
        }),
        ReviewPatchCoverage::ProviderCollapsed => Ok(ProviderPatchCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderCollapsed,
        }),
        ReviewPatchCoverage::ProviderTooLarge => Ok(ProviderPatchCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderTooLarge,
        }),
    }
}

fn file_status(kind: FileChangeKind) -> ProviderReviewFileStatus {
    match kind {
        FileChangeKind::Added => ProviderReviewFileStatus::Added,
        FileChangeKind::Modified | FileChangeKind::TypeChanged => {
            ProviderReviewFileStatus::Modified
        }
        FileChangeKind::Removed => ProviderReviewFileStatus::Deleted,
        FileChangeKind::Renamed => ProviderReviewFileStatus::Renamed,
        FileChangeKind::Copied => ProviderReviewFileStatus::Copied,
    }
}

pub fn map_review_capture(
    captured: &CapturedReview,
    provider_account_id: &str,
    provider_repository_id: &str,
    pull_request_id: &str,
    prefer_local: bool,
    captured_at: i64,
) -> Result<(ProviderReviewCapture, store::ReviewComparisonCapture), Error> {
    let scope = ReviewAnalysisScope {
        provider_kind: captured.identity.provider_kind,
        provider_account_id: provider_account_id.to_owned(),
        provider_repository_id: provider_repository_id.to_owned(),
        pull_request_id: pull_request_id.to_owned(),
        base_oid: captured.comparison_candidate.oid.clone(),
        head_oid: captured.before.head_oid.clone(),
    };
    let files = captured
        .files
        .iter()
        .map(|entry| {
            Ok(ProviderReviewFile {
                collector_id: entry.collector_id.clone(),
                path: entry.file.path.clone(),
                previous_path: entry.file.previous_path.clone(),
                status: file_status(entry.file.kind),
                patch: entry.file.patch.as_ref().map(|patch| patch.as_bytes().to_vec()),
                coverage: coverage(entry)?,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let capture = ProviderReviewCapture {
        scope,
        candidate_base_oid: captured.comparison_candidate.oid.clone(),
        candidate_source: capture_source(captured.comparison_candidate.source),
        before: ProviderReviewFence {
            target_repository_id: provider_repository_id.to_owned(),
            target_ref: captured.before.target_ref.clone(),
            target_tip_oid: captured.before.target_tip.clone(),
            head_oid: captured.before.head_oid.clone(),
        },
        after: ProviderReviewFence {
            target_repository_id: provider_repository_id.to_owned(),
            target_ref: captured.after.target_ref.clone(),
            target_tip_oid: captured.after.target_tip.clone(),
            head_oid: captured.after.head_oid.clone(),
        },
        complete_inventory: matches!(
            captured.inventory_completeness,
            providers::review_capture::ReviewInventoryCompleteness::Complete
        ),
        expected_file_count: captured.inventory_provenance.expected_file_count,
        observed_file_count: captured.inventory_provenance.observed_file_count,
        terminal_page_observed: captured.inventory_provenance.terminal_page_observed,
        prefer_local,
        files,
    };
    let comparison = store::ReviewComparisonCapture {
        target_provider_repository_id: provider_repository_id.to_owned(),
        target_ref: captured.before.target_ref.clone(),
        target_tip_oid: captured.before.target_tip.clone(),
        head_oid: captured.before.head_oid.clone(),
        effective_base_oid: captured.comparison_candidate.oid.clone(),
        reconciliation_digest: String::new(),
        candidate_metadata: candidate_metadata(captured),
        captured_at,
    };
    Ok((capture, comparison))
}

fn review_capture(
    target: &AnalysisTarget,
    connection: &Connection,
    captured: &CapturedReview,
    prefer_local: bool,
) -> Result<(ProviderReviewCapture, store::ReviewComparisonCapture), Error> {
    captured_identity(target, connection, captured)?;
    if captured.before.head_oid != target.pull_request.head_oid.as_str() {
        return Err(rejected(ReviewCaptureRejection::HeadMoved));
    }
    map_review_capture(
        captured,
        target.account.id.as_str(),
        target.repository.id.as_str(),
        target.pull_request.id.as_str(),
        prefer_local,
        SystemClock.unix_seconds()?,
    )
}

struct ReviewPublication<'a> {
    review: &'a WorkspaceReview,
    target: &'a AnalysisTarget,
    captured: &'a CapturedReview,
    connection: &'a Connection,
    table: &'a ReviewOrderRuleTable,
    table_source: &'a ReviewOrderRuleSource,
    store: &'a Arc<store::SqlStore>,
    provider: &'a ProviderService,
    sink: &'a ReviewProgressSink,
    pages: Option<&'a ReviewPageSink>,
    cancellation: Option<&'a ReviewPrecomputeCancellation>,
}

async fn publish(
    publication: ReviewPublication<'_>,
    repository: PreparedRepository,
) -> Result<ReviewAnalysisScope, Error> {
    let ReviewPublication {
        review,
        target,
        captured,
        connection,
        table,
        table_source,
        store,
        provider,
        sink,
        pages,
        cancellation,
    } = publication;
    let expected_link = match &repository {
        PreparedRepository::Linked(linked) => Some(linked.link.clone()),
        PreparedRepository::Managed(_) => None,
    };
    let (capture, comparison) = review_capture(
        target,
        connection,
        captured,
        matches!(&repository, PreparedRepository::Linked(_)),
    )?;
    let mut completed_comparison = comparison.clone();
    let baseline = store.snapshot_review_publication(selector(target)).await?;
    let saved_at = SystemClock.unix_seconds()?;
    let table = table.clone();
    let table_source = table_source.clone();
    let store_worker = Arc::clone(store);
    let handle = tokio::runtime::Handle::current();
    let sink_worker = Arc::clone(sink);
    let page_worker = pages.cloned();
    let worker_cancellation = cancellation.cloned();
    checkpoint(cancellation)?;
    let (scope, generation, reconciliation_digest) = tokio::task::spawn_blocking(move || {
        let analyze = |path: &std::path::Path| {
            checkpoint(worker_cancellation.as_ref())?;
            let workdir =
                path.to_str().ok_or_else(|| invalid(REVIEW_REPOSITORY_PATH_UNAVAILABLE))?;
            let reconciled = reconcile_review_capture(workdir, capture)?;
            let inventory = reconciled.inventory;
            let local_evidence = reconciled.local_evidence;
            let mut comparison = comparison;
            comparison.reconciliation_digest = reconciled.proof.digest;
            let persisted = std::cell::Cell::new(0_u32);
            let final_stack_persisted_at = std::cell::Cell::new(None);
            let mut report = |files_done: usize,
                              files_total: usize,
                              stacks_done: Option<usize>,
                              stacks_total: Option<usize>| {
                checkpoint(worker_cancellation.as_ref())?;
                let files_done = u32::try_from(files_done)
                    .map_err(|_| invalid(REVIEW_FILE_COUNT_OUT_OF_RANGE))?;
                let files_total = u32::try_from(files_total)
                    .map_err(|_| invalid(REVIEW_FILE_COUNT_OUT_OF_RANGE))?;
                let stacks_done = stacks_done
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| invalid(REVIEW_STACK_COUNT_OUT_OF_RANGE))?;
                let stacks_total = stacks_total
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| invalid(REVIEW_STACK_COUNT_OUT_OF_RANGE))?;
                sink_worker(ReviewRepositoryProgress {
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
            };
            let mut generation = None;
            let begin_store = Arc::clone(&store_worker);
            let begin_handle = handle.clone();
            let mut begin = |partition: &ReviewAnalysis| {
                checkpoint(worker_cancellation.as_ref())?;
                let manifest =
                    begin_handle.block_on(begin_store.begin_review_analysis_publication(
                        baseline.clone(),
                        partition.clone(),
                        inventory.clone(),
                        comparison.clone(),
                        saved_at,
                    ))?;
                generation = Some(manifest.generation.clone());
                let file_count = u32::try_from(inventory.files.len())
                    .map_err(|_| invalid(REVIEW_FILE_COUNT_OUT_OF_RANGE))?;
                let stack_count = u32::try_from(manifest.stack_ids.len())
                    .map_err(|_| invalid(REVIEW_STACK_COUNT_OUT_OF_RANGE))?;
                sink_worker(ReviewRepositoryProgress {
                    phase: ReviewRepositoryPhase::Analyzing,
                    stage: Some(ReviewAnalysisStage::BuildingStacks),
                    files_done: Some(file_count),
                    files_total: Some(file_count),
                    stacks_done: Some(0),
                    stacks_total: Some(stack_count),
                    stacks_persisted: Some(0),
                })?;
                Ok(manifest.generation)
            };
            let publish_store = Arc::clone(&store_worker);
            let publish_handle = handle.clone();
            let publish_sink = Arc::clone(&sink_worker);
            let mut publish = |pages: Vec<shared_types::ReviewAnalysisPage>| {
                checkpoint(worker_cancellation.as_ref())?;
                let file_count = u32::try_from(inventory.files.len())
                    .map_err(|_| invalid(REVIEW_FILE_COUNT_OUT_OF_RANGE))?;
                let tapped = page_worker.as_ref().map(|_| pages.clone());
                let published = publish_handle.block_on(
                    publish_store.publish_review_analysis_stacks(inventory.scope.clone(), pages),
                )?;
                if let (Some(tap), Some(tapped)) = (page_worker.as_ref(), tapped) {
                    tapped.into_iter().try_for_each(|page| tap(page))?;
                }
                let stack_count = u32::try_from(published.stack_ids.len())
                    .map_err(|_| invalid(REVIEW_STACK_COUNT_OUT_OF_RANGE))?;
                let pending = u32::try_from(published.pending_stack_ids.len())
                    .map_err(|_| invalid(REVIEW_PENDING_STACK_COUNT_OUT_OF_RANGE))?;
                let completed = stack_count
                    .checked_sub(pending)
                    .ok_or_else(|| invalid(REVIEW_PENDING_STACK_COUNT_INVALID))?;
                persisted.set(completed);
                if completed == stack_count {
                    final_stack_persisted_at.set(Some(Instant::now()));
                }
                publish_sink(ReviewRepositoryProgress {
                    phase: ReviewRepositoryPhase::Analyzing,
                    stage: Some(ReviewAnalysisStage::Saving),
                    files_done: Some(file_count),
                    files_total: Some(file_count),
                    stacks_done: Some(completed),
                    stacks_total: Some(stack_count),
                    stacks_persisted: Some(completed),
                })
            };
            let (analysis, _) = crate::review_hotspots::analyze_with_repository_hotspots(
                workdir,
                &inventory,
                ReviewOrderRuleInput { table: &table, source: &table_source },
                ReviewHotspotWindow {
                    analyzed_at: saved_at,
                    checkpoint: &|| checkpoint(worker_cancellation.as_ref()),
                },
                local_evidence,
                ReviewAnalysisCallbacks {
                    progress: &mut report,
                    begin: &mut begin,
                    publish: &mut publish,
                },
            )?;
            if let Some(started) = final_stack_persisted_at.get() {
                tracing::info!(
                    elapsed_ms = %started.elapsed().as_millis(),
                    "review analysis post-stack assembly"
                );
            }
            checkpoint(worker_cancellation.as_ref())?;
            let generation =
                generation.ok_or_else(|| invalid(REVIEW_PUBLICATION_GENERATION_MISSING))?;
            Ok((analysis.scope, generation, comparison.reconciliation_digest))
        };
        match repository {
            PreparedRepository::Linked(linked) => {
                let PreparedLinkedRepository { admission, scope, .. } = *linked;
                scope.validate_repository_admission(&admission)?;
                admission.with_binding(|| {
                    let result = analyze(admission.canonical());
                    scope.validate_repository_admission(&admission)?;
                    result
                })
            }
            PreparedRepository::Managed(managed) => {
                let PreparedManagedRepository { root, request, lease, sandbox_bytes } = *managed;
                let _lease = lease;
                git_engine::managed_review::with_managed_review_repository(
                    &root,
                    &request,
                    false,
                    sandbox_bytes,
                    analyze,
                )
            }
        }
    })
    .await
    .map_err(|_| Error::Ipc { detail: REVIEW_ANALYSIS_TASK_ENDED.to_owned() })??;
    checkpoint(cancellation)?;
    let validation_started_at = Instant::now();
    let current = resolve_target(review, store, provider).await?;
    same_target(target, &current)?;
    if current.pull_request.head_oid != target.pull_request.head_oid
        || current.pull_request.base_oid != target.pull_request.base_oid
        || current.repository != target.repository
        || current.account != target.account
    {
        return Err(rejected(ReviewCaptureRejection::HeadMoved));
    }
    tracing::info!(
        elapsed_ms = %validation_started_at.elapsed().as_millis(),
        "review analysis target validation"
    );
    completed_comparison.reconciliation_digest = reconciliation_digest;
    let completion_started_at = Instant::now();
    store
        .complete_review_analysis_publication(
            scope.clone(),
            generation,
            completed_comparison,
            expected_link,
        )
        .await?;
    tracing::info!(
        elapsed_ms = %completion_started_at.elapsed().as_millis(),
        "review analysis publication completion"
    );
    checkpoint(cancellation)?;
    Ok(scope)
}

fn inventory_fence(captured: &CapturedReview) -> ReviewInventoryFence {
    ReviewInventoryFence {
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
    }
}

async fn prepare_repository(
    app_data_dir: PathBuf,
    store: &Arc<store::SqlStore>,
    target: &AnalysisTarget,
    scope: &ReviewAnalysisScope,
    connection: &Connection,
    cancellation: Option<&ReviewPrecomputeCancellation>,
) -> Result<
    (
        git_engine::ManagedReviewRoot,
        git_engine::ManagedReviewRequest,
        git_engine::ManagedReviewLease,
        u64,
    ),
    Error,
> {
    let identity =
        managed_review_identity(&connection.adapter, &target.account, &target.repository)?;
    let number = u64::try_from(target.pull_request.number)
        .map_err(|_| invalid(REVIEW_NUMBER_OUT_OF_RANGE))?;
    let request = crate::review_analysis::managed_review_request(
        &identity,
        &scope.base_oid,
        &scope.head_oid,
        number,
    )?;
    let settings_store = Arc::clone(store);
    let (root, quota_bytes) = tokio::task::spawn_blocking(move || {
        Ok::<_, Error>((
            git_engine::ManagedReviewRoot::open(&app_data_dir)?,
            crate::snapshot_quota::offline_quota_bytes(&settings_store)?,
        ))
    })
    .await
    .map_err(|_| interrupted())??;
    let find_root = root.clone();
    let find_request = request.clone();
    let existing = tokio::task::spawn_blocking(move || {
        git_engine::managed_review::find_managed_review_repository(
            &find_root,
            &find_request,
            quota_bytes,
        )
    })
    .await
    .map_err(|_| interrupted())??;
    if let Some(lease) = existing {
        return Ok((root, request, lease, quota_bytes));
    }
    let login = target.account.login.as_deref().ok_or(Error::ReviewRepository {
        reason: ReviewRepositoryRejection::CredentialUnavailable,
    })?;
    let credentials = connection.adapter.review_repository_credentials(&identity, login).await?;
    let prepare_root = root.clone();
    let prepare_request = request.clone();
    let prepare_cancellation = cancellation.cloned();
    let protected = crate::snapshot_quota::pinned_review_keys(store).await?;
    let lease = tokio::task::spawn_blocking(move || {
        let control = match prepare_cancellation {
            Some(cancellation) => {
                git_engine::ManagedReviewControl::with_checkpoint(Arc::new(move || {
                    cancellation.checkpoint()
                }))
            }
            None => git_engine::ManagedReviewControl::new(),
        }
        .with_protected(protected)
        .with_sandbox_quota(quota_bytes);
        git_engine::ensure_managed_review_repository(
            &prepare_root,
            &prepare_request,
            &credentials,
            &control,
        )
    })
    .await
    .map_err(|_| interrupted())??;
    Ok((root, request, lease, quota_bytes))
}

async fn mark_analyzed(
    root: git_engine::ManagedReviewRoot,
    request: git_engine::ManagedReviewRequest,
    sandbox_bytes: u64,
) -> Result<(), Error> {
    tokio::task::spawn_blocking(move || {
        git_engine::managed_review::with_managed_review_repository(
            &root,
            &request,
            true,
            sandbox_bytes,
            |_| Ok(()),
        )
    })
    .await
    .map_err(|_| interrupted())?
}

async fn revalidate_link(
    repository: &PreparedRepository,
    target: &AnalysisTarget,
    store: &store::SqlStore,
) -> Result<(), Error> {
    if let PreparedRepository::Linked(linked) = repository {
        let PreparedLinkedRepository { admission, scope, link } = linked.as_ref();
        scope.validate_repository_admission(admission)?;
        let current = store
            .find_repository_provider_link_by_provider_repository(target.repository.id.clone())
            .await?;
        if current.as_ref() != Some(link) {
            return Err(Error::ReviewRepository {
                reason: ReviewRepositoryRejection::IdentityMismatch,
            });
        }
    }
    Ok(())
}

enum LinkedCommitsProbe {
    Present,
    Missing,
    Unavailable(Error),
}

async fn probe_linked_commits(
    admission: RepositoryAdmission,
    scope: Arc<RepositoryScope>,
    commit_oids: Vec<String>,
) -> Result<LinkedCommitsProbe, Error> {
    tokio::task::spawn_blocking(move || {
        scope.validate_repository_admission(&admission)?;
        admission.with_binding(|| {
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| invalid(REVIEW_REPOSITORY_PATH_UNAVAILABLE))?;
            let probe = match git_engine::missing_review_commits(path, &commit_oids) {
                Ok(missing) if missing.is_empty() => LinkedCommitsProbe::Present,
                Ok(_) => LinkedCommitsProbe::Missing,
                Err(error) => LinkedCommitsProbe::Unavailable(error),
            };
            scope.validate_repository_admission(&admission)?;
            Ok(probe)
        })
    })
    .await
    .map_err(|_| interrupted())?
}

// see NGG-4270: fetch over the repo's own remote (ssh/https/scp), never the
// HTTPS-only managed review clone remote, which an ssh origin always fails.
async fn fetch_linked_commits(
    admission: RepositoryAdmission,
    scope: Arc<RepositoryScope>,
    connection: &Connection,
    target: &AnalysisTarget,
    store: &Arc<store::SqlStore>,
    current: providers::contract::dto::ChangeRequest,
) -> Result<ReviewCommitFetchOutcome, Error> {
    let identity =
        managed_review_identity(&connection.adapter, &target.account, &target.repository)?;
    let number = u64::try_from(target.pull_request.number)
        .map_err(|_| invalid(REVIEW_NUMBER_OUT_OF_RANGE))?;
    let source_ref = providers::review_capture::change_request_head_ref(
        connection.adapter.scope().instance().kind(),
        number,
    );
    let mut commit_sources = vec![(source_ref, current.head_oid)];
    commit_sources.extend(
        current
            .base_oid
            .map(|oid| (format!("{REVIEW_BRANCH_REF_PREFIX}{}", current.target.ref_name), oid)),
    );
    let remote_url = identity.remote().url().to_owned();
    let account_scope = connection.adapter.scope().clone();
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        scope.validate_repository_admission(&admission)?;
        admission.with_binding(|| {
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| invalid(REVIEW_REPOSITORY_PATH_UNAVAILABLE))?;
            let credentials =
                crate::stack_submission_session::provider_first_credentials_for_account(
                    &store,
                    Path::new(path),
                    Some(account_scope),
                )
                .for_repository(Path::new(path));
            let outcome =
                fetch_review_commits(path, &remote_url, &commit_sources, credentials.as_ref());
            scope.validate_repository_admission(&admission)?;
            outcome
        })
    })
    .await
    .map_err(|_| interrupted())?
}

pub async fn start_review_analysis(
    review: WorkspaceReview,
    app_data_dir: PathBuf,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    repository_scope: Arc<RepositoryScope>,
    observers: ReviewObservers,
    cancellation: Option<&ReviewPrecomputeCancellation>,
) -> Result<ReviewAnalysisManifest, Error> {
    let ReviewObservers { progress: sink, pages } = observers;
    checkpoint(cancellation)?;
    progress(&sink, ReviewRepositoryPhase::Resolving)?;
    let connection = provider.review_capture_connection(&review.connection_id).await?;
    let initial_target = resolve_target(&review, store, provider).await?;
    let linked =
        admitted_linked_review_repository(&initial_target.repository.id, store, &repository_scope)
            .await?;
    let local_inventory = if let Some((_, admission)) = linked.as_ref() {
        let mut commit_oids = vec![initial_target.pull_request.head_oid.as_str().to_owned()];
        commit_oids.extend(
            initial_target.pull_request.base_oid.as_ref().map(|oid| oid.as_str().to_owned()),
        );
        probe_linked_commits(admission.clone(), Arc::clone(&repository_scope), commit_oids).await?
    } else {
        LinkedCommitsProbe::Missing
    };
    let local_inventory = match (local_inventory, linked.as_ref()) {
        (LinkedCommitsProbe::Present, _) => true,
        (LinkedCommitsProbe::Missing, Some((_, admission))) => {
            let repository = identity::RepositoryIdentity::new(
                connection.adapter.scope().clone(),
                identity::RemoteRepositoryId::new(&initial_target.repository.remote_repository_id)?,
                identity::RepositoryLocator::parse(&initial_target.repository.full_path)?,
            );
            let request = connection.adapter.request(&repository, review.number);
            let current = match cancellation {
                Some(cancellation) => cancellation.race(request).await??,
                None => request.await?,
            };
            checkpoint(cancellation)?;
            if current.id != initial_target.pull_request.remote_pull_request_id {
                return Err(rejected(ReviewCaptureRejection::ChangeRequestMismatch));
            }
            let outcome = fetch_linked_commits(
                admission.clone(),
                Arc::clone(&repository_scope),
                &connection,
                &initial_target,
                store,
                current,
            )
            .await;
            checkpoint(cancellation)?;
            repository_scope.validate_repository_admission(admission)?;
            match outcome {
                Ok(ReviewCommitFetchOutcome::NoMatchingRemote) => false,
                Ok(
                    ReviewCommitFetchOutcome::AlreadyPresent | ReviewCommitFetchOutcome::Fetched,
                ) => true,
                Err(error) => {
                    eprintln!("linked repository unavailable for review capture: {error}");
                    false
                }
            }
        }
        (LinkedCommitsProbe::Missing, None) => false,
        (LinkedCommitsProbe::Unavailable(error), _) => {
            eprintln!("linked repository unavailable for review capture: {error}");
            false
        }
    };
    let (mut target, mut captured) = capture(
        &review,
        initial_target,
        store,
        provider,
        &connection,
        cancellation,
        local_inventory,
    )
    .await?;
    if linked.is_none()
        && !matches!(
            captured.inventory_completeness,
            providers::review_capture::ReviewInventoryCompleteness::Complete
        )
    {
        ensure_stored_review_link_available(&target.repository.id, store, &repository_scope)
            .await?;
    }
    let mut fast_capture = local_inventory;
    let selection = loop {
        let selected = if let Some((_, admission)) = linked.as_ref() {
            let fence = inventory_fence(&captured);
            let admission = admission.clone();
            let scope = Arc::clone(&repository_scope);
            tokio::task::spawn_blocking(move || {
                scope.validate_repository_admission(&admission)?;
                admission.with_binding(|| {
                    let path = admission
                        .canonical()
                        .to_str()
                        .ok_or_else(|| invalid(REVIEW_REPOSITORY_PATH_UNAVAILABLE))?;
                    let selection = select_review_inventory(&fence, Some(path))?;
                    scope.validate_repository_admission(&admission)?;
                    Ok(selection)
                })
            })
            .await
            .map_err(|_| interrupted())?
        } else {
            select_review_inventory(&inventory_fence(&captured), None)
        };
        match selected {
            Ok(selection) => break selection,
            Err(Error::ReviewCapture {
                reason: ReviewCaptureRejection::LocalComparisonUnavailable,
            }) if fast_capture => {
                (target, captured) =
                    capture(&review, target, store, provider, &connection, cancellation, false)
                        .await?;
                fast_capture = false;
            }
            Err(error) => return Err(error),
        }
    };
    let (capture, _) = review_capture(
        &target,
        &connection,
        &captured,
        matches!(selection, ReviewInventorySelection::Local),
    )?;
    let scope = capture.scope;
    let order_settings_store = Arc::clone(store);
    let order_settings =
        tokio::task::spawn_blocking(move || store::get_app_settings(order_settings_store.as_ref()))
            .await
            .map_err(|_| interrupted())??;
    let rules = match order_settings {
        Some(settings) => settings.review_order,
        None => ReviewOrderRules::default(),
    };
    let (table, table_source) = rules.resolve(&target.repository.remote_repository_id);
    progress(&sink, ReviewRepositoryPhase::PreparingRepository)?;
    let repository = match (selection, linked) {
        (ReviewInventorySelection::Local, Some((link, admission))) => {
            PreparedRepository::Linked(Box::new(PreparedLinkedRepository {
                admission,
                scope: repository_scope,
                link,
            }))
        }
        (ReviewInventorySelection::Provider, _) => {
            let (root, request, lease, sandbox_bytes) =
                prepare_repository(app_data_dir, store, &target, &scope, &connection, cancellation)
                    .await?;
            PreparedRepository::Managed(Box::new(PreparedManagedRepository {
                root,
                request,
                lease,
                sandbox_bytes,
            }))
        }
        (ReviewInventorySelection::Local, None) => {
            return Err(rejected(ReviewCaptureRejection::LocalRepositoryRequired));
        }
    };
    checkpoint(cancellation)?;
    revalidate_link(&repository, &target, store).await?;
    let current = resolve_target(&review, store, provider).await?;
    same_target(&target, &current)?;
    if current.pull_request.head_oid != target.pull_request.head_oid
        || current.pull_request.base_oid != target.pull_request.base_oid
    {
        return Err(rejected(ReviewCaptureRejection::HeadMoved));
    }
    progress(&sink, ReviewRepositoryPhase::Analyzing)?;
    let expected_file_count = u32::try_from(captured.inventory_provenance.expected_file_count)
        .map_err(|_| invalid(REVIEW_FILE_COUNT_OUT_OF_RANGE))?;
    sink(ReviewRepositoryProgress {
        phase: ReviewRepositoryPhase::Analyzing,
        stage: Some(ReviewAnalysisStage::ProcessingFiles),
        files_done: Some(0),
        files_total: Some(expected_file_count),
        stacks_done: None,
        stacks_total: None,
        stacks_persisted: Some(0),
    })?;
    if let Some(current_scope) = store.current_review_analysis_scope(selector(&target)).await?
        && let Some(manifest) = store.get_review_analysis_manifest(current_scope.clone()).await?
        && manifest.complete
        && manifest.order_rule_digest == table.digest()
        && current_scope.head_oid == captured.before.head_oid
        && current_scope.base_oid == captured.comparison_candidate.oid
    {
        checkpoint(cancellation)?;
        match repository {
            PreparedRepository::Managed(managed) => {
                let PreparedManagedRepository { root, request, lease, sandbox_bytes } = *managed;
                drop(lease);
                mark_analyzed(root, request, sandbox_bytes).await?;
            }
            PreparedRepository::Linked(_) => {}
        }
        progress(&sink, ReviewRepositoryPhase::Complete)?;
        return Ok(manifest);
    }
    let mark_managed = match &repository {
        PreparedRepository::Managed(managed) => {
            Some((managed.root.clone(), managed.request.clone(), managed.sandbox_bytes))
        }
        PreparedRepository::Linked(_) => None,
    };
    let scope = publish(
        ReviewPublication {
            review: &review,
            target: &target,
            captured: &captured,
            connection: &connection,
            table,
            table_source: &table_source,
            store,
            provider,
            sink: &sink,
            pages: pages.as_ref(),
            cancellation,
        },
        repository,
    )
    .await?;
    if let Some((root, request, sandbox_bytes)) = mark_managed {
        mark_analyzed(root, request, sandbox_bytes).await?;
    }
    checkpoint(cancellation)?;
    let manifest =
        store.get_review_analysis_manifest(scope).await?.ok_or_else(|| Error::RecordNotFound {
            table: REVIEW_ANALYSIS_RECORD_TABLE,
            detail: REVIEW_ANALYSIS_NOT_PUBLISHED.to_owned(),
        })?;
    if manifest.scope.head_oid != target.pull_request.head_oid.as_str() {
        return Err(Error::ReviewHeadChanged { reason: REVIEW_HEAD_CHANGED.to_owned() });
    }
    progress(&sink, ReviewRepositoryPhase::Complete)?;
    Ok(manifest)
}
