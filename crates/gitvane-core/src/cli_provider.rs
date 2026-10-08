use std::path::Path;

use providers::contract::{
    auth::{ApiToken, OsApiCredentialStore},
    identity,
    time::SystemClock,
};
use shared_errors::{Error, Result};
use shared_types::ForwardRepositoryLinkResolution;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{ProviderProfile, ProviderRepository, ProviderReviewReceipt};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use shared_types::review_draft_ipc::{
    ReconcileReviewDraftSubmissionOutcome, ReviewDraftDto, SaveReviewDraftRequest,
    SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use store::{
    LocalDirectoryPath, PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, ProviderAccountRecord,
    ProviderRepositoryRecord, PullRequestSyncScope, RecordId, SqlStore,
};

use crate::provider_adapter::{self, Adapter, AdapterCredential, ReviewPresence, ReviewSubmission};
use crate::provider_commands::{profile_scope, repository_dto};
use crate::pull_requests::{get_pull_request_details_impl, list_cached_pull_requests_impl};
use crate::repository_provider_links::{RepositoryLinkDiscovery, resolve_forward_link};
use crate::review_drafts::{
    ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture,
    reconcile_review_draft_submission_impl, save_review_draft_impl, submit_review_draft_impl,
};

const ACCOUNT_NOT_LINKED: &str = "no provider account is linked to this repository";
const PROFILE_NOT_CONNECTED: &str = "the linked provider account has no connected profile";
const AMBIGUOUS_PROFILE: &str = "more than one connected profile matches the linked account";
const REPOSITORY_NOT_CACHED: &str = "provider repository is not cached; sync it first";
const LINK_UNVERIFIED: &str =
    "provider repository is not cached; link this repository from GitVane first";
const AMBIGUOUS_LINK: &str = "more than one provider repository matches this repository's remotes";
const LINKED_ELSEWHERE: &str = "this repository is linked to another provider repository";
const PROVIDER_REPOSITORY_LINKED_ELSEWHERE: &str =
    "the provider repository is linked to another local repository";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const LOCAL_REPOSITORY_NOT_CACHED: &str = "the current repository is not registered";
const REPOSITORY_UNAVAILABLE: &str = "the repository is unavailable";
const DRAFT_REPOSITORY_MISMATCH: &str = "review draft belongs to another repository";
const DRAFT_NOT_FOUND: &str = "review draft was not found";
const DRAFT_COMMENT_NOT_FOUND: &str = "draft comment was not found in this review draft";
const PULL_REQUEST_NOT_IN_REPOSITORY: &str = "pull request is not in this repository";
const PROVIDER_REPOSITORY_MISMATCH: &str = "provider returned a different repository";

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn missing(table: &'static str, detail: &str) -> Error {
    Error::RecordNotFound { table, detail: detail.to_owned() }
}

pub struct LinkedAccount {
    pub profile: ProviderProfile,
    pub account: ProviderAccountRecord,
    pub full_path: String,
}

pub async fn resolve_linked_account(
    sql: &SqlStore,
    discovery: RepositoryLinkDiscovery,
) -> Result<LinkedAccount> {
    let canonical_git_dir = discovery.canonical_git_dir.clone();
    let linked = match resolve_forward_link(sql, discovery).await?.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => repository,
        ForwardRepositoryLinkResolution::Unavailable => {
            return Err(invalid(REPOSITORY_UNAVAILABLE));
        }
        ForwardRepositoryLinkResolution::NoRemote
        | ForwardRepositoryLinkResolution::UnrecognizedRemotes
        | ForwardRepositoryLinkResolution::UnconnectedHost => {
            return Err(missing(PROVIDER_ACCOUNT_TABLE, ACCOUNT_NOT_LINKED));
        }
        ForwardRepositoryLinkResolution::Unverified { .. } => {
            return Err(missing(PROVIDER_REPOSITORY_TABLE, LINK_UNVERIFIED));
        }
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            resolve_existing_link(sql, &canonical_git_dir, candidates).await?
        }
        ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere { .. } => {
            return Err(invalid(LINKED_ELSEWHERE));
        }
        ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked { .. } => {
            return Err(invalid(PROVIDER_REPOSITORY_LINKED_ELSEWHERE));
        }
    };
    let account = sql
        .find_provider_account(RecordId::parse(&linked.provider_account_id)?)
        .await?
        .ok_or_else(|| missing(PROVIDER_ACCOUNT_TABLE, ACCOUNT_NOT_LINKED))?;
    let mut matching = Vec::new();
    for profile in store::list_provider_profiles(sql)?.profiles {
        let identity = provider_adapter::scope_identity(&profile_scope(&profile)?)?;
        if same_account(&identity, &account) {
            matching.push(profile);
        }
    }
    let profile = match matching.len() {
        0 => return Err(missing(PROVIDER_ACCOUNT_TABLE, PROFILE_NOT_CONNECTED)),
        1 => matching.remove(0),
        _ => return Err(invalid(AMBIGUOUS_PROFILE)),
    };
    Ok(LinkedAccount { profile, account, full_path: linked.full_path })
}

async fn resolve_existing_link(
    sql: &SqlStore,
    canonical_git_dir: &str,
    candidates: Vec<shared_types::LinkedProviderRepository>,
) -> Result<shared_types::LinkedProviderRepository> {
    let path = LocalDirectoryPath::parse(canonical_git_dir)?;
    let repository = sql.find_repository_by_canonical_git_dir(path).await?;
    let Some(repository) = repository else {
        return Err(invalid(AMBIGUOUS_LINK));
    };
    let link = sql.find_repository_provider_link_by_local_repository(repository.id).await?;
    let Some(link) = link else {
        return Err(invalid(AMBIGUOUS_LINK));
    };
    let linked_repository = sql.find_provider_repository(link.provider_repository_id).await?;
    let Some(linked_repository) = linked_repository else {
        return Err(invalid(AMBIGUOUS_LINK));
    };
    let mut matching = candidates.into_iter().filter(|candidate| {
        candidate.provider_account_id == linked_repository.provider_account_id.as_str()
            && candidate.full_path == linked_repository.full_path
    });
    let Some(selected) = matching.next() else {
        return Err(invalid(AMBIGUOUS_LINK));
    };
    if matching.next().is_some() {
        return Err(invalid(AMBIGUOUS_LINK));
    }
    Ok(selected)
}

fn same_account(identity: &ConnectedAccountIdentity, account: &ProviderAccountRecord) -> bool {
    identity.provider_kind == account.provider_kind
        && identity.deployment == account.deployment
        && identity.host == account.host
        && identity.origin.canonical() == account.origin
        && identity.remote_account_id == account.remote_account_id
}

impl LinkedAccount {
    pub async fn cached_repository(&self, sql: &SqlStore) -> Result<ProviderRepositoryRecord> {
        sql.find_provider_repository_by_full_path(self.account.id.clone(), self.full_path.clone())
            .await?
            .ok_or_else(|| missing(PROVIDER_REPOSITORY_TABLE, REPOSITORY_NOT_CACHED))
    }

    pub async fn list(
        &self,
        sql: &SqlStore,
        state_filter: Option<PrQueryState>,
        page: u32,
        limit: u32,
    ) -> Result<PrPageResponse> {
        let repository = self.cached_repository(sql).await?;
        list_cached_pull_requests_impl(
            sql,
            PullRequestSyncScope {
                provider_account_id: self.account.id.clone(),
                provider_repository_id: repository.id,
            },
            state_filter,
            page,
            limit,
        )
        .await
    }

    pub async fn show(&self, sql: &SqlStore, id: String) -> Result<NormalizedPullRequest> {
        let repository = self.cached_repository(sql).await?;
        let detail = get_pull_request_details_impl(sql, id).await?;
        if detail.provider_repository_id != repository.id.as_str() {
            return Err(missing(store::PULL_REQUEST_TABLE, PULL_REQUEST_NOT_IN_REPOSITORY));
        }
        Ok(detail)
    }

    pub fn connect(&self, token: Option<ApiToken>) -> Result<HeadlessConnection> {
        HeadlessConnection::open(&self.profile, token)
    }

    pub async fn sync(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
    ) -> Result<PrSyncSummary> {
        connection.adapter.verify_connection().await?;
        let cached = self.cached_repository(sql).await?;
        let locator = identity::RepositoryLocator::parse(&self.full_path)?;
        let repository = repository_dto(
            connection.adapter.scope().id().as_str(),
            connection.adapter.repository(&locator).await?,
        );
        if repository.full_path != self.full_path
            || repository.remote_id != cached.remote_repository_id
        {
            return Err(invalid(PROVIDER_REPOSITORY_MISMATCH));
        }
        provider_adapter::sync_pull_requests_for_adapter(
            sql,
            &connection.adapter,
            &self.profile.account,
            &repository,
            &SystemClock,
        )
        .await
    }

    pub async fn submit_draft(
        &self,
        connection: &HeadlessConnection,
        sql: &SqlStore,
        common_git_dir: &Path,
        request: SubmitReviewDraftRequest,
    ) -> Result<SubmitReviewDraftReceipt> {
        if request.repository.full_path != self.full_path {
            return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
        }
        require_draft_for_checkout_impl(sql, common_git_dir, &request.review_draft_id).await?;
        connection.adapter.verify_connection().await?;
        submit_review_draft_impl(sql, connection, &SystemClock, request).await
    }

    pub async fn reconcile_draft(
        &self,
        connection: &HeadlessConnection,
        sql: &SqlStore,
        common_git_dir: &Path,
        request: SubmitReviewDraftRequest,
    ) -> Result<ReconcileReviewDraftSubmissionOutcome> {
        if request.repository.full_path != self.full_path {
            return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
        }
        require_draft_for_checkout_impl(sql, common_git_dir, &request.review_draft_id).await?;
        connection.adapter.verify_connection().await?;
        reconcile_review_draft_submission_impl(sql, connection, &SystemClock, request).await
    }
}

async fn local_repository_id(sql: &SqlStore, common_git_dir: &Path) -> Result<RecordId> {
    let path = common_git_dir.to_str().ok_or_else(|| invalid(REPOSITORY_PATH_NOT_UTF8))?;
    let directory = LocalDirectoryPath::parse(path)?;
    let repository = sql
        .find_repository_by_canonical_git_dir(directory)
        .await?
        .ok_or_else(|| missing(store::REPOSITORY_TABLE, LOCAL_REPOSITORY_NOT_CACHED))?;
    Ok(repository.id)
}

pub async fn require_draft_for_checkout_impl(
    sql: &SqlStore,
    common_git_dir: &Path,
    review_draft_id: &str,
) -> Result<store::ReviewDraftRecord> {
    let repository_id = local_repository_id(sql, common_git_dir).await?;
    let draft = sql
        .find_review_draft(RecordId::parse(review_draft_id)?)
        .await?
        .ok_or_else(|| missing(store::REVIEW_DRAFT_TABLE, DRAFT_NOT_FOUND))?;
    if draft.local_repository_id != repository_id {
        return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
    }
    Ok(draft)
}

pub async fn require_draft_comment_for_checkout_impl(
    sql: &SqlStore,
    common_git_dir: &Path,
    review_draft_id: &str,
    comment_id: &str,
) -> Result<store::StoredDraftComment> {
    let draft = require_draft_for_checkout_impl(sql, common_git_dir, review_draft_id).await?;
    let comment_id = RecordId::parse(comment_id)?;
    sql.list_draft_comments(draft.id)
        .await?
        .into_iter()
        .find(|comment| comment.comment.id == comment_id)
        .ok_or_else(|| missing(store::DRAFT_COMMENT_TABLE, DRAFT_COMMENT_NOT_FOUND))
}

pub async fn save_draft_for_checkout_impl(
    sql: &SqlStore,
    common_git_dir: &Path,
    request: SaveReviewDraftRequest,
) -> Result<ReviewDraftDto> {
    let repository_id = local_repository_id(sql, common_git_dir).await?;
    if RecordId::parse(&request.local_repository_id)? != repository_id {
        return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
    }
    save_review_draft_impl(sql, request).await
}

pub struct HeadlessConnection {
    adapter: Adapter,
    can_review: bool,
}

impl HeadlessConnection {
    pub fn open(profile: &ProviderProfile, token: Option<ApiToken>) -> Result<Self> {
        let token = provider_adapter::headless_token(profile, token, &OsApiCredentialStore)?;
        let restored = provider_adapter::restore_adapter(profile, AdapterCredential::Token(token))?;
        let can_review = provider_adapter::review_permitted(
            restored.adapter.scope().instance().kind(),
            profile.oauth.as_ref().map(|grant| grant.scopes.as_slice()),
        );
        Ok(Self { adapter: restored.adapter, can_review })
    }
}

impl crate::stack_submission::SubmissionConnection for HeadlessConnection {
    fn adapter(&self) -> &Adapter {
        &self.adapter
    }
}

impl ReviewDraftProvider for HeadlessConnection {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity> {
        Box::pin(async move {
            let scope = self.adapter.scope();
            if scope.id().as_str() != connection_id {
                return Err(missing(PROVIDER_ACCOUNT_TABLE, ACCOUNT_NOT_LINKED));
            }
            provider_adapter::scope_identity(scope)
        })
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(async move {
            provider_adapter::submit_review(&self.adapter, self.can_review, &repository, submission)
                .await
        })
    }

    fn server_clock_seconds(
        &self,
        _repository: ProviderRepository,
    ) -> ReviewProviderFuture<'_, Option<i64>> {
        Box::pin(provider_adapter::server_clock_seconds(&self.adapter))
    }

    fn reconcile_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
        server_started_at: Option<i64>,
    ) -> ReviewProviderFuture<'_, ReviewPresence> {
        Box::pin(async move {
            provider_adapter::reconcile_review(
                &self.adapter,
                self.can_review,
                &repository,
                submission,
                server_started_at,
            )
            .await
        })
    }
}
