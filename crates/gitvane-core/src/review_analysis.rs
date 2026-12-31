use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::{
    identity,
    time::{Clock, SystemClock},
};
pub use review_analysis::HunkWalk;
pub use review_analysis::{FitGap, FitReport, LocalAnalysis};
use review_analysis::{
    InboxRankingContext, InboxRankingInput, InboxRankingWeights,
    rank_pull_request_inbox as rank_cached_pull_request_inbox,
};
use shared_errors::Error;
use shared_types::{
    DiffFile, InboxRanking, LocalChange, PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxRow,
    PrQueryState, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisScope, ReviewFile,
    ReviewFileLineCoverage, ReviewNodeId, ReviewOrderRules, ReviewRepositoryProgress,
    WorkspaceReview,
};
use workspace_runtime::pull_request_inbox_sweep::PR_INBOX_BUCKETS;
use workspace_runtime::repository_scope::{RepositoryAdmission, RepositoryScope};

use crate::provider_service::ProviderService;
use crate::pull_request_inbox::{account_statuses, every_bucket_filter, provider_account_ids};
use crate::pull_requests::normalize_pull_request;
use crate::review_drafts::ConnectedAccountIdentity;
use crate::stack_convert::stored_provider_kind_to_dto as review_provider_kind;

const REVIEW_TARGET_NOT_CACHED: &str = "Review target is not present in the local cache";
const REVIEW_ACCOUNT_RECORD_TABLE: &str = "provider_account";
const REVIEW_REPOSITORY_RECORD_TABLE: &str = "provider_repository";
const REVIEW_PULL_REQUEST_RECORD_TABLE: &str = "pull_request";
const REVIEW_ACCOUNT_NOT_CACHED: &str = "Review provider account is not present in the local cache";
const REVIEW_REPOSITORY_NOT_CACHED: &str =
    "Review provider repository is not present in the local cache";
const REVIEW_PULL_REQUEST_NOT_CACHED: &str =
    "Review pull request is not present in the local cache";
const REVIEW_REPOSITORY_PATH_MISMATCH: &str =
    "Review repository path does not match the cached provider repository";
const REVIEW_NUMBER_OUT_OF_RANGE: &str = "Review pull request number is out of range";
const REVIEW_NUMBER_MISMATCH: &str = "Fetched pull request number does not match the review";
const REVIEW_CHANGED_FILE_COUNT_OUT_OF_RANGE: &str =
    "Review changed file count exceeds storage range";
const REVIEW_FILE_REPOSITORY_MISMATCH: &str =
    "Review analysis scope does not match the stored pull request";
const REVIEW_MARK_PATH_INVALID: &str = "Review mark file path is invalid";
const REVIEW_MARK_NODE_UNKNOWN: &str = "Review mark node is absent from the current analysis";
const REVIEW_ANALYSIS_RECORD_TABLE: &str = "review_analysis";
const REVIEW_DIFF_TASK_ENDED: &str = "review file diff task ended";
const REVIEW_REPOSITORY_UNAVAILABLE: &str = "Review repository is unavailable";

pub fn managed_review_identity(
    adapter: &crate::provider_adapter::Adapter,
    account: &store::ProviderAccountRecord,
    repository: &store::ProviderRepositoryRecord,
) -> Result<providers::review_repository::ReviewRepositoryIdentity, Error> {
    use providers::review_repository::{CachedReviewRepository, ReviewRepositoryIdentity};
    use shared_errors::ReviewRepositoryRejection;

    let scope = adapter.scope();
    if scope.account().as_str() != account.remote_account_id
        || repository.provider_account_id != account.id
    {
        return Err(Error::ReviewRepository {
            reason: ReviewRepositoryRejection::IdentityMismatch,
        });
    }
    let cached = CachedReviewRepository {
        scope: scope.clone(),
        host: account.host.as_str().to_owned(),
        remote_id: repository.remote_repository_id.clone(),
        full_path: repository.full_path.clone(),
    };
    let identity = identity::RepositoryIdentity::new(
        scope.clone(),
        identity::RemoteRepositoryId::new(&cached.remote_id)?,
        identity::RepositoryLocator::parse(&cached.full_path)?,
    );
    let full_path = identity.locator().full_path();
    let segments: Vec<_> = full_path.split('/').collect();
    let web_url = scope.instance().web_origin().resolve(&segments, &[])?;
    ReviewRepositoryIdentity::derive(&cached, scope, &identity, web_url.as_str())
}

pub fn managed_review_request(
    identity: &providers::review_repository::ReviewRepositoryIdentity,
    base_oid: &str,
    head_oid: &str,
    number: u64,
) -> Result<git_engine::ManagedReviewRequest, Error> {
    use shared_errors::ReviewRepositoryRejection;

    let base = store::CommitOid::parse(base_oid)?;
    let head = store::CommitOid::parse(head_oid)?;
    Ok(git_engine::ManagedReviewRequest {
        key: identity.key().clone(),
        remote: identity.remote().clone(),
        base: base.as_str().parse().map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::MissingCommit,
        })?,
        head: head.as_str().parse().map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::MissingCommit,
        })?,
        head_ref: providers::review_capture::change_request_head_ref(
            identity.scope().instance().kind(),
            number,
        ),
        range_commits: 0,
    })
}

pub enum ReviewFileRepository {
    Linked { admission: Box<RepositoryAdmission>, scope: Arc<RepositoryScope> },
    Managed { root: git_engine::ManagedReviewRoot, request: Box<git_engine::ManagedReviewRequest> },
}

fn unavailable_linked_repository(error: &Error) -> bool {
    error.is_repository_unavailable()
        || matches!(
            error,
            Error::RepositoryNotInSession { .. }
                | Error::Repo { .. }
                | Error::ReviewRepository { .. }
                | Error::Validation { .. }
        )
}

pub(crate) fn admitted_linked_repository(
    scope: &RepositoryScope,
    common: &Path,
) -> Result<Option<RepositoryAdmission>, Error> {
    let path = match scope.admitted_worktree_for_common_directory(common) {
        Ok(path) => path,
        Err(error) if unavailable_linked_repository(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    match scope.admit(&path) {
        Ok(admission) if admission.common() == common => Ok(Some(admission)),
        Ok(_) => Ok(None),
        Err(error) if unavailable_linked_repository(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

pub async fn admitted_linked_review_repository(
    repository_id: &store::RecordId,
    store: &store::SqlStore,
    repository_scope: &RepositoryScope,
) -> Result<Option<(store::RepositoryProviderLinkRecord, RepositoryAdmission)>, Error> {
    let Some(link) =
        store.find_repository_provider_link_by_provider_repository(repository_id.clone()).await?
    else {
        return Ok(None);
    };
    let Some(local) = store.find_repository(link.local_repository_id.clone()).await? else {
        return Ok(None);
    };
    let common = PathBuf::from(local.canonical_git_dir.as_str());
    Ok(admitted_linked_repository(repository_scope, &common)?.map(|admission| (link, admission)))
}

pub async fn ensure_stored_review_link_available(
    repository_id: &store::RecordId,
    store: &store::SqlStore,
    repository_scope: &RepositoryScope,
) -> Result<(), Error> {
    let Some(link) =
        store.find_repository_provider_link_by_provider_repository(repository_id.clone()).await?
    else {
        return Ok(());
    };
    let local = store
        .find_repository(link.local_repository_id)
        .await?
        .ok_or(Error::RepositoryNotInSession { path: None })?;
    let common = PathBuf::from(local.canonical_git_dir.as_str());
    std::fs::metadata(&common)
        .map_err(|_| Error::RepositoryPathUnavailable { path: common.clone() })?;
    let path = repository_scope.admitted_worktree_for_common_directory(&common)?;
    let admission = repository_scope.admit(&path)?;
    if admission.common() != common.as_path() {
        return Err(Error::RepositoryNotInSession { path: Some(common) });
    }
    Ok(())
}

pub async fn resolve_review_file_repository(
    scope: &ReviewAnalysisScope,
    repository: &store::ProviderRepositoryRecord,
    pull_request: &store::PullRequestRecord,
    app_data_dir: &Path,
    store: &store::SqlStore,
    provider: &ProviderService,
    repository_scope: Arc<RepositoryScope>,
) -> Result<Option<ReviewFileRepository>, Error> {
    let repository_id = store::RecordId::parse(&scope.provider_repository_id)?;
    if let Some((_, admission)) =
        admitted_linked_review_repository(&repository_id, store, &repository_scope).await?
    {
        let present = admission.with_binding(|| {
            let path = admitted_path(&admission, REVIEW_REPOSITORY_UNAVAILABLE)?;
            git_engine::review_commit_pair_present(path, &scope.base_oid, &scope.head_oid)
        });
        match present {
            Ok(true) => {
                return Ok(Some(ReviewFileRepository::Linked {
                    admission: Box::new(admission),
                    scope: repository_scope,
                }));
            }
            Ok(false) => {}
            Err(error) if unavailable_linked_repository(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let account_id = store::RecordId::parse(&scope.provider_account_id)?;
    let account = store.find_provider_account(account_id.clone()).await?.ok_or_else(missing)?;
    let registered = provider
        .registered_inbox_accounts()
        .await?
        .into_iter()
        .find(|candidate| candidate.provider_account_id == account_id)
        .ok_or_else(|| invalid(REVIEW_REPOSITORY_UNAVAILABLE))?;
    let connection = provider.review_capture_connection(&registered.connection_id).await?;
    let identity = managed_review_identity(&connection.adapter, &account, repository)?;
    let number =
        u64::try_from(pull_request.number).map_err(|_| invalid(REVIEW_NUMBER_OUT_OF_RANGE))?;
    let request = managed_review_request(&identity, &scope.base_oid, &scope.head_oid, number)?;
    let root = git_engine::ManagedReviewRoot::open(app_data_dir)?;
    Ok(Some(ReviewFileRepository::Managed { root, request: Box::new(request) }))
}

pub async fn get_review_file_diff_for_review(
    scope: ReviewAnalysisScope,
    file_id: String,
    app_data_dir: PathBuf,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    repository_scope: Arc<RepositoryScope>,
    checkpoint: Arc<dyn Fn() -> Result<(), Error> + Send + Sync>,
) -> Result<Option<DiffFile>, Error> {
    checkpoint()?;
    provider.require_registered_provider_account(&scope.provider_account_id).await?;
    let selector = store::ReviewPublicationSelector {
        provider_account_id: scope.provider_account_id.clone(),
        provider_repository_id: scope.provider_repository_id.clone(),
        pull_request_id: scope.pull_request_id.clone(),
    };
    if store.current_review_analysis_scope(selector.clone()).await?.as_ref() != Some(&scope) {
        return Ok(None);
    }
    let repository_id = store::RecordId::parse(&scope.provider_repository_id)?;
    let repository =
        store.find_provider_repository(repository_id.clone()).await?.ok_or_else(missing)?;
    let pull_request = store
        .find_pull_request(store::RecordId::parse(&scope.pull_request_id)?)
        .await?
        .ok_or_else(missing)?;
    if repository.provider_account_id.as_str() != scope.provider_account_id
        || pull_request.provider_repository_id != repository_id
        || pull_request.head_oid.as_str() != scope.head_oid
    {
        return Ok(None);
    }
    require_current_order_rule_digest(&repository, &scope, store).await?;
    let Some(file) = store.get_review_analysis_file(scope.clone(), file_id).await? else {
        return Ok(None);
    };
    if matches!(file.line_coverage, ReviewFileLineCoverage::Unavailable { .. }) {
        return Ok(None);
    }
    let publication = store.snapshot_review_publication(selector.clone()).await?;
    let link =
        store.find_repository_provider_link_by_provider_repository(repository_id.clone()).await?;
    let Some(access) = resolve_review_file_repository(
        &scope,
        &repository,
        &pull_request,
        &app_data_dir,
        store,
        provider,
        repository_scope,
    )
    .await?
    else {
        return Ok(None);
    };
    let projection_scope = scope.clone();
    let settings_store = Arc::clone(store);
    let projected = tokio::task::spawn_blocking(move || match access {
        ReviewFileRepository::Linked { admission, scope } => {
            checkpoint()?;
            scope.validate_repository_admission(&admission)?;
            admission.with_binding(|| {
                let path = admitted_path(&admission, REVIEW_REPOSITORY_UNAVAILABLE)?;
                let diff =
                    project_review_file(path, &projection_scope, &file, checkpoint.as_ref())?;
                scope.validate_repository_admission(&admission)?;
                checkpoint()?;
                Ok(diff)
            })
        }
        ReviewFileRepository::Managed { root, request } => {
            let sandbox_bytes = crate::snapshot_quota::offline_quota_bytes(&settings_store)?;
            git_engine::managed_review::with_managed_review_repository(
                &root,
                &request,
                false,
                sandbox_bytes,
                |path| {
                    let path =
                        path.to_str().ok_or_else(|| invalid(REVIEW_REPOSITORY_UNAVAILABLE))?;
                    project_review_file(path, &projection_scope, &file, checkpoint.as_ref())
                },
            )
        }
    })
    .await
    .map_err(|_| Error::Ipc { detail: REVIEW_DIFF_TASK_ENDED.to_owned() })?;
    let diff = match projected {
        Ok(diff) => diff,
        Err(Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::MissingCommit,
        }) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    provider.require_registered_provider_account(&scope.provider_account_id).await?;
    if store.current_review_analysis_scope(selector.clone()).await?.as_ref() != Some(&scope)
        || store.snapshot_review_publication(selector).await? != publication
        || store.find_provider_repository(repository_id.clone()).await?.as_ref()
            != Some(&repository)
        || store.find_repository_provider_link_by_provider_repository(repository_id).await? != link
        || store.find_pull_request(store::RecordId::parse(&scope.pull_request_id)?).await?.as_ref()
            != Some(&pull_request)
    {
        return Ok(None);
    }
    Ok(diff)
}

pub(crate) fn admitted_path<'a>(
    admission: &'a RepositoryAdmission,
    unavailable: &str,
) -> Result<&'a str, Error> {
    admission.canonical().to_str().ok_or_else(|| invalid(unavailable))
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn missing() -> Error {
    Error::RecordNotFound {
        table: REVIEW_ANALYSIS_RECORD_TABLE,
        detail: REVIEW_TARGET_NOT_CACHED.to_owned(),
    }
}

fn current_time() -> Result<i64, Error> {
    SystemClock.unix_seconds()
}

async fn find_account(
    store: &store::SqlStore,
    account: ConnectedAccountIdentity,
) -> Result<store::ProviderAccountRecord, Error> {
    store
        .find_provider_account_by_natural_key(
            account.provider_kind,
            account.host,
            account.origin.canonical(),
            account.remote_account_id,
        )
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: REVIEW_ACCOUNT_RECORD_TABLE,
            detail: REVIEW_ACCOUNT_NOT_CACHED.to_owned(),
        })
}

async fn review_account(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<store::ProviderAccountRecord, Error> {
    match provider.registered_connected_account_identity(&review.connection_id).await {
        Ok((identity, registered_account_id)) => {
            let account = find_account(store, identity).await?;
            if account.id != registered_account_id {
                return Err(Error::ProviderAccountNotConnected);
            }
            provider
                .require_connection_registered_account(&review.connection_id, &account.id)
                .await?;
            Ok(account)
        }
        Err(unavailable @ Error::CredentialStoreUnavailable { .. }) => {
            let stored = match provider.stored_account_id(&review.connection_id).await {
                Ok(stored) => stored,
                Err(Error::ProviderAccountNotConnected) => return Err(unavailable),
                Err(error) => return Err(error),
            };
            store
                .list_provider_accounts()
                .await?
                .into_iter()
                .find(|account| account.id == stored)
                .ok_or(unavailable)
        }
        Err(error) => Err(error),
    }
}

pub async fn resolve_review_repository_record(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<(store::ProviderAccountRecord, store::ProviderRepositoryRecord, i32), Error> {
    let number = i32::try_from(review.number).map_err(|_| invalid(REVIEW_NUMBER_OUT_OF_RANGE))?;
    if number <= 0 {
        return Err(invalid(REVIEW_NUMBER_OUT_OF_RANGE));
    }
    let account = review_account(review, store, provider).await?;
    let repository = store
        .find_provider_repository_by_remote_id(account.id.clone(), review.remote_id.clone())
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: REVIEW_REPOSITORY_RECORD_TABLE,
            detail: REVIEW_REPOSITORY_NOT_CACHED.to_owned(),
        })?;
    if !repository.full_path.eq_ignore_ascii_case(&review.full_path) {
        return Err(invalid(REVIEW_REPOSITORY_PATH_MISMATCH));
    }
    Ok((account, repository, number))
}

pub async fn resolve_review_record(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<
    (store::ProviderAccountRecord, store::ProviderRepositoryRecord, store::PullRequestRecord),
    Error,
> {
    let (account, repository, number) =
        resolve_review_repository_record(review, store, provider).await?;
    let pull_request =
        ensure_review_pull_request(review, &repository, number, store, provider).await?;
    Ok((account, repository, pull_request))
}

pub async fn resolve_review_pull_request_id(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<String, Error> {
    let (_, repository, number) = resolve_review_repository_record(review, store, provider).await?;
    let pull_request =
        ensure_review_pull_request(review, &repository, number, store, provider).await?;
    Ok(pull_request.id.as_str().to_string())
}

async fn ensure_review_pull_request(
    review: &WorkspaceReview,
    repository: &store::ProviderRepositoryRecord,
    number: i32,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<store::PullRequestRecord, Error> {
    if let Some(pull_request) = store
        .find_pull_request_by_provider_repository_and_number(repository.id.clone(), number)
        .await?
    {
        return Ok(pull_request);
    }
    let connection = provider.connection(&review.connection_id).await?;
    let repository_identity = identity::RepositoryIdentity::new(
        connection.adapter.scope().clone(),
        identity::RemoteRepositoryId::new(&review.remote_id)?,
        identity::RepositoryLocator::parse(&repository.full_path)?,
    );
    let request = connection.adapter.request(&repository_identity, review.number).await?;
    if request.number != review.number {
        return Err(invalid(REVIEW_NUMBER_MISMATCH));
    }
    let changes_count = request
        .changed_files
        .map(i64::try_from)
        .transpose()
        .map_err(|_| invalid(REVIEW_CHANGED_FILE_COUNT_OUT_OF_RANGE))?;
    let facts = store::PullRequestFacts {
        created_at: None,
        closed_at: None,
        first_review_at: None,
        review_rounds: None,
        presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
            is_stacked: request.native_stack.is_some(),
            changes_count: changes_count.is_some(),
            head_ref_name: true,
            base_ref_name: true,
            ..Default::default()
        },
        is_stacked: request.native_stack.as_ref().map(|_| true),
        changes_count,
        head_ref_name: request
            .source
            .branch_name()
            .filter(|_| !request.from_fork)
            .map(str::to_owned),
        base_ref_name: Some(request.target.ref_name),
        ..Default::default()
    };
    let record = store::PullRequestRecord {
        id: store::RecordId::generate()?,
        provider_repository_id: repository.id.clone(),
        remote_pull_request_id: request.id,
        number,
        title: request.title,
        state: match request.state {
            providers::contract::dto::ChangeRequestState::Open => store::PullRequestState::Open,
            providers::contract::dto::ChangeRequestState::Merged => store::PullRequestState::Merged,
            providers::contract::dto::ChangeRequestState::Closed => store::PullRequestState::Closed,
            providers::contract::dto::ChangeRequestState::Locked => store::PullRequestState::Locked,
        },
        head_oid: store::CommitOid::parse(&request.head_oid)?,
        fetched_at: current_time()?,
        base_oid: request.base_oid.as_deref().map(store::CommitOid::parse).transpose()?,
        author: Some(request.author),
        labels: None,
        review_decision: None,
        provider_updated_at: Some(request.updated_at.epoch_seconds()),
        facts,

        display: Default::default(),
    };
    let id = store.insert_review_pull_request_if_missing(record).await?;
    store.find_pull_request(id).await?.ok_or_else(|| Error::RecordNotFound {
        table: REVIEW_PULL_REQUEST_RECORD_TABLE,
        detail: REVIEW_PULL_REQUEST_NOT_CACHED.to_owned(),
    })
}

fn selector(
    account: &store::ProviderAccountRecord,
    repository: &store::ProviderRepositoryRecord,
    pull_request: &store::PullRequestRecord,
) -> store::ReviewPublicationSelector {
    store::ReviewPublicationSelector {
        provider_account_id: account.id.as_str().to_owned(),
        provider_repository_id: repository.id.as_str().to_owned(),
        pull_request_id: pull_request.id.as_str().to_owned(),
    }
}

async fn require_current_order_rule_digest(
    repository: &store::ProviderRepositoryRecord,
    scope: &ReviewAnalysisScope,
    store: &Arc<store::SqlStore>,
) -> Result<(), Error> {
    let settings_store = Arc::clone(store);
    let settings = tokio::task::spawn_blocking(move || store::get_app_settings(&settings_store))
        .await
        .map_err(|_| Error::Ipc { detail: "review order settings task ended".to_owned() })??;
    let rules = match settings {
        Some(settings) => settings.review_order,
        None => ReviewOrderRules::default(),
    };
    let (table, _) = rules.resolve(&repository.remote_repository_id);
    let digest =
        store.get_review_analysis_order_rule_digest(scope.clone()).await?.ok_or_else(missing)?;
    if digest != table.digest() {
        return Err(missing());
    }
    Ok(())
}

pub async fn current_review_analysis_scope(
    review: &WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<ReviewAnalysisScope, Error> {
    let (account, repository, pull_request) =
        resolve_review_record(review, store, provider).await?;
    let scope = store
        .current_review_analysis_scope(selector(&account, &repository, &pull_request))
        .await?
        .ok_or_else(missing)?;
    let (current_account, current_repository, current_pull_request) =
        resolve_review_record(review, store, provider).await?;
    if account.id != current_account.id
        || repository.id != current_repository.id
        || pull_request.id != current_pull_request.id
        || pull_request.head_oid != current_pull_request.head_oid
        || pull_request.base_oid != current_pull_request.base_oid
        || scope.head_oid != current_pull_request.head_oid.as_str()
    {
        return Err(missing());
    }
    require_current_order_rule_digest(&repository, &scope, store).await?;
    Ok(scope)
}

pub async fn get_review_analysis_manifest(
    review: &WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<ReviewAnalysisManifest, Error> {
    let scope = current_review_analysis_scope(review, store, provider).await?;
    store.get_review_analysis_manifest(scope).await?.ok_or_else(missing)
}

pub async fn get_review_analysis_page(
    review: &WorkspaceReview,
    ordinal: u32,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<ReviewAnalysisPage, Error> {
    let scope = current_review_analysis_scope(review, store, provider).await?;
    store.get_review_analysis_page(scope, ordinal).await?.ok_or_else(missing)
}

pub fn local_fit(repo_path: &str, change: LocalChange) -> Result<LocalAnalysis, Error> {
    let (base, head) = git_engine::local_change_range(repo_path, change)?;
    review_analysis::analyze_local_changes(repo_path, &base, &head)
}

pub async fn get_review_fit(
    review: &WorkspaceReview,
    sql: &Arc<SqlStore>,
    service: &ProviderService,
) -> Result<HunkWalk, Error> {
    let mut walk = HunkWalk::default();
    let mut next = Some(0);
    while let Some(ordinal) = next {
        let page = get_review_analysis_page(review, ordinal, sql, service).await?;
        next = page.next_ordinal.filter(|following| *following > ordinal);
        walk.extend(&page);
    }
    Ok(walk)
}

pub async fn get_review_precompute_progress_from_source(
    review: &WorkspaceReview,
    head_oid: &str,
    app_data_dir: &Path,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<Option<ReviewRepositoryProgress>, Error> {
    let (_, _, pull_request) = resolve_review_record(review, store, provider).await?;
    if pull_request.head_oid.as_str() != head_oid {
        return Ok(None);
    }
    workspace_runtime::review_progress::query(app_data_dir, pull_request.id.as_str(), head_oid)
        .await
}

pub fn project_review_file(
    repo_path: &str,
    scope: &ReviewAnalysisScope,
    file: &ReviewFile,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<DiffFile>, Error> {
    if matches!(file.line_coverage, ReviewFileLineCoverage::Unavailable { .. }) {
        return Ok(None);
    }
    git_engine::checked_review_file_diff(
        repo_path,
        &scope.base_oid,
        &scope.head_oid,
        &file.path,
        file.previous_path.as_deref(),
        git_engine::ReviewDiffContent::Committed,
        checkpoint,
    )
}

pub async fn review_mark_scope(
    review: &WorkspaceReview,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<ReviewAnalysisScope, Error> {
    let (account, repository, pull_request) =
        resolve_review_record(review, store, provider).await?;
    let base_oid = pull_request.base_oid.as_ref().ok_or_else(missing)?;
    Ok(ReviewAnalysisScope {
        provider_kind: review_provider_kind(account.provider_kind),
        provider_account_id: account.id.as_str().to_owned(),
        provider_repository_id: repository.id.as_str().to_owned(),
        pull_request_id: pull_request.id.as_str().to_owned(),
        base_oid: base_oid.as_str().to_owned(),
        head_oid: pull_request.head_oid.as_str().to_owned(),
    })
}

fn validate_review_mark_path(path: &str) -> Result<(), Error> {
    let unsafe_path = path.is_empty()
        || path.len() > store::MAX_REVIEW_MARK_NODE_ID_BYTES
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains(|character: char| character.is_control() || character == '\\')
        || path.split('/').any(|segment| matches!(segment, "" | "." | ".."));
    if unsafe_path {
        return Err(invalid(REVIEW_MARK_PATH_INVALID));
    }
    Ok(())
}

pub async fn validate_review_mark_scope(
    review: &WorkspaceReview,
    scope: &ReviewAnalysisScope,
    node_id: Option<&ReviewNodeId>,
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
) -> Result<Option<String>, Error> {
    if review_mark_scope(review, store, provider).await? != *scope {
        return Err(invalid(REVIEW_FILE_REPOSITORY_MISMATCH));
    }
    match node_id {
        Some(ReviewNodeId::File { file_id }) => {
            validate_review_mark_path(file_id)?;
            Ok(None)
        }
        Some(ReviewNodeId::Section { file_id, section_id }) => {
            let current = current_review_analysis_scope(review, store, provider).await?;
            store
                .get_review_analysis_file(current, file_id.clone())
                .await?
                .and_then(|file| file.section_tree)
                .and_then(|tree| {
                    tree.sections.into_iter().find(|section| &section.id == section_id)
                })
                .map(|section| Some(section.content_anchor))
                .ok_or_else(|| invalid(REVIEW_MARK_NODE_UNKNOWN))
        }
        None => Ok(None),
    }
}

fn inbox_identity(row: &PrInboxRow) -> (String, String, String) {
    (
        row.provider_account_id.clone(),
        row.repository_remote_id.clone(),
        row.pull_request.remote_pull_request_id.clone(),
    )
}

pub fn inbox_rows(
    listing: store::PullRequestInboxListing,
    connections: &BTreeMap<store::RecordId, String>,
    review_requested_from_me: Option<bool>,
    inputs: &mut BTreeMap<(String, String, String), InboxRankingInput>,
) -> Result<(), Error> {
    for row in listing.rows {
        let connection_id = connections
            .get(&row.provider_account_id)
            .ok_or_else(|| invalid("Cached inbox row belongs to an inactive provider account"))?;
        let change_size_too_large = crate::pull_requests::is_gitlab_change_size_too_large(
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
            provider_kind: review_provider_kind(row.provider_kind),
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

pub async fn rank_pull_request_inbox(
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<InboxRanking, Error> {
    let accounts = provider.registered_inbox_accounts().await?;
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
                PrQueryState::Open,
                every_bucket_filter(),
                PR_INBOX_LIST_LIMIT,
            )
            .await?;
        truncated |= listing.truncated;
        states.extend(listing.states.clone());
        inbox_rows(
            listing,
            &connections,
            (bucket == PrInboxBucket::ReviewRequested).then_some(true),
            &mut inputs,
        )?;
    }
    let active_ids = ids.into_iter().collect::<BTreeSet<_>>();
    for input in inputs.values_mut() {
        if !active_ids.contains(&store::RecordId::parse(&input.row.provider_account_id)?) {
            return Err(invalid("Cached inbox row belongs to an inactive provider account"));
        }
        let teammates =
            store.list_configured_review_teammates(input.row.provider_account_id.clone()).await?;
        input.configured_teammate_author = input
            .row
            .pull_request
            .author
            .as_ref()
            .map(|author| teammates.iter().any(|teammate| teammate == author));
    }
    let clock = SystemClock;
    let statuses =
        account_statuses(store, &accounts, &states, &[], &clock, &HashMap::new()).await?;
    rank_cached_pull_request_inbox(
        &inputs.into_values().collect::<Vec<_>>(),
        &InboxRankingContext {
            evaluated_at: clock.unix_seconds()?,
            weights: InboxRankingWeights::default(),
            accounts: statuses,
            truncated,
        },
    )
}
