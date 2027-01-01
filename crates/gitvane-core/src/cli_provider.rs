use std::path::Path;
use std::sync::Arc;

use providers::contract::{
    auth::{ApiToken, OsApiCredentialStore},
    dto::{ChangeRequestState, WriteOutcome},
    identity,
    time::{Clock, SystemClock},
};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::oauth::session::OAuthSession;
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{ProviderProfile, ProviderRepository, ProviderReviewReceipt};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use shared_types::review_draft_ipc::{
    ReconcileReviewDraftSubmissionOutcome, ReviewDraftDto, SaveReviewDraftRequest,
    SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use shared_types::{ForwardRepositoryLinkResolution, StaleRemoteUrl};
use store::{
    LocalDirectoryPath, PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, ProviderAccountRecord,
    ProviderRepositoryRecord, PullRequestSyncScope, RecordId, SqlStore,
};

use crate::new_pull_request::{PullRequestRequests, send_requests};
use crate::provider_accounts::session_dependencies;
use crate::provider_adapter::{
    self, Adapter, AdapterCredential, ReviewPresence, ReviewSubmission, SessionDependencies,
};
use crate::provider_commands::{map_linked_repository, persist_repository_rename, profile_scope};
use crate::pull_requests::{get_pull_request_details_impl, list_cached_pull_requests_for_scope};
use crate::repository_provider_links::{RepositoryLinkDiscovery, resolve_forward_link};
use crate::review_drafts::{
    ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture, follow_recorded_head,
    reconcile_review_draft_submission_impl, save_review_draft_impl, submit_review_draft_on_file,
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
const NO_DEFAULT_BRANCH: &str = "the provider repository reports no default branch";
const READ_ONLY_REQUESTS: &str = "the account may not set reviewers or labels";
const CREATED_PULL_REQUEST_MISMATCH: &str =
    "the provider created a pull request that does not match the request";
const PULL_REQUEST_NOT_IN_REPOSITORY: &str = "pull request is not in this repository";

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn missing(table: &'static str, detail: &str) -> Error {
    Error::RecordNotFound { table, detail: detail.to_owned() }
}

#[derive(Clone)]
pub struct LinkedAccount {
    pub profile: ProviderProfile,
    pub account: ProviderAccountRecord,
    pub full_path: String,
    pub linked_remote_id: Option<String>,
}

pub async fn linked_account_for_repository(
    sql: &SqlStore,
    service: &crate::provider_service::ProviderService,
    provider_account_id: &str,
    repository: ProviderRepositoryRecord,
) -> Result<Option<LinkedAccount>> {
    let Some(account) = sql.find_provider_account(RecordId::parse(provider_account_id)?).await?
    else {
        return Ok(None);
    };
    let mut matching = Vec::new();
    for profile in store::list_provider_profiles(sql)?.profiles {
        if service.connected_account_id(&profile.account.connection_id).await.as_deref()
            == Some(provider_account_id)
        {
            matching.push(profile);
        }
    }
    let [profile] = matching.as_slice() else {
        return Ok(None);
    };
    Ok(Some(LinkedAccount {
        profile: profile.clone(),
        account,
        full_path: repository.full_path,
        linked_remote_id: Some(repository.remote_repository_id),
    }))
}

#[derive(Debug, Clone)]
pub struct PullRequestCreation {
    pub head_branch: String,
    pub base_branch: String,
    pub head_oid: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedPullRequest {
    pub confirmed: bool,
    pub detail: Option<String>,
    pub number: Option<u64>,
    pub remote_id: Option<String>,
    pub web_url: Option<String>,
    pub draft: bool,
    pub sync: Option<PrSyncSummary>,
    pub sync_error: Option<String>,
}

impl CreatedPullRequest {
    fn unconfirmed(detail: String, draft: bool) -> Self {
        Self { detail: Some(detail), draft, ..Self::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedSyncReport {
    #[serde(flatten)]
    pub summary: PrSyncSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_remote_url: Option<StaleRemoteUrl>,
}

#[derive(Clone)]
pub enum LinkedAccountLookup {
    Linked(Box<LinkedAccount>),
    NoProviderAccount,
    NoRepositoryBinding,
}

impl LinkedAccountLookup {
    pub fn into_linked(self) -> Result<LinkedAccount> {
        match self {
            Self::Linked(linked) => Ok(*linked),
            Self::NoProviderAccount => Err(missing(PROVIDER_ACCOUNT_TABLE, ACCOUNT_NOT_LINKED)),
            Self::NoRepositoryBinding => Err(missing(PROVIDER_REPOSITORY_TABLE, LINK_UNVERIFIED)),
        }
    }
}

pub async fn resolve_linked_account(
    sql: &SqlStore,
    discovery: RepositoryLinkDiscovery,
) -> Result<LinkedAccount> {
    find_linked_account(sql, discovery).await?.into_linked()
}

pub async fn find_linked_account(
    sql: &SqlStore,
    discovery: RepositoryLinkDiscovery,
) -> Result<LinkedAccountLookup> {
    let canonical_git_dir = discovery.canonical_git_dir.clone();
    let (linked, linked_remote_id) = match resolve_forward_link(sql, discovery).await?.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => (repository, None),
        ForwardRepositoryLinkResolution::Unavailable => {
            return Err(invalid(REPOSITORY_UNAVAILABLE));
        }
        ForwardRepositoryLinkResolution::Superseded { full_path, .. } => {
            return Err(Error::ProviderRepositoryIdentityChanged { full_path });
        }
        ForwardRepositoryLinkResolution::NoRemote
        | ForwardRepositoryLinkResolution::UnrecognizedRemotes
        | ForwardRepositoryLinkResolution::UnconnectedHost => {
            return Ok(LinkedAccountLookup::NoProviderAccount);
        }
        ForwardRepositoryLinkResolution::Unverified { repository, linked_remote_id: Some(id) } => {
            (repository, Some(id))
        }
        ForwardRepositoryLinkResolution::Unverified { linked_remote_id: None, .. } => {
            return Ok(LinkedAccountLookup::NoRepositoryBinding);
        }
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            let (selected, remote_id) =
                resolve_existing_link(sql, &canonical_git_dir, candidates).await?;
            (selected, Some(remote_id))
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
    Ok(LinkedAccountLookup::Linked(Box::new(LinkedAccount {
        profile,
        account,
        full_path: linked.full_path,
        linked_remote_id,
    })))
}

pub(crate) async fn persisted_link_profile(
    sql: &SqlStore,
    canonical_git_dir: &Path,
) -> Result<Option<ProviderProfile>> {
    let path = canonical_git_dir.to_str().ok_or_else(|| invalid(REPOSITORY_UNAVAILABLE))?;
    let path = LocalDirectoryPath::parse(path)?;
    let Some(repository) = sql.find_repository_by_canonical_git_dir(path).await? else {
        return Ok(None);
    };
    let Some(link) = sql.find_repository_provider_link_by_local_repository(repository.id).await?
    else {
        return Ok(None);
    };
    let Some(linked) = sql.find_provider_repository(link.provider_repository_id).await? else {
        return Ok(None);
    };
    let Some(account) = sql.find_provider_account(linked.provider_account_id).await? else {
        return Ok(None);
    };
    for profile in store::list_provider_profiles(sql)?.profiles {
        let identity = provider_adapter::scope_identity(&profile_scope(&profile)?)?;
        if same_account(&identity, &account) {
            return Ok(Some(profile));
        }
    }
    Ok(None)
}

async fn resolve_existing_link(
    sql: &SqlStore,
    canonical_git_dir: &str,
    candidates: Vec<shared_types::LinkedProviderRepository>,
) -> Result<(shared_types::LinkedProviderRepository, String)> {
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
    let same_account: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| {
            candidate.provider_account_id == linked_repository.provider_account_id.as_str()
        })
        .collect();
    let mut same_path =
        same_account.iter().filter(|candidate| candidate.full_path == linked_repository.full_path);
    let selected = match (same_path.next(), same_path.next(), same_account.as_slice()) {
        (Some(selected), None, _) => selected.clone(),
        (None, None, [only]) => only.clone(),
        _ => return Err(invalid(AMBIGUOUS_LINK)),
    };
    Ok((selected, linked_repository.remote_repository_id))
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
        let cached = match &self.linked_remote_id {
            Some(remote_id) => {
                sql.find_provider_repository_by_remote_id(
                    self.account.id.clone(),
                    remote_id.clone(),
                )
                .await?
            }
            None => {
                sql.find_provider_repository_by_full_path(
                    self.account.id.clone(),
                    self.full_path.clone(),
                )
                .await?
            }
        };
        cached.ok_or_else(|| missing(PROVIDER_REPOSITORY_TABLE, REPOSITORY_NOT_CACHED))
    }

    pub async fn list(
        &self,
        sql: &SqlStore,
        state_filter: Option<PrQueryState>,
        page: u32,
        limit: u32,
    ) -> Result<PrPageResponse> {
        let repository = self.cached_repository(sql).await?;
        list_cached_pull_requests_for_scope(
            sql,
            PullRequestSyncScope {
                provider_account_id: self.account.id.clone(),
                provider_repository_id: repository.id,
            },
            state_filter,
            page,
            limit,
            &providers::contract::time::SystemClock,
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

    pub fn connect(
        &self,
        sql: &Arc<SqlStore>,
        token: Option<ApiToken>,
        caller: SpendCaller,
    ) -> Result<HeadlessConnection> {
        HeadlessConnection::connect(sql, &self.profile, token, caller)
    }

    pub async fn sync(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
    ) -> Result<LinkedSyncReport> {
        connection.adapter.verify_connection().await?;
        let cached = self.cached_repository(sql).await?;
        let locator = identity::RepositoryLocator::parse(&self.full_path)?;
        let mapped = map_linked_repository(
            connection.adapter.scope().id().as_str(),
            connection.adapter.scope().instance().kind(),
            &locator,
            Some(&cached.remote_repository_id),
            connection.adapter.repository_within_token_scope(&locator).await,
            |remote_id| async move {
                connection.adapter.repository_by_remote_id_within_token_scope(&remote_id).await
            },
        )
        .await?;
        persist_repository_rename(sql, &self.account.id, &mapped).await?;
        let summary = provider_adapter::sync_pull_requests_for_adapter(
            sql,
            &connection.adapter,
            &self.profile.account,
            &mapped.repository,
            &SystemClock,
        )
        .await?;
        Ok(LinkedSyncReport { summary, stale_remote_url: mapped.stale_remote_url })
    }

    pub(crate) async fn repository_identity(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
    ) -> Result<identity::RepositoryIdentity> {
        let cached = self.cached_repository(sql).await?;
        crate::provider_commands::repository_identity_from_parts(
            connection.adapter.scope(),
            &cached.remote_repository_id,
            &cached.full_path,
        )
    }

    pub async fn default_branch(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
    ) -> Result<String> {
        connection.adapter.verify_connection().await?;
        let identity = self.repository_identity(sql, connection).await?;
        let summary = connection.adapter.repository(identity.locator()).await?;
        if &summary.remote_id != identity.remote_id() {
            return Err(Error::ProviderRepositoryIdentityChanged {
                full_path: self.full_path.clone(),
            });
        }
        summary.default_branch.ok_or_else(|| invalid(NO_DEFAULT_BRANCH))
    }

    pub(crate) async fn request_for(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
        number: u64,
        head: &str,
        requests: &PullRequestRequests,
    ) -> Result<()> {
        if !connection.can_review {
            return Err(Error::Validation { reason: READ_ONLY_REQUESTS.to_owned() });
        }
        let identity = self.repository_identity(sql, connection).await?;
        send_requests(&connection.adapter, &identity, number, head, requests).await
    }

    pub async fn create_pull_request(
        &self,
        sql: &SqlStore,
        connection: &HeadlessConnection,
        request: &PullRequestCreation,
    ) -> Result<CreatedPullRequest> {
        connection.adapter.verify_connection().await?;
        let identity = self.repository_identity(sql, connection).await?;
        let outcome = connection
            .adapter
            .create_change_request(
                &identity,
                &request.head_branch,
                &request.base_branch,
                &request.title,
                &request.body,
                request.draft,
            )
            .await?;
        let (created, fault) = match outcome {
            WriteOutcome::Confirmed(created) => (created, None),
            WriteOutcome::ConfirmedWithFault { value, fault } => (value, Some(fault)),
            WriteOutcome::Uncertain { detail } => {
                return Ok(CreatedPullRequest::unconfirmed(detail, request.draft));
            }
        };
        if created.number == 0
            || created.web_url.is_empty()
            || created.source.ref_name != request.head_branch
            || created.source.repository_id.as_ref() != Some(identity.remote_id())
            || created.target.ref_name != request.base_branch
            || created.head_oid != request.head_oid
            || created.state != ChangeRequestState::Open
        {
            return Ok(CreatedPullRequest::unconfirmed(
                CREATED_PULL_REQUEST_MISMATCH.to_owned(),
                request.draft,
            ));
        }
        let (sync, sync_error) = match self.sync(sql, connection).await {
            Ok(report) => (Some(report.summary), None),
            Err(error) => (None, Some(error.to_string())),
        };
        Ok(CreatedPullRequest {
            confirmed: true,
            detail: fault,
            number: Some(created.number),
            remote_id: Some(created.id),
            web_url: Some(created.web_url),
            draft: created.draft,
            sync,
            sync_error,
        })
    }

    pub async fn submit_draft(
        &self,
        connection: &HeadlessConnection,
        sql: &SqlStore,
        common_git_dir: &Path,
        request: SubmitReviewDraftRequest,
        revision: String,
        on_file: &[String],
    ) -> Result<SubmitReviewDraftReceipt> {
        let cached = self.cached_repository(sql).await?;
        if request.repository.remote_id != cached.remote_repository_id
            || !request.repository.full_path.eq_ignore_ascii_case(&cached.full_path)
        {
            return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
        }
        require_draft_for_checkout_impl(sql, common_git_dir, &request.review_draft_id).await?;
        connection.adapter.verify_connection().await?;
        follow_recorded_head(sql, &SystemClock, &request.review_draft_id).await?;
        let revision = Some(revision);
        submit_review_draft_on_file(sql, connection, &SystemClock, request, revision, on_file).await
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
        .ok_or_else(|| missing(store::engine::REVIEW_DRAFTS.name(), DRAFT_NOT_FOUND))?;
    if draft.local_repository_id != repository_id {
        return Err(invalid(DRAFT_REPOSITORY_MISMATCH));
    }
    Ok(draft)
}

pub async fn recover_interrupted_submission_for_checkout_impl(
    sql: &SqlStore,
    common_git_dir: &Path,
    review_draft_id: &str,
    clock: &dyn Clock,
) -> Result<()> {
    let draft = require_draft_for_checkout_impl(sql, common_git_dir, review_draft_id).await?;
    if draft.state == store::OutboxState::Sending {
        sql.recover_interrupted_review_draft_submission(draft.id, clock.unix_seconds()?).await?;
    }
    Ok(())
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
        .ok_or_else(|| missing(store::engine::DRAFT_COMMENTS.name(), DRAFT_COMMENT_NOT_FOUND))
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
    session: Option<Arc<OAuthSession>>,
    can_review: bool,
}

impl HeadlessConnection {
    pub fn connect(
        sql: &Arc<SqlStore>,
        profile: &ProviderProfile,
        token: Option<ApiToken>,
        caller: SpendCaller,
    ) -> Result<Self> {
        let sessions = session_dependencies(Arc::clone(sql), Arc::new(OsOAuthCredentialStore))?;
        Self::open(profile, token, caller, &sessions)
    }

    pub fn open(
        profile: &ProviderProfile,
        token: Option<ApiToken>,
        caller: SpendCaller,
        sessions: &SessionDependencies,
    ) -> Result<Self> {
        let credential = match token {
            Some(supplied) => AdapterCredential::Supplied(supplied),
            None => AdapterCredential::Stored { credentials: &OsApiCredentialStore, sessions },
        };
        let restored = provider_adapter::restore_adapter(profile, credential, caller)?;
        let can_review = provider_adapter::review_permitted(
            restored.adapter.scope().instance().kind(),
            profile.oauth.as_ref().map(|grant| grant.scopes.as_slice()),
        );
        Ok(Self { adapter: restored.adapter, session: restored.session, can_review })
    }

    pub async fn oauth_token(&self) -> Result<ApiToken> {
        match &self.session {
            Some(session) => session.access_token().await,
            None => Err(Error::ProviderAccountNotConnected),
        }
    }

    pub async fn refresh_sign_in(&self) -> Result<()> {
        if let Some(session) = &self.session {
            session.access_token().await?;
        }
        Ok(())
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
