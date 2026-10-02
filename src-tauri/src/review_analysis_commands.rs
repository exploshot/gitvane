use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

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
    InboxRankingContext, InboxRankingInput, InboxRankingWeights, ProviderPatchCoverage,
    ProviderReviewCandidateSource, ProviderReviewCapture, ProviderReviewFence, ProviderReviewFile,
    ProviderReviewFileStatus, ReviewAnalysisPhaseDurations,
    analyze_pull_request_with_rules_and_publication,
    rank_pull_request_inbox as rank_cached_pull_request_inbox, reconcile_review_capture,
};
use shared_errors::{
    Error, ReviewCaptureRejection, ReviewOrderRuleSource, ReviewRepositoryRejection,
};
use shared_types::{
    DiffFile, InboxRanking, JobId, MAX_REVIEW_NODE_EXPANSION_BATCH, PR_INBOX_LIST_LIMIT,
    PrInboxBucket, PrInboxRow, ReviewAnalysis, ReviewAnalysisManifest, ReviewAnalysisPage,
    ReviewAnalysisScope, ReviewAnalysisStage, ReviewDensity, ReviewFile, ReviewFileLineCoverage,
    ReviewLineUnavailableReason, ReviewNoTextualChangeReason, ReviewNodeExpansion, ReviewNodeId,
    ReviewOrderRuleTable, ReviewOrderRules, ReviewRepositoryPhase, ReviewRepositoryProgress,
    SetReviewDensityRequest, SetReviewNodeExpandedRequest, SetReviewNodesExpandedRequest,
    WorkspaceReview,
};
use tauri::{State, ipc::Channel};

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::blocking_ipc;
use crate::ipc::dispatch::managed_review::{
    RemoteEntry, ReviewCommitFetch, checked_review_file_diff, fetch_missing_review_commits,
    list_remotes, managed_request, missing_review_commits,
};
use crate::ipc::dispatch::{
    GitOperationKind, RepositoryCredentials, run_repository_operation, scheduler,
    with_repository_credentials,
};
use crate::provider_commands::{PROVIDER_ACCOUNT_NOT_CONNECTED, ProviderService};
use crate::pull_request_inbox_commands::{
    PR_INBOX_BUCKETS, account_statuses, every_bucket_filter, provider_account_ids,
};
use crate::review_repository::{
    ResolvedReviewRepository, ReviewRepositoryService, linked_repository, managed_identity,
    progress as send_review_progress, refused as repository_refused,
};
use gitvane_core::pull_requests::normalize_pull_request;
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use workspace_runtime::review_inventory::{
    ReviewInventoryFence, ReviewInventorySelection, ReviewInventorySnapshot,
    select_review_inventory,
};
use workspace_runtime::review_precompute::{
    ReviewPrecomputeCancellation, ReviewPrecomputeProgressSink, ReviewPrecomputeQueue,
    ReviewPrecomputeStatus,
};

const REVIEW_TARGET_NOT_CACHED: &str = "Review target is not present in the local cache";
const REVIEW_REPOSITORY_PATH_MISMATCH: &str =
    "Review repository path does not match the cached provider repository";
const REVIEW_NUMBER_OUT_OF_RANGE: &str = "Review pull request number is out of range";
const REVIEW_NUMBER_MISMATCH: &str = "Fetched pull request number does not match the review";
const REVIEW_CHANGED_FILE_COUNT_OUT_OF_RANGE: &str =
    "Review changed file count exceeds storage range";
const REVIEW_FILE_REPOSITORY_MISMATCH: &str =
    "Review analysis scope does not match the stored pull request";
const REVIEW_MARK_NODE_UNKNOWN: &str = "Review mark node is absent from the current analysis";
const REVIEW_ANALYSIS_RECORD_TABLE: &str = "review_analysis";
const REVIEW_REMOTE_UNRESOLVED: &str =
    "No git remote in this repository matches the review provider repository";
const REVIEW_COMMITS_UNAVAILABLE: &str =
    "The review commits are not available from the provider remote";
const REVIEW_CACHE_HEAL_RETRIES: usize = 1;
const REVIEW_ANALYSIS_PHASE_DURATIONS_PREFIX: &str = "review analysis phase durations";
const DEPENDENCY_REVISION_MISMATCH: &str =
    "Dependency analysis revisions do not match the current review";

fn log_review_analysis_phase_durations(durations: &ReviewAnalysisPhaseDurations) {
    eprintln!(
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

struct ResolvedReviewFile {
    scope: ReviewAnalysisScope,
    publication: store::ReviewPublicationBaseline,
    file: ReviewFile,
    repository: Arc<ResolvedReviewRepository>,
    repository_record: store::ProviderRepositoryRecord,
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
        resolve_review_record(review, store, provider).await?;
    let repository_access = linked_repository(store, &repository.id).await?.map(Arc::new);
    Ok(ResolvedReviewTarget { account, repository, pull_request, repository_access })
}

async fn resolve_review_record(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<
    (store::ProviderAccountRecord, store::ProviderRepositoryRecord, store::PullRequestRecord),
    IpcError,
> {
    let (account, repository, number) =
        resolve_review_repository_record(review, store, provider).await?;
    let pull_request = store
        .find_pull_request_by_provider_repository_and_number(repository.id.clone(), number)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::from(invalid(REVIEW_TARGET_NOT_CACHED)))?;
    Ok((account, repository, pull_request))
}

async fn resolve_review_repository_record(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<(store::ProviderAccountRecord, store::ProviderRepositoryRecord, i32), IpcError> {
    let number = i32::try_from(review.number)
        .map_err(|_| IpcError::from(invalid(REVIEW_NUMBER_OUT_OF_RANGE)))?;
    if number <= 0 {
        return Err(IpcError::from(invalid(REVIEW_NUMBER_OUT_OF_RANGE)));
    }
    let (identity, registered_account_id) = provider
        .registered_connected_account_identity(&review.connection_id)
        .await
        .map_err(IpcError::from)?;
    let account = find_account(store, identity).await.map_err(IpcError::from)?;
    if account.id != registered_account_id {
        return Err(IpcError::from(invalid(PROVIDER_ACCOUNT_NOT_CONNECTED)));
    }
    provider
        .require_connection_registered_account(&review.connection_id, &account.id)
        .await
        .map_err(IpcError::from)?;
    let repository = store
        .find_provider_repository_by_remote_id(account.id.clone(), review.remote_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::from(invalid(REVIEW_TARGET_NOT_CACHED)))?;
    if !repository.full_path.eq_ignore_ascii_case(&review.full_path) {
        return Err(IpcError::from(invalid(REVIEW_REPOSITORY_PATH_MISMATCH)));
    }
    Ok((account, repository, number))
}

pub(crate) async fn resolve_review_pull_request_id_impl(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<String, IpcError> {
    let (_, repository, number) = resolve_review_repository_record(review, store, provider).await?;
    if let Some(pull_request) = store
        .find_pull_request_by_provider_repository_and_number(repository.id.clone(), number)
        .await
        .map_err(IpcError::from)?
    {
        return Ok(pull_request.id.as_str().to_string());
    }

    let connection = provider.connection(&review.connection_id).await.map_err(IpcError::from)?;
    let repository_identity = identity::RepositoryIdentity::new(
        connection.adapter.scope().clone(),
        identity::RemoteRepositoryId::new(&review.remote_id).map_err(IpcError::from)?,
        identity::RepositoryLocator::parse(&repository.full_path).map_err(IpcError::from)?,
    );
    let request = connection
        .adapter
        .request(&repository_identity, review.number)
        .await
        .map_err(IpcError::from)?;
    if request.number != review.number {
        return Err(IpcError::from(invalid(REVIEW_NUMBER_MISMATCH)));
    }
    let changes_count = request
        .changed_files
        .map(i64::try_from)
        .transpose()
        .map_err(|_| IpcError::from(invalid(REVIEW_CHANGED_FILE_COUNT_OUT_OF_RANGE)))?;
    let facts = store::PullRequestFacts {
        presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
            is_stacked: request.native_stack.is_some(),
            changes_count: changes_count.is_some(),
            head_ref_name: true,
            base_ref_name: true,
            ..Default::default()
        },
        is_stacked: request.native_stack.as_ref().map(|_| true),
        changes_count,
        head_ref_name: Some(request.source.ref_name),
        base_ref_name: Some(request.target.ref_name),
        ..Default::default()
    };
    let record = store::PullRequestRecord {
        id: store::RecordId::generate().map_err(IpcError::from)?,
        provider_repository_id: repository.id,
        remote_pull_request_id: request.id,
        number,
        title: request.title,
        state: match request.state {
            providers::contract::dto::ChangeRequestState::Open => store::PullRequestState::Open,
            providers::contract::dto::ChangeRequestState::Merged => store::PullRequestState::Merged,
            providers::contract::dto::ChangeRequestState::Closed => store::PullRequestState::Closed,
            providers::contract::dto::ChangeRequestState::Locked => store::PullRequestState::Locked,
        },
        head_oid: store::CommitOid::parse(&request.head_oid).map_err(IpcError::from)?,
        fetched_at: current_time().map_err(IpcError::from)?,
        base_oid: request
            .base_oid
            .as_deref()
            .map(store::CommitOid::parse)
            .transpose()
            .map_err(IpcError::from)?,
        author: Some(request.author),
        labels: None,
        review_decision: None,
        provider_updated_at: Some(request.updated_at.epoch_seconds()),
        facts,
    };
    let id = store.insert_review_pull_request_if_missing(record).await.map_err(IpcError::from)?;
    Ok(id.as_str().to_string())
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

pub(crate) async fn validate_review_mark_scope(
    review: &WorkspaceReview,
    scope: &ReviewAnalysisScope,
    node_id: Option<&ReviewNodeId>,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<Option<String>, IpcError> {
    let target = resolve_review_target(review, store, provider).await?;
    let current_scope = store
        .current_review_analysis_scope(selector(&target))
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED))?;
    if current_scope != *scope {
        return Err(IpcError::from(invalid(REVIEW_FILE_REPOSITORY_MISMATCH)));
    }
    require_current_order_rule_digest(&target, scope, store).await?;
    match node_id {
        Some(ReviewNodeId::File { file_id }) => {
            if store
                .get_review_analysis_file(scope.clone(), file_id.clone())
                .await
                .map_err(IpcError::from)?
                .is_some()
            {
                return Ok(None);
            }
        }
        Some(ReviewNodeId::Section { file_id, section_id }) => {
            if let Some(section) = store
                .get_review_analysis_file(scope.clone(), file_id.clone())
                .await
                .map_err(IpcError::from)?
                .and_then(|file| file.section_tree)
                .and_then(|tree| {
                    tree.sections.into_iter().find(|section| &section.id == section_id)
                })
            {
                return Ok(Some(section.content_anchor));
            }
        }
        None => {
            return store
                .get_review_analysis_manifest(scope.clone())
                .await
                .map_err(IpcError::from)?
                .map(|_| None)
                .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED));
        }
    }
    if !store.has_review_analysis(scope.clone()).await.map_err(IpcError::from)? {
        return Err(IpcError::not_found(REVIEW_TARGET_NOT_CACHED));
    }
    Err(IpcError::from(invalid(REVIEW_MARK_NODE_UNKNOWN)))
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
    access.run(|_| Ok(())).await
}

async fn find_account(
    store: &store::SqlStore,
    identity: ConnectedAccountIdentity,
) -> Result<store::ProviderAccountRecord, Error> {
    store
        .find_provider_account_by_natural_key(
            identity.provider_kind,
            identity.host,
            identity.origin.canonical(),
            identity.remote_account_id,
        )
        .await?
        .ok_or_else(|| invalid(REVIEW_TARGET_NOT_CACHED))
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

fn capture_source(source: ReviewComparisonBaseSource) -> ProviderReviewCandidateSource {
    match source {
        ReviewComparisonBaseSource::GithubPinnedCompare => {
            ProviderReviewCandidateSource::GithubPinnedCompare
        }
        ReviewComparisonBaseSource::GitlabDiffRefs => ProviderReviewCandidateSource::GitlabDiffRefs,
    }
}

fn candidate_metadata(capture: &CapturedReview) -> String {
    let source = match capture.comparison_candidate.source {
        ReviewComparisonBaseSource::GithubPinnedCompare => "githubPinnedCompare",
        ReviewComparisonBaseSource::GitlabDiffRefs => "gitlabDiffRefs",
    };
    match &capture.selected_version {
        Some(version) => {
            format!(r#"{{"candidateSource":"{source}","selectedVersionId":{}}}"#, version.id)
        }
        None => format!(r#"{{"candidateSource":"{source}"}}"#),
    }
}

fn coverage(
    file: &providers::review_capture::CapturedReviewFile,
) -> Result<ProviderPatchCoverage, Error> {
    match file.coverage {
        ReviewPatchCoverage::Complete => {
            let patch = file
                .file
                .patch
                .as_deref()
                .ok_or_else(|| invalid("Complete provider review patch is absent"))?;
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
    let scope = ReviewAnalysisScope {
        provider_kind: captured.identity.provider_kind,
        provider_account_id: target.account.id.as_str().to_string(),
        provider_repository_id: target.repository.id.as_str().to_string(),
        pull_request_id: target.pull_request.id.as_str().to_string(),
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
    let review_capture = ProviderReviewCapture {
        scope,
        candidate_base_oid: captured.comparison_candidate.oid.clone(),
        candidate_source: capture_source(captured.comparison_candidate.source),
        before: ProviderReviewFence {
            target_repository_id: target.repository.id.as_str().to_string(),
            target_ref: captured.before.target_ref.clone(),
            target_tip_oid: captured.before.target_tip.clone(),
            head_oid: captured.before.head_oid.clone(),
        },
        after: ProviderReviewFence {
            target_repository_id: target.repository.id.as_str().to_string(),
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
        target_provider_repository_id: target.repository.id.as_str().to_string(),
        target_ref: captured.before.target_ref.clone(),
        target_tip_oid: captured.before.target_tip.clone(),
        head_oid: captured.before.head_oid.clone(),
        effective_base_oid: captured.comparison_candidate.oid.clone(),
        reconciliation_digest: String::new(),
        candidate_metadata: candidate_metadata(&captured),
        captured_at: current_time()?,
    };
    Ok((review_capture, comparison))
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
    let (scope, generation, reconciliation_digest) = access
        .run(move |_| -> shared_errors::Result<_> {
            if let Some(cancellation) = &worker_cancellation {
                cancellation.checkpoint()?;
            }
            let reconciled = reconcile_review_capture(&workdir, capture)?;
            let inventory = reconciled.inventory;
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
            let (analysis, durations) = analyze_pull_request_with_rules_and_publication(
                &workdir,
                &inventory,
                &table,
                &table_source,
                &mut report,
                &mut begin,
                &mut publish,
            )?;
            drop(begin);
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
    publication
        .store
        .complete_review_analysis_publication(scope.clone(), generation, completed_comparison)
        .await
        .map_err(IpcError::from)?;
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
        return access.run(|_| Ok(())).await;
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
    let fetch_path = access.path_string().map_err(IpcError::from)?;
    let credentials = Arc::clone(credentials);
    let outstanding = run_repository_operation(
        repository_access(target)?.path_string().map_err(IpcError::from)?,
        GitOperationKind::TransportMutation,
        move || {
            with_repository_credentials(
                credentials.as_ref(),
                std::path::Path::new(&fetch_path),
                |source| fetch_missing_review_commits(&fetch_path, &request, source),
            )
        },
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
        run_repository_operation(operation_path, GitOperationKind::Read, move || {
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
        repository_access(&target)?.analyzed().await?;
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
    repository_access(&target)?.analyzed().await?;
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
) -> Result<ReviewAnalysisManifest, IpcError> {
    let target = resolve_review_target(&review, &store, &provider).await?;
    let (table, _) = review_order_table_for(&target, &store).await?;
    let head_oid = target.pull_request.head_oid.as_str().to_owned();
    let queued_review = review.clone();
    let work_store = Arc::clone(&store);
    let work_provider = Arc::clone(&provider);
    let work_credentials = Arc::clone(&credentials);
    let work_service = Arc::clone(&service);
    let status = queue
        .enqueue_current_with_subscription(
            &store,
            target.account.id.as_str().to_owned(),
            target.pull_request.id.as_str().to_owned(),
            head_oid.clone(),
            table.digest(),
            move |sink, cancellation| {
                review_precompute_work(
                    queued_review,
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
    let mut status = status.ok_or_else(|| IpcError::from(Error::ReviewAnalysisCancelled))?;
    loop {
        let update = status.borrow_and_update().clone();
        match update {
            ReviewPrecomputeStatus::Progress(update) => {
                progress.send(update).map_err(|_| {
                    IpcError::from(repository_refused(ReviewRepositoryRejection::Interrupted))
                })?;
            }
            ReviewPrecomputeStatus::Finished(result) => {
                result.map_err(IpcError::from)?;
                let manifest = get_review_analysis_manifest_with_progress(
                    review,
                    store.inner(),
                    &provider,
                    &service,
                    &progress,
                    false,
                )
                .await?;
                if manifest.scope.head_oid != head_oid {
                    return Err(IpcError::from(invalid("review head changed during precompute")));
                }
                return Ok(manifest);
            }
            ReviewPrecomputeStatus::Cancelled => {
                return Err(IpcError::from(Error::ReviewAnalysisCancelled));
            }
        }
        status
            .changed()
            .await
            .map_err(|_| IpcError::from(invalid("review precompute status closed")))?;
    }
}

async fn load_review_analysis_scope(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    _service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
    emit_resolving: bool,
) -> Result<(ReviewAnalysisScope, ResolvedReviewTarget), IpcError> {
    if emit_resolving {
        send_review_progress(progress, ReviewRepositoryPhase::Resolving)?;
    }
    let target = resolve_review_target(&review, store, provider).await?;
    let scope = store
        .current_review_analysis_scope(selector(&target))
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED))?;
    let current = resolve_review_target(&review, store, provider).await?;
    require_stable_review_identity(&target, &current).map_err(IpcError::from)?;
    if target.pull_request.head_oid != current.pull_request.head_oid
        || target.pull_request.base_oid != current.pull_request.base_oid
        || scope.head_oid != current.pull_request.head_oid.as_str()
    {
        return Err(IpcError::not_found(REVIEW_TARGET_NOT_CACHED));
    }
    require_current_order_rule_digest(&target, &scope, store).await?;
    Ok((scope, target))
}

async fn require_current_order_rule_digest(
    target: &ResolvedReviewTarget,
    scope: &ReviewAnalysisScope,
    store: &Arc<store::SqlStore>,
) -> Result<(), IpcError> {
    let (table, _) = review_order_table_for(target, store).await?;
    let digest = store
        .get_review_analysis_order_rule_digest(scope.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED))?;
    if digest != table.digest() {
        return Err(IpcError::not_found(REVIEW_TARGET_NOT_CACHED));
    }
    Ok(())
}

async fn load_review_analysis_manifest(
    review: WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
    emit_resolving: bool,
) -> Result<ReviewAnalysisManifest, IpcError> {
    let (scope, _) =
        load_review_analysis_scope(review, store, provider, service, progress, emit_resolving)
            .await?;
    store
        .get_review_analysis_manifest(scope)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED))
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
) -> Result<ReviewAnalysisManifest, IpcError> {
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
    if matches!(&result, Err(error) if error.code == IpcErrorCode::NotFound)
        || matches!(&result, Ok(manifest) if !manifest.complete && !running)
    {
        let key = target.pull_request.id.as_str().to_owned();
        let head_oid = target.pull_request.head_oid.as_str().to_owned();
        let account_id = target.account.id.as_str().to_owned();
        let queued = queue
            .enqueue_current_with_progress(
                &store,
                account_id,
                key.clone(),
                head_oid.clone(),
                order_rule_digest,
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
            queue.record_failure(&key, &head_oid, error).map_err(IpcError::from)?;
            let failure =
                queue.failure(&key, &head_oid).map_err(IpcError::from)?.ok_or_else(|| {
                    IpcError::from(invalid("review precompute failure was not retained"))
                })?;
            return Err(IpcError::from(failure));
        }
    }
    result
}

pub(crate) async fn get_review_analysis_page_impl(
    review: WorkspaceReview,
    ordinal: u32,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    progress: &Channel<ReviewRepositoryProgress>,
) -> Result<ReviewAnalysisPage, IpcError> {
    let (scope, _) =
        load_review_analysis_scope(review, store, provider, service, progress, true).await?;
    let page = store
        .get_review_analysis_page(scope, ordinal)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(REVIEW_TARGET_NOT_CACHED))?;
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

fn project_review_file(
    repo_path: &str,
    scope: &ReviewAnalysisScope,
    file: &ReviewFile,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<shared_types::DiffFile>, Error> {
    if matches!(file.line_coverage, ReviewFileLineCoverage::Unavailable { .. }) {
        return Ok(None);
    }
    checked_review_file_diff(
        repo_path,
        &scope.base_oid,
        &scope.head_oid,
        &file.path,
        file.previous_path.as_deref(),
        checkpoint,
    )
}

async fn resolve_review_file(
    scope: ReviewAnalysisScope,
    file_id: &str,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
    context: &crate::ipc::dispatch::JobContext,
) -> Result<Option<ResolvedReviewFile>, Error> {
    context.checkpoint()?;
    require_scope_account(provider, &scope).await?;
    let current_scope = store
        .current_review_analysis_scope(crate::review_repository::card_selector(&scope))
        .await?;
    if current_scope.as_ref() != Some(&scope) {
        return Ok(None);
    }
    let publication =
        store.snapshot_review_publication(crate::review_repository::card_selector(&scope)).await?;
    let provider_account_id = store::RecordId::parse(&scope.provider_account_id)?;
    let provider_repository_id = store::RecordId::parse(&scope.provider_repository_id)?;
    let pull_request_id = store::RecordId::parse(&scope.pull_request_id)?;
    let repository = store
        .find_provider_repository(provider_repository_id.clone())
        .await?
        .ok_or_else(|| invalid(REVIEW_FILE_REPOSITORY_MISMATCH))?;
    let pull_request = store
        .find_pull_request(pull_request_id)
        .await?
        .ok_or_else(|| invalid(REVIEW_FILE_REPOSITORY_MISMATCH))?;
    if repository.provider_account_id != provider_account_id
        || pull_request.provider_repository_id != provider_repository_id
        || pull_request.state != store::PullRequestState::Open
        || pull_request.head_oid.as_str() != scope.head_oid
    {
        return Ok(None);
    }
    let rules = match store::get_app_settings(store.as_ref())? {
        Some(settings) => settings.review_order,
        None => ReviewOrderRules::default(),
    };
    let (table, _) = rules.resolve(&repository.remote_repository_id);
    let stored_digest = store.get_review_analysis_order_rule_digest(scope.clone()).await?;
    if stored_digest.as_deref() != Some(table.digest().as_str()) {
        return Err(Error::RecordNotFound {
            table: REVIEW_ANALYSIS_RECORD_TABLE,
            detail: REVIEW_TARGET_NOT_CACHED.to_owned(),
        });
    }
    let Some(file) = store.get_review_analysis_file(scope.clone(), file_id.to_owned()).await?
    else {
        return Ok(None);
    };
    let access = match linked_repository(store, &provider_repository_id).await? {
        Some(linked) => linked,
        None => {
            let accounts = provider.registered_inbox_accounts().await?;
            let registered = accounts
                .iter()
                .find(|account| account.provider_account_id == provider_account_id)
                .ok_or_else(|| repository_refused(ReviewRepositoryRejection::IdentityMismatch))?;
            let connection = provider.review_capture_connection(&registered.connection_id).await?;
            let account = store
                .find_provider_account(provider_account_id)
                .await?
                .ok_or_else(|| repository_refused(ReviewRepositoryRejection::IdentityMismatch))?;
            let identity = managed_identity(&connection, &account, &repository)?;
            let number = u64::try_from(pull_request.number)
                .map_err(|_| invalid(REVIEW_NUMBER_OUT_OF_RANGE))?;
            let request = managed_request(&identity, &scope, number)?;
            service.open(request, scope.clone(), context.clone()).await?
        }
    };
    Ok(Some(ResolvedReviewFile {
        scope,
        publication,
        file,
        repository: Arc::new(access),
        repository_record: repository,
    }))
}

pub(crate) async fn get_review_file_diff_impl(
    scope: ReviewAnalysisScope,
    file_id: String,
    job: JobId,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<Option<shared_types::DiffFile>, IpcError> {
    scheduler()
        .run_read_async(job, |context| async move {
            get_review_file_diff_within(scope, file_id, store, provider, service, context).await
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
    let Some(resolved) =
        resolve_review_file(scope.clone(), &file_id, store, provider, service, &context).await?
    else {
        return Ok(None);
    };
    context.checkpoint()?;
    let projection_scope = resolved.scope.clone();
    let projection_file = resolved.file.clone();
    let diff = resolved
        .repository
        .run_in_context(context.clone(), move |path, context| {
            let repository_path = path
                .to_str()
                .ok_or_else(|| repository_refused(ReviewRepositoryRejection::UnsafeDirectory))?;
            project_review_file(repository_path, &projection_scope, &projection_file, &|| {
                context.checkpoint()
            })
        })
        .await?;
    context.checkpoint()?;
    require_scope_account(provider, &scope).await?;
    let current = store
        .current_review_analysis_scope(store::ReviewPublicationSelector {
            provider_account_id: scope.provider_account_id.clone(),
            provider_repository_id: scope.provider_repository_id.clone(),
            pull_request_id: scope.pull_request_id.clone(),
        })
        .await?;
    if current.as_ref() != Some(&scope) {
        return Ok(None);
    }
    let pull_request_id = store::RecordId::parse(&scope.pull_request_id)?;
    let Some(pull_request) = store.find_pull_request(pull_request_id).await? else {
        return Ok(None);
    };
    if pull_request.state != store::PullRequestState::Open
        || pull_request.head_oid.as_str() != scope.head_oid
    {
        return Ok(None);
    }
    if store.snapshot_review_publication(crate::review_repository::card_selector(&scope)).await?
        != resolved.publication
    {
        return Ok(None);
    }
    let repository_id = store::RecordId::parse(&scope.provider_repository_id)?;
    let current_repository = store.find_provider_repository(repository_id.clone()).await?;
    if current_repository.as_ref() != Some(&resolved.repository_record)
        || pull_request.provider_repository_id != repository_id
    {
        return Ok(None);
    }
    let linked = linked_repository(store, &repository_id).await?;
    match (resolved.repository.as_ref(), linked) {
        (ResolvedReviewRepository::Linked { .. }, Some(current))
            if resolved.repository.same_identity(&current) =>
        {
            Ok(diff)
        }
        (ResolvedReviewRepository::Managed { .. }, None) => Ok(diff),
        _ => Ok(None),
    }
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

fn inbox_identity(row: &PrInboxRow) -> (String, String, String) {
    (
        row.provider_account_id.clone(),
        row.repository_remote_id.clone(),
        row.pull_request.remote_pull_request_id.clone(),
    )
}

fn inbox_rows(
    listing: store::PullRequestInboxListing,
    connections: &BTreeMap<store::RecordId, String>,
    review_requested_from_me: Option<bool>,
    inputs: &mut BTreeMap<(String, String, String), InboxRankingInput>,
) -> Result<(), Error> {
    for row in listing.rows {
        let connection_id = connections
            .get(&row.provider_account_id)
            .ok_or_else(|| invalid("Cached inbox row belongs to an inactive provider account"))?;
        let change_size_too_large = gitvane_core::pull_requests::is_gitlab_change_size_too_large(
            row.provider_kind,
            &row.pull_request.facts,
            &row.pull_request.head_oid,
            row.pull_request.base_oid.as_ref(),
        );
        let rendered = PrInboxRow {
            ci_status: row.pull_request.facts.ci_status.clone(),
            additions: row.pull_request.facts.additions,
            deletions: row.pull_request.facts.deletions,
            changes_count: row.pull_request.facts.changes_count,
            change_size_too_large,
            pull_request: normalize_pull_request(row.pull_request),
            is_draft: row.is_draft,
            connection_id: connection_id.clone(),
            provider_account_id: row.provider_account_id.as_str().to_string(),
            provider_kind: match row.provider_kind {
                store::StoredProviderKind::GitHub => shared_types::provider::ProviderKind::GitHub,
                store::StoredProviderKind::GitLab => shared_types::provider::ProviderKind::GitLab,
            },
            provider_host: row.provider_host.as_str().to_string(),
            repository_remote_id: row.repository_remote_id,
            repository_full_path: row.repository_full_path,
        };
        let key = inbox_identity(&rendered);
        inputs
            .entry(key)
            .and_modify(|input| {
                if review_requested_from_me == Some(true) {
                    input.review_requested_from_me = Some(true);
                }
            })
            .or_insert(InboxRankingInput {
                row: rendered,
                review_requested_from_me,
                mentioned_me: None,
                ci_urgency: None,
                additions: None,
                deletions: None,
                configured_teammate_author: None,
            });
    }
    Ok(())
}

pub(crate) async fn rank_pull_request_inbox_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<InboxRanking, IpcError> {
    let accounts = provider.registered_inbox_accounts().await.map_err(IpcError::from)?;
    let ids = provider_account_ids(&accounts);
    let connections = accounts
        .iter()
        .map(|account| (account.provider_account_id.clone(), account.connection_id.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut inputs = BTreeMap::new();
    let mut states = Vec::new();
    let mut truncated = false;
    for bucket in PR_INBOX_BUCKETS {
        let listing = store
            .list_pull_request_inbox(
                ids.clone(),
                bucket.into(),
                every_bucket_filter(),
                PR_INBOX_LIST_LIMIT,
            )
            .await
            .map_err(IpcError::from)?;
        truncated |= listing.truncated;
        states.extend(listing.states.clone());
        inbox_rows(
            listing,
            &connections,
            (bucket == PrInboxBucket::ReviewRequested).then_some(true),
            &mut inputs,
        )
        .map_err(IpcError::from)?;
    }
    let active_ids = ids.into_iter().collect::<BTreeSet<_>>();
    for input in inputs.values_mut() {
        if !active_ids.contains(
            &store::RecordId::parse(&input.row.provider_account_id).map_err(IpcError::from)?,
        ) {
            return Err(IpcError::from(invalid(
                "Cached inbox row belongs to an inactive provider account",
            )));
        }
        let teammates = store
            .list_configured_review_teammates(input.row.provider_account_id.clone())
            .await
            .map_err(IpcError::from)?;
        input.configured_teammate_author = input
            .row
            .pull_request
            .author
            .as_ref()
            .map(|author| teammates.iter().any(|teammate| teammate == author));
    }
    let clock = SystemClock;
    let statuses = account_statuses(store, &accounts, &states, &[], &clock, &HashMap::new())
        .await
        .map_err(IpcError::from)?;
    rank_cached_pull_request_inbox(
        &inputs.into_values().collect::<Vec<_>>(),
        &InboxRankingContext {
            evaluated_at: clock.unix_seconds().map_err(IpcError::from)?,
            weights: InboxRankingWeights::default(),
            accounts: statuses,
            truncated,
        },
    )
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
