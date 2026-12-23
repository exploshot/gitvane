use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::Arc;

use providers::contract::{capability::CapabilityOutcome, dto as domain, identity};
use providers::provider_issues::IssueReport;
use providers::token_scope::TokenWriteAccess;
use providers::transport::{
    origin::InstanceOrigin,
    pagination::{Page, PageCursor},
};
use shared_errors::Error;
use shared_types::provider::*;
use shared_types::{MappedProviderRepository, StaleRemoteUrl};

use crate::provider_adapter::{ProviderCommentWrite, review_verdict};

pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;
const PROFILE_IDENTITY_CHANGED: &str = "Provider profile identity changed";
const TOKEN_WRITE_SCOPE_MISSING: &str =
    "Token scope: the credential cannot write (GitLab scope api is required)";
const TOKEN_WRITE_SCOPE_UNVERIFIABLE: &str = "Token scope: this server does not expose token introspection, so write access could not be verified";

pub fn account_instance(
    account: &ProviderAccountView,
) -> Result<identity::ProviderInstance, Error> {
    Ok(identity::ProviderInstance::new(
        account.kind,
        account.deployment,
        InstanceOrigin::parse(&account.api_origin)?,
        InstanceOrigin::parse(&account.web_origin)?,
    ))
}

pub fn profile_scope(profile: &ProviderProfile) -> Result<identity::AccountScope, Error> {
    store::validate_provider_profile(profile)?;
    let scope = identity::AccountScope::new(
        identity::ProviderInstance::new(
            profile.account.kind,
            profile.account.deployment,
            InstanceOrigin::parse(&profile.account.api_origin)?,
            InstanceOrigin::parse(&profile.account.web_origin)?,
        ),
        identity::AccountId::new(&profile.account.account_id)?,
    );
    if scope.id() != profile.account.connection_id {
        return Err(Error::Validation { reason: PROFILE_IDENTITY_CHANGED.to_owned() });
    }
    Ok(scope)
}

pub type CommentPageReport = dyn Fn(Vec<ProviderReviewComment>) -> Result<(), Error> + Send + Sync;

pub(crate) fn report_partial_page(
    page: &ProviderCommentPage,
    pages: &CommentPageReport,
) -> Result<(), Error> {
    match page.next_cursor {
        Some(_) => pages(page.items.clone()),
        None => Ok(()),
    }
}

pub trait ProviderCommandConnection: Send + Sync {
    fn scope(&self) -> &identity::AccountScope;
    fn can_review(&self) -> bool;
    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess>;
    fn repository<'a>(
        &'a self,
        locator: &'a identity::RepositoryLocator,
    ) -> ProviderFuture<'a, domain::RepositorySummary>;
    fn repository_by_remote_id<'a>(
        &'a self,
        remote_id: &'a identity::RemoteRepositoryId,
    ) -> ProviderFuture<'a, domain::RepositorySummary>;
    fn issues<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        cursor: PageCursor,
        state: ProviderIssueState,
    ) -> ProviderFuture<'a, Page<ProviderIssue>>;
    fn issue<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, ProviderIssue>;
    fn issue_reporting<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        _report: &'a IssueReport,
    ) -> ProviderFuture<'a, ProviderIssue> {
        self.issue(repository, number)
    }
    fn reference_issue<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, Option<ProviderIssue>> {
        Box::pin(async move {
            match self.issue(repository, number).await {
                Ok(issue) => Ok(Some(issue)),
                Err(Error::ProviderIssueIsPullRequest { number: found }) if found == number => {
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        })
    }
    fn transition_issue<'a>(
        &'a self,
        _repository: &'a identity::RepositoryIdentity,
        _number: u64,
        _transition: ProviderIssueTransition,
    ) -> ProviderFuture<'a, ProviderIssue> {
        Box::pin(
            async move { Err(Error::Validation { reason: ISSUE_TRANSITION_UNKNOWN.to_owned() }) },
        )
    }
    fn request<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, domain::ChangeRequest>;
    fn review_decision<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, Option<shared_types::PrReviewDecision>>;
    fn pull_request_events<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>>;
    fn files<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage>;
    fn comments<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage>;
    fn comments_reporting<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        pages: &'a CommentPageReport,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        Box::pin(async move {
            let page = self.comments(repository, number, cursor).await?;
            report_partial_page(&page, pages)?;
            Ok(page)
        })
    }
    fn checks<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        request: &'a domain::ChangeRequest,
        cursor: PageCursor,
        statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage>;
    fn approvals<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>>;
    fn job_log<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        check_id: &'a str,
        search_query: Option<&'a str>,
    ) -> ProviderFuture<'a, domain::JobLog>;
    fn write_review_comment<'a>(
        &'a self,
        write: ProviderCommentWrite,
    ) -> ProviderFuture<'a, ProviderReviewReceipt>;
    fn post_issue_comment<'a>(
        &'a self,
        request: ProviderIssueCommentRequest,
    ) -> ProviderFuture<'a, ProviderIssueCommentOutcome>;
}

pub trait ProviderCommandSource: Send + Sync {
    fn connection<'a>(
        &'a self,
        id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>>;
    fn registered_account_id<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ProviderFuture<'a, store::RecordId>;
    fn cached_repository_path(
        &self,
        account_id: store::RecordId,
        remote_id: String,
    ) -> ProviderFuture<'_, String>;
    fn require_registered_account<'a>(
        &'a self,
        connection_id: &'a str,
        account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()>;
    fn submit_review(
        &self,
        repository: ProviderRepository,
        number: u64,
        expected_head: String,
        verdict: domain::ReviewVerdict,
        body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt>;
    fn pull_request_action(
        &self,
        repository: ProviderRepository,
        number: u64,
        expected_head: String,
        action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt>;
}

pub trait ProviderIssueListSource: Send + Sync {
    fn list_issue_page<'a>(
        &'a self,
        repository: &'a ProviderRepository,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> ProviderFuture<'a, ProviderIssuePage>;
}

impl<T: ProviderCommandSource + ?Sized> ProviderIssueListSource for T {
    fn list_issue_page<'a>(
        &'a self,
        repository: &'a ProviderRepository,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> ProviderFuture<'a, ProviderIssuePage> {
        Box::pin(async move {
            let connection = self.connection(&repository.connection_id).await?;
            let identity = repository_identity(connection.scope(), repository)?;
            let page = connection.issues(&identity, page_cursor(cursor)?, state).await?;
            Ok(provider_issue_page(page))
        })
    }
}

pub trait ProviderIssueBrowserSource: Send + Sync {
    fn issue_browser_repository<'a>(
        &'a self,
        repository: &'a ProviderRepository,
    ) -> ProviderFuture<'a, (identity::AccountScope, domain::RepositorySummary)>;
}

impl<T: ProviderCommandSource + ?Sized> ProviderIssueBrowserSource for T {
    fn issue_browser_repository<'a>(
        &'a self,
        repository: &'a ProviderRepository,
    ) -> ProviderFuture<'a, (identity::AccountScope, domain::RepositorySummary)> {
        Box::pin(async move {
            let connection = self.connection(&repository.connection_id).await?;
            let identity = repository_identity(connection.scope(), repository)?;
            let mapped = connection.repository(identity.locator()).await?;
            Ok((connection.scope().clone(), mapped))
        })
    }
}

pub const BROWSER_REVIEW_TARGET_NOT_CACHED: &str = "Pull request repository is not cached";
const MIN_BROWSER_REVIEW_NUMBER: u64 = 1;
const BROWSER_REVIEW_NUMBER_INVALID: &str = "Pull request number must be positive";
const BROWSER_REVIEW_URL_INVALID: &str = "Pull request browser URL is invalid";
const REVIEW_DETAIL_NUMBER_INVALID: &str = "Pull request detail number is invalid";
const PROVIDER_REPOSITORY_PATH_CHANGED: &str = "Provider returned a different repository";
const REVIEW_PAGE_NUMBER_INVALID: &str = "Pull request page number is invalid";
const LINKED_REMOTE_ID_UNKNOWN: &str = "Linked provider repository is not cached";
const LINKED_REMOTE_ID_NOT_LINKED: &str = "Provider repository is not linked to a local repository";
const REVIEW_REPOSITORY_IDENTITY_CHANGED: &str = "Provider review repository identity changed";
const ISSUE_PATH: &str = "issues";
const MERGE_REQUEST_REFERENCE_UNSUPPORTED: &str =
    "Merge request references need a GitLab repository";
const GITLAB_BROWSER_SEPARATOR: &str = "-";
const GITLAB_PROJECT_ID_INVALID: &str = "GitLab project id must be numeric";
const PROVIDER_REFERENCE_NUMBER_INVALID: &str = "Provider reference number must be positive";
const PROVIDER_REFERENCE_KIND_CHANGED: &str = "Provider reference kind changed";
const ISSUE_TRANSITION_UNKNOWN: &str = "issue transition is not offered by this provider";
const PROVIDER_ISSUE_NUMBER_CHANGED: &str = "Provider issue number changed";
const PROVIDER_REQUEST_NUMBER_CHANGED: &str = "Provider pull request number changed";
const MERGE_REQUEST_REQUIRES_GITLAB: &str = "Merge request reference requires GitLab";
const REFERENCE_FACT_PAGE_LIMIT: &str = "Provider reference facts exceed the page limit";
const REFERENCE_FACT_CURSOR_REPEATED: &str = "Provider reference facts repeated a page";
const PROVIDER_CHECK_ID_INVALID: &str = "Provider check id must be numeric";
const MAX_PROVIDER_PAGES: usize = 20;
const COMMENT_PAGE_LIMIT: &str = "Provider comments exceed the page limit";
const COMMENT_CURSOR_REPEATED: &str = "Provider comments repeated a page";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReferenceCheckSelection {
    All,
    LatestByContext,
    CurrentPipeline,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

pub fn page_cursor(cursor: Option<String>) -> Result<PageCursor, Error> {
    match cursor {
        None => Ok(PageCursor::First),
        Some(cursor) => PageCursor::from_next(&cursor),
    }
}

pub fn repository_identity_from_parts(
    scope: &identity::AccountScope,
    remote_id: &str,
    full_path: &str,
) -> Result<identity::RepositoryIdentity, Error> {
    Ok(identity::RepositoryIdentity::new(
        scope.clone(),
        identity::RemoteRepositoryId::new(remote_id)?,
        identity::RepositoryLocator::parse(full_path)?,
    ))
}

pub fn repository_identity(
    scope: &identity::AccountScope,
    repository: &ProviderRepository,
) -> Result<identity::RepositoryIdentity, Error> {
    if repository.connection_id != scope.id() {
        return Err(invalid("Repository belongs to another provider account"));
    }
    repository_identity_from_parts(scope, &repository.remote_id, &repository.full_path)
}

pub async fn resolve_current_provider_repository(
    source: &impl ProviderCommandSource,
    repository: &ProviderRepository,
) -> Result<(Arc<dyn ProviderCommandConnection>, ProviderRepository), Error> {
    let connection = source.connection(&repository.connection_id).await?;
    let requested = repository_identity(connection.scope(), repository)?;
    let identified = resolve_repository_by_path_or_remote_id(
        connection.scope().instance().kind(),
        connection.repository(requested.locator()).await,
        requested.locator(),
        Some(requested.remote_id().as_str()),
        |remote_id| {
            let connection = Arc::clone(&connection);
            async move { connection.repository_by_remote_id(&remote_id).await }
        },
    )
    .await
    .map_err(|error| match error {
        Error::ProviderRepositoryIdentityChanged { .. } => {
            invalid(REVIEW_REPOSITORY_IDENTITY_CHANGED)
        }
        other => other,
    })?;
    if identified.stale_remote_url.is_none()
        && !identified.summary.full_path.eq_ignore_ascii_case(&repository.full_path)
    {
        return Err(invalid(REVIEW_REPOSITORY_IDENTITY_CHANGED));
    }
    Ok((connection, repository_dto(&repository.connection_id, identified.summary)))
}

pub async fn resolve_provider_review_read_target(
    source: &impl ProviderCommandSource,
    repository: &ProviderRepository,
) -> Result<(Arc<dyn ProviderCommandConnection>, identity::RepositoryIdentity), Error> {
    let (connection, current) = resolve_current_provider_repository(source, repository).await?;
    let identity = repository_identity(connection.scope(), &current)?;
    Ok((connection, identity))
}

pub fn repository_dto(connection_id: &str, value: domain::RepositorySummary) -> ProviderRepository {
    ProviderRepository {
        connection_id: connection_id.into(),
        remote_id: value.remote_id.as_str().into(),
        full_path: value.full_path,
        web_url: value.web_url,
        can_write: value.permissions.write,
    }
}

pub fn mapped_repository(
    connection_id: &str,
    locator: &identity::RepositoryLocator,
    summary: domain::RepositorySummary,
) -> Result<ProviderRepository, Error> {
    if !summary.full_path.eq_ignore_ascii_case(&locator.full_path()) {
        return Err(invalid(PROVIDER_REPOSITORY_PATH_CHANGED));
    }
    Ok(repository_dto(connection_id, summary))
}

pub fn provider_issue_page(page: Page<ProviderIssue>) -> ProviderIssuePage {
    let records = page.items.iter().map(providers::issue_sources::provider).collect();
    ProviderIssuePage {
        items: page.items,
        records,
        next_cursor: page.next.map(|url| url.to_string()),
    }
}

fn request_dto(value: domain::ChangeRequest) -> ProviderChangeRequest {
    ProviderChangeRequest {
        id: value.id,
        number: value.number,
        title: value.title,
        body: value.body,
        state: match value.state {
            domain::ChangeRequestState::Open => ProviderRequestState::Open,
            domain::ChangeRequestState::Closed => ProviderRequestState::Closed,
            domain::ChangeRequestState::Merged => ProviderRequestState::Merged,
            domain::ChangeRequestState::Locked => ProviderRequestState::Locked,
        },
        draft: value.draft,
        author: value.author,
        source_branch: value.source.branch_name().map(str::to_owned),
        target_branch: value.target.ref_name,
        head_oid: value.head_oid,
        base_oid: value.base_oid,
        changed_files: value.changed_files,
        commit_count: value.commit_count,
        from_fork: value.from_fork,
        web_url: value.web_url,
        updated_at: value.updated_at.as_str().into(),
    }
}

fn job_log_dto(value: domain::JobLog) -> ProviderJobLog {
    ProviderJobLog {
        check_id: value.check_id,
        lines: value
            .lines
            .into_iter()
            .map(|line| ProviderJobLogLine { number: line.number, text: line.text })
            .collect(),
        truncated: value.truncated,
        byte_length: value.byte_length,
        ansi_stripped: value.ansi_stripped,
        search_hits: value
            .search_hits
            .into_iter()
            .map(|hit| ProviderJobLogSearchHit { line: hit.line, column: hit.column })
            .collect(),
        search_hits_truncated: value.search_hits_truncated,
    }
}

pub async fn map_provider_repository_impl(
    source: &impl ProviderCommandSource,
    connection_id: String,
    full_path: String,
) -> Result<ProviderRepository, Error> {
    let connection = source.connection(&connection_id).await?;
    let locator = identity::RepositoryLocator::parse(&full_path)?;
    let summary = connection.repository(&locator).await?;
    mapped_repository(&connection_id, &locator, summary)
}

pub async fn map_provider_repository_and_cache_impl(
    source: &impl ProviderCommandSource,
    sql: &store::SqlStore,
    connection_id: String,
    full_path: String,
    expected_remote_id: Option<String>,
) -> Result<ProviderRepository, Error> {
    let repository = map_provider_repository_impl(source, connection_id.clone(), full_path).await?;
    if expected_remote_id.is_some_and(|expected| expected != repository.remote_id) {
        return Err(Error::ProviderRepositoryIdentityChanged { full_path: repository.full_path });
    }
    let account_id = source.registered_account_id(&connection_id).await?;
    source.require_registered_account(&connection_id, &account_id).await?;
    sql.cache_provider_repository(
        account_id,
        repository.remote_id.clone(),
        repository.full_path.clone(),
    )
    .await?;
    Ok(repository)
}

pub const RENAMED_REPOSITORY_STATUS_CODES: [u16; 6] = [301, 302, 303, 307, 308, 404];
const GITHUB_RENAMED_STATUS: u16 = 301;

fn confirms_rename(kind: identity::ProviderKind, error: &Error) -> bool {
    let Error::ProviderResponse { status_code, .. } = error else {
        return false;
    };
    match kind {
        identity::ProviderKind::GitLab => RENAMED_REPOSITORY_STATUS_CODES.contains(status_code),
        identity::ProviderKind::GitHub => *status_code == GITHUB_RENAMED_STATUS,
        identity::ProviderKind::Forgejo => false,
    }
}

pub struct LinkedRepositoryRequest {
    pub connection_id: String,
    pub provider_account_id: String,
    pub full_path: String,
    pub linked_remote_id: Option<String>,
}

pub struct IdentifiedRepository {
    pub summary: domain::RepositorySummary,
    pub stale_remote_url: Option<StaleRemoteUrl>,
}

fn require_cached_identity(
    cached_remote_id: Option<&str>,
    summary: &domain::RepositorySummary,
) -> Result<(), Error> {
    match cached_remote_id {
        Some(cached) if cached != summary.remote_id.as_str() => {
            Err(Error::ProviderRepositoryIdentityChanged { full_path: summary.full_path.clone() })
        }
        _ => Ok(()),
    }
}

// A path miss is a rename only when the provider
// confirms it and the stored id still names a repository at another path.
pub async fn resolve_repository_by_path_or_remote_id<F, Fut>(
    kind: identity::ProviderKind,
    path_lookup: Result<domain::RepositorySummary, Error>,
    locator: &identity::RepositoryLocator,
    cached_remote_id: Option<&str>,
    by_remote_id: F,
) -> Result<IdentifiedRepository, Error>
where
    F: FnOnce(identity::RemoteRepositoryId) -> Fut,
    Fut: Future<Output = Result<domain::RepositorySummary, Error>>,
{
    let error = match path_lookup {
        Ok(summary) => {
            require_cached_identity(cached_remote_id, &summary)?;
            return Ok(IdentifiedRepository { summary, stale_remote_url: None });
        }
        Err(error) => error,
    };
    let Some(cached_remote_id) = cached_remote_id.filter(|_| confirms_rename(kind, &error)) else {
        return Err(error);
    };
    let summary = by_remote_id(identity::RemoteRepositoryId::new(cached_remote_id)?).await?;
    require_cached_identity(Some(cached_remote_id), &summary)?;
    let remote_full_path = locator.full_path();
    if summary.full_path.eq_ignore_ascii_case(&remote_full_path) {
        return Err(error);
    }
    let stale_remote_url =
        StaleRemoteUrl { remote_full_path, current_full_path: summary.full_path.clone() };
    Ok(IdentifiedRepository { summary, stale_remote_url: Some(stale_remote_url) })
}

pub async fn map_linked_repository<F, Fut>(
    connection_id: &str,
    kind: identity::ProviderKind,
    locator: &identity::RepositoryLocator,
    cached_remote_id: Option<&str>,
    path_lookup: Result<domain::RepositorySummary, Error>,
    by_remote_id: F,
) -> Result<MappedProviderRepository, Error>
where
    F: FnOnce(identity::RemoteRepositoryId) -> Fut,
    Fut: Future<Output = Result<domain::RepositorySummary, Error>>,
{
    let identified = resolve_repository_by_path_or_remote_id(
        kind,
        path_lookup,
        locator,
        cached_remote_id,
        by_remote_id,
    )
    .await?;
    match identified.stale_remote_url {
        Some(stale) => Ok(MappedProviderRepository {
            repository: repository_dto(connection_id, identified.summary),
            stale_remote_url: Some(stale),
        }),
        None => Ok(MappedProviderRepository {
            repository: mapped_repository(connection_id, locator, identified.summary)?,
            stale_remote_url: None,
        }),
    }
}

pub async fn map_repository_by_remote_id<F, Fut>(
    connection_id: &str,
    locator: &identity::RepositoryLocator,
    remote_id: &str,
    by_remote_id: F,
) -> Result<MappedProviderRepository, Error>
where
    F: FnOnce(identity::RemoteRepositoryId) -> Fut,
    Fut: Future<Output = Result<domain::RepositorySummary, Error>>,
{
    if remote_id.is_empty() || !remote_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid(GITLAB_PROJECT_ID_INVALID));
    }
    let summary = by_remote_id(identity::RemoteRepositoryId::new(remote_id)?).await?;
    require_cached_identity(Some(remote_id), &summary)?;
    let requested_path = locator.full_path();
    let stale_remote_url =
        (!summary.full_path.eq_ignore_ascii_case(&requested_path)).then(|| StaleRemoteUrl {
            remote_full_path: requested_path,
            current_full_path: summary.full_path.clone(),
        });
    Ok(MappedProviderRepository {
        repository: repository_dto(connection_id, summary),
        stale_remote_url,
    })
}

pub async fn map_account_repository<P, PF, B, BF>(
    connection_id: &str,
    kind: identity::ProviderKind,
    locator: &identity::RepositoryLocator,
    remote_id: Option<&str>,
    by_path: P,
    by_remote_id: B,
) -> Result<MappedProviderRepository, Error>
where
    P: FnOnce() -> PF,
    PF: Future<Output = Result<domain::RepositorySummary, Error>>,
    B: FnOnce(identity::RemoteRepositoryId) -> BF,
    BF: Future<Output = Result<domain::RepositorySummary, Error>>,
{
    if kind != identity::ProviderKind::Forgejo
        && let Some(remote_id) = remote_id
    {
        if remote_id.is_empty() || !remote_id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid(GITLAB_PROJECT_ID_INVALID));
        }
        match by_path().await {
            Ok(summary) => {
                if kind == identity::ProviderKind::GitHub {
                    require_cached_identity(Some(remote_id), &summary)?;
                }
                return Ok(MappedProviderRepository {
                    repository: mapped_repository(connection_id, locator, summary)?,
                    stale_remote_url: None,
                });
            }
            Err(error) if confirms_rename(kind, &error) => {
                let mapped =
                    map_repository_by_remote_id(connection_id, locator, remote_id, by_remote_id)
                        .await?;
                return if mapped.stale_remote_url.is_some() { Ok(mapped) } else { Err(error) };
            }
            Err(error) => return Err(error),
        }
    }
    let summary = by_path().await?;
    require_cached_identity(remote_id, &summary)?;
    Ok(MappedProviderRepository {
        repository: mapped_repository(connection_id, locator, summary)?,
        stale_remote_url: None,
    })
}

pub async fn persist_repository_rename(
    sql: &store::SqlStore,
    provider_account_id: &store::RecordId,
    mapped: &MappedProviderRepository,
) -> Result<(), Error> {
    if mapped.stale_remote_url.is_none() {
        return Ok(());
    }
    sql.rename_provider_repository(
        provider_account_id.clone(),
        mapped.repository.remote_id.clone(),
        mapped.repository.full_path.clone(),
    )
    .await?;
    Ok(())
}

async fn linked_cached_remote_id(
    sql: &store::SqlStore,
    account_id: &store::RecordId,
    linked_remote_id: Option<String>,
    full_path: String,
) -> Result<Option<String>, Error> {
    let Some(linked_remote_id) = linked_remote_id else {
        let cached =
            sql.find_provider_repository_by_full_path(account_id.clone(), full_path).await?;
        return Ok(cached.map(|record| record.remote_repository_id));
    };
    let record = sql
        .find_provider_repository_by_remote_id(account_id.clone(), linked_remote_id)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_REPOSITORY_TABLE,
            detail: LINKED_REMOTE_ID_UNKNOWN.to_owned(),
        })?;
    sql.find_repository_provider_link_by_provider_repository(record.id).await?.ok_or_else(
        || Error::RecordNotFound {
            table: store::REPOSITORY_PROVIDER_LINK_TABLE,
            detail: LINKED_REMOTE_ID_NOT_LINKED.to_owned(),
        },
    )?;
    Ok(Some(record.remote_repository_id))
}

pub async fn map_linked_provider_repository_impl(
    source: &impl ProviderCommandSource,
    sql: &store::SqlStore,
    request: LinkedRepositoryRequest,
) -> Result<MappedProviderRepository, Error> {
    let account_id = store::RecordId::parse(&request.provider_account_id)?;
    source.require_registered_account(&request.connection_id, &account_id).await?;
    let connection = source.connection(&request.connection_id).await?;
    let locator = identity::RepositoryLocator::parse(&request.full_path)?;
    let cached_remote_id =
        linked_cached_remote_id(sql, &account_id, request.linked_remote_id, request.full_path)
            .await?;
    let mapped = map_linked_repository(
        &request.connection_id,
        connection.scope().instance().kind(),
        &locator,
        cached_remote_id.as_deref(),
        connection.repository(&locator).await,
        |remote_id| async move { connection.repository_by_remote_id(&remote_id).await },
    )
    .await?;
    persist_repository_rename(sql, &account_id, &mapped).await?;
    Ok(mapped)
}

pub async fn list_provider_issues_impl(
    source: &impl ProviderIssueListSource,
    repository: ProviderRepository,
    cursor: Option<String>,
    state: ProviderIssueState,
) -> Result<ProviderIssuePage, Error> {
    source.list_issue_page(&repository, cursor, state).await
}

pub async fn get_provider_issue_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    report: &IssueReport,
) -> Result<ProviderIssue, Error> {
    let connection = source.connection(&repository.connection_id).await?;
    let identity = repository_identity(connection.scope(), &repository)?;
    connection.issue_reporting(&identity, number, report).await
}

pub async fn transition_provider_issue_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    transition_id: &str,
) -> Result<ProviderIssue, Error> {
    let connection = source.connection(&repository.connection_id).await?;
    let identity = repository_identity(connection.scope(), &repository)?;
    let transition =
        ProviderIssueTransition::resolve(connection.scope().instance().kind(), transition_id)
            .ok_or_else(|| Error::Validation { reason: ISSUE_TRANSITION_UNKNOWN.to_owned() })?;
    connection.transition_issue(&identity, number, transition).await
}

pub async fn get_provider_reference_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    merge_request: bool,
) -> Result<ProviderReferenceOutcome, Error> {
    if number == 0 {
        return Err(invalid(PROVIDER_REFERENCE_NUMBER_INVALID));
    }
    let connection = source.connection(&repository.connection_id).await?;
    let identity = repository_identity(connection.scope(), &repository)?;
    if merge_request && connection.scope().instance().kind() != identity::ProviderKind::GitLab {
        return Err(invalid(MERGE_REQUEST_REQUIRES_GITLAB));
    }
    if !merge_request {
        match connection.reference_issue(&identity, number).await? {
            Some(issue) => {
                if issue.number != number {
                    return Err(invalid(PROVIDER_ISSUE_NUMBER_CHANGED));
                }
                return Ok(ProviderReferenceOutcome::Issue { issue });
            }
            None if connection.scope().instance().kind() != identity::ProviderKind::GitLab => {}
            None => return Err(invalid(PROVIDER_REFERENCE_KIND_CHANGED)),
        }
    }
    let request = connection.request(&identity, number).await?;
    if request.number != number {
        return Err(invalid(PROVIDER_REQUEST_NUMBER_CHANGED));
    }
    let (checks, statuses, review_decision) = tokio::join!(
        reference_checks(&*connection, &identity, &request, false),
        reference_checks(&*connection, &identity, &request, true),
        connection.review_decision(&identity, number),
    );
    let mut diagnostics = Vec::new();
    let checks = page_or_diagnostic(
        checks.map(Some),
        ProviderReviewDiagnosticKind::Checks,
        None,
        &mut diagnostics,
    );
    let statuses = page_or_diagnostic(
        statuses.map(Some),
        ProviderReviewDiagnosticKind::Statuses,
        None,
        &mut diagnostics,
    );
    let review_decision = page_or_diagnostic(
        review_decision,
        ProviderReviewDiagnosticKind::Approvals,
        None,
        &mut diagnostics,
    );
    Ok(ProviderReferenceOutcome::PullRequest {
        request: request_dto(request),
        checks,
        statuses,
        review_decision,
        diagnostics,
    })
}

async fn reference_checks(
    connection: &dyn ProviderCommandConnection,
    identity: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
    statuses: bool,
) -> Result<ProviderCheckPage, Error> {
    let selection = match (connection.scope().instance().kind(), statuses) {
        (identity::ProviderKind::GitHub | identity::ProviderKind::Forgejo, true) => {
            ReferenceCheckSelection::LatestByContext
        }
        (identity::ProviderKind::GitLab, false) => ReferenceCheckSelection::CurrentPipeline,
        _ => ReferenceCheckSelection::All,
    };
    collect_reference_check_pages(
        |cursor| connection.checks(identity, request, cursor, statuses),
        selection,
    )
    .await
}

pub async fn collect_reference_check_pages<F, Fut>(
    read: F,
    selection: ReferenceCheckSelection,
) -> Result<ProviderCheckPage, Error>
where
    F: FnMut(PageCursor) -> Fut,
    Fut: Future<Output = Result<ProviderCheckPage, Error>>,
{
    let pages = collect_cursor_pages(
        read,
        |page| page.next_cursor.clone(),
        MAX_PROVIDER_PAGES,
        (REFERENCE_FACT_CURSOR_REPEATED, REFERENCE_FACT_PAGE_LIMIT),
    )
    .await?;
    let mut items = Vec::new();
    let mut diagnostics = Vec::new();
    for page in pages {
        items.extend(page.items);
        diagnostics.extend(page.diagnostics);
    }
    let items = match selection {
        ReferenceCheckSelection::All => items,
        ReferenceCheckSelection::LatestByContext => latest_by_context(items)?,
        ReferenceCheckSelection::CurrentPipeline => latest_by(items, |_| ())?,
    };
    Ok(ProviderCheckPage { items, next_cursor: None, diagnostics })
}

async fn collect_cursor_pages<P, F, Fut>(
    mut read: F,
    next_cursor: impl Fn(&P) -> Option<String>,
    page_limit: usize,
    (repeated, exceeded): (&str, &str),
) -> Result<Vec<P>, Error>
where
    F: FnMut(PageCursor) -> Fut,
    Fut: Future<Output = Result<P, Error>>,
{
    let mut cursor = PageCursor::First;
    let mut visited = HashSet::new();
    let mut pages = Vec::new();
    for _ in 0..page_limit {
        let page = read(cursor).await?;
        let next = next_cursor(&page);
        pages.push(page);
        let Some(next) = next else {
            return Ok(pages);
        };
        if !visited.insert(next.clone()) {
            return Err(invalid(repeated));
        }
        cursor = PageCursor::from_next(&next)?;
    }
    Err(invalid(exceeded))
}

pub(crate) fn latest_by_context(items: Vec<ProviderCheck>) -> Result<Vec<ProviderCheck>, Error> {
    latest_by(items, |item| item.name.clone())
}

fn latest_by<K: Eq + Hash>(
    items: Vec<ProviderCheck>,
    key: impl Fn(&ProviderCheck) -> K,
) -> Result<Vec<ProviderCheck>, Error> {
    let mut places = HashMap::new();
    let mut latest: Vec<ProviderCheck> = Vec::new();
    for item in items {
        match places.entry(key(&item)) {
            Entry::Vacant(place) => {
                place.insert(latest.len());
                latest.push(item);
            }
            Entry::Occupied(place) => {
                let kept = latest
                    .get_mut(*place.get())
                    .ok_or_else(|| invalid(PROVIDER_CHECK_ID_INVALID))?;
                if numeric_check_id(&item)? > numeric_check_id(kept)? {
                    *kept = item;
                }
            }
        }
    }
    Ok(latest)
}

fn numeric_check_id(check: &ProviderCheck) -> Result<u64, Error> {
    check.id.parse::<u64>().map_err(|_| invalid(PROVIDER_CHECK_ID_INVALID))
}

pub async fn provider_issue_browser_url_impl(
    source: &impl ProviderIssueBrowserSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<String, Error> {
    let (scope, mapped) = source.issue_browser_repository(&repository).await?;
    let identity = repository_identity(&scope, &repository)?;
    if mapped.remote_id != *identity.remote_id() || mapped.full_path != repository.full_path {
        return Err(invalid("Issue repository identity changed"));
    }
    providers::provider_issues::issue_browser_url(scope.instance(), identity.locator(), number)
}

pub fn validate_change_request_browser_url(
    origin: &InstanceOrigin,
    raw: &str,
) -> Result<String, Error> {
    if raw.is_empty()
        || raw.len() > providers::transport::origin::MAX_REQUEST_URL_BYTES
        || raw.chars().any(char::is_control)
    {
        return Err(invalid(BROWSER_REVIEW_URL_INVALID));
    }
    let url = url::Url::parse(raw).map_err(|_| invalid(BROWSER_REVIEW_URL_INVALID))?;
    Ok(origin.accept(&url)?.to_string())
}

fn repository_segments(locator: &identity::RepositoryLocator) -> Vec<&str> {
    let mut segments: Vec<&str> = locator.namespace().iter().map(String::as_str).collect();
    segments.push(locator.name());
    segments
}

pub fn repository_browser_url(
    instance: &identity::ProviderInstance,
    locator: &identity::RepositoryLocator,
) -> Result<String, Error> {
    Ok(instance.web_origin().resolve(&repository_segments(locator), &[])?.to_string())
}

pub fn change_request_browser_url(
    instance: &identity::ProviderInstance,
    locator: &identity::RepositoryLocator,
    number: u64,
) -> Result<String, Error> {
    change_request_origin_url(instance.kind(), instance.web_origin(), locator, number)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceUrls {
    kind: ProviderKind,
    repository_web_url: String,
}

impl ReferenceUrls {
    pub fn new(kind: ProviderKind, repository_web_url: &str) -> Self {
        Self { kind, repository_web_url: repository_web_url.to_owned() }
    }

    pub fn issue(&self, number: u64) -> Result<String, Error> {
        let tail: &[&str] = if self.kind == ProviderKind::GitLab {
            &[GITLAB_BROWSER_SEPARATOR, ISSUE_PATH]
        } else {
            &[ISSUE_PATH]
        };
        self.resolve(tail, number)
    }

    pub fn merge_request(&self, number: u64) -> Result<String, Error> {
        if self.kind != ProviderKind::GitLab {
            return Err(invalid(MERGE_REQUEST_REFERENCE_UNSUPPORTED));
        }
        self.change_request(number)
    }

    pub fn change_request(&self, number: u64) -> Result<String, Error> {
        self.resolve(self.kind.change_request_path(), number)
    }

    fn resolve(&self, tail: &[&str], number: u64) -> Result<String, Error> {
        if number < MIN_BROWSER_REVIEW_NUMBER {
            return Err(invalid(BROWSER_REVIEW_NUMBER_INVALID));
        }
        let origin = InstanceOrigin::parse(&self.repository_web_url)?;
        let number = number.to_string();
        let mut segments = tail.to_vec();
        segments.push(&number);
        Ok(origin.resolve(&segments, &[])?.to_string())
    }
}

fn change_request_origin_url(
    kind: ProviderKind,
    origin: &InstanceOrigin,
    locator: &identity::RepositoryLocator,
    number: u64,
) -> Result<String, Error> {
    if number < MIN_BROWSER_REVIEW_NUMBER {
        return Err(invalid(BROWSER_REVIEW_NUMBER_INVALID));
    }
    let mut segments = repository_segments(locator);
    if kind != ProviderKind::GitLab {
        locator.require_flat()?;
    }
    segments.extend(kind.change_request_path());
    let number = number.to_string();
    segments.push(&number);
    Ok(origin.resolve(&segments, &[])?.to_string())
}

pub async fn change_request_browser_url_impl(
    source: &impl ProviderCommandSource,
    connection_id: String,
    remote_id: String,
    number: u64,
) -> Result<String, Error> {
    if number < MIN_BROWSER_REVIEW_NUMBER {
        return Err(invalid(BROWSER_REVIEW_NUMBER_INVALID));
    }
    let remote_id = identity::RemoteRepositoryId::new(&remote_id)?;
    let connection = source.connection(&connection_id).await?;
    let account_id = source.registered_account_id(&connection_id).await?;
    let full_path =
        source.cached_repository_path(account_id.clone(), remote_id.as_str().to_owned()).await?;
    let repository = identity::RepositoryIdentity::new(
        connection.scope().clone(),
        remote_id,
        identity::RepositoryLocator::parse(&full_path)?,
    );
    let request = connection.request(&repository, number).await?;
    if request.number != number {
        return Err(invalid(BROWSER_REVIEW_URL_INVALID));
    }
    let url =
        change_request_browser_url(connection.scope().instance(), repository.locator(), number)?;
    source.require_registered_account(&connection_id, &account_id).await?;
    Ok(url)
}

pub async fn get_provider_review_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewDetail, Error> {
    let (overview, comments) = tokio::join!(
        get_provider_review_overview_impl(source, repository.clone(), number),
        load_provider_review_comments_impl(source, repository, number, &|_| Ok(())),
    );
    let mut detail = overview?;
    match comments {
        Ok(page) => detail.comments = page,
        Err(error) => detail.diagnostics.push(ProviderReviewDiagnostic {
            kind: ProviderReviewDiagnosticKind::Comments,
            message: error.to_string(),
        }),
    }
    Ok(detail)
}

pub async fn load_provider_review_comments_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    report: &CommentPageReport,
) -> Result<ProviderCommentPage, Error> {
    let (connection, repository) = resolve_provider_review_read_target(source, &repository).await?;
    let pages = collect_cursor_pages(
        |cursor| connection.comments_reporting(&repository, number, cursor, report),
        |page| page.next_cursor.clone(),
        MAX_PROVIDER_PAGES,
        (COMMENT_CURSOR_REPEATED, COMMENT_PAGE_LIMIT),
    )
    .await?;
    let mut items = Vec::new();
    let mut pending_review = None;
    for page in pages {
        items.extend(page.items);
        pending_review = page.pending_review.or(pending_review);
    }
    Ok(ProviderCommentPage { items, pending_review, next_cursor: None })
}

pub async fn load_provider_review_events_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>, Error> {
    let (connection, repository) = resolve_provider_review_read_target(source, &repository).await?;
    connection.pull_request_events(&repository, number).await
}

pub async fn get_provider_review_overview_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewDetail, Error> {
    let (connection, repository) = resolve_provider_review_read_target(source, &repository).await?;
    let request = connection.request(&repository, number).await?;
    ensure_review_request_number(&request, number)?;
    let (files, status) = tokio::join!(
        connection.files(&repository, number, PageCursor::First),
        review_status(connection.as_ref(), &repository, &request, number),
    );
    let mut diagnostics = Vec::new();
    let files = page_or_diagnostic(
        files,
        ProviderReviewDiagnosticKind::Files,
        ProviderFilePage { items: Vec::new(), next_cursor: None },
        &mut diagnostics,
    );
    diagnostics.extend(status.diagnostics);
    Ok(ProviderReviewDetail {
        request: request_dto(request),
        files,
        comments: empty_comment_page(),
        checks: status.checks,
        statuses: status.statuses,
        actions: status.actions,
        diagnostics,
    })
}

pub async fn get_provider_review_files_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewDetail, Error> {
    let (connection, repository) = resolve_provider_review_read_target(source, &repository).await?;
    let (request, files) = tokio::join!(
        connection.request(&repository, number),
        connection.files(&repository, number, PageCursor::First),
    );
    let request = request?;
    ensure_review_request_number(&request, number)?;
    let mut diagnostics = Vec::new();
    let files = page_or_diagnostic(
        files,
        ProviderReviewDiagnosticKind::Files,
        ProviderFilePage { items: Vec::new(), next_cursor: None },
        &mut diagnostics,
    );
    Ok(ProviderReviewDetail {
        request: request_dto(request),
        files,
        comments: empty_comment_page(),
        checks: empty_check_page(),
        statuses: empty_check_page(),
        actions: Vec::new(),
        diagnostics,
    })
}

pub async fn get_provider_review_status_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewStatus, Error> {
    review_status_of(source, repository, number, ChecksOf::Source).await
}

pub async fn get_provider_target_status_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewStatus, Error> {
    review_status_of(source, repository, number, ChecksOf::Target).await
}

#[derive(Clone, Copy)]
enum ChecksOf {
    Source,
    Target,
}

async fn review_status_of(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    checks_of: ChecksOf,
) -> Result<ProviderReviewStatus, Error> {
    let (connection, repository) = resolve_provider_review_read_target(source, &repository).await?;
    let mut request = connection.request(&repository, number).await?;
    ensure_review_request_number(&request, number)?;
    if matches!(checks_of, ChecksOf::Target) {
        request.from_fork = false;
    }
    Ok(review_status(connection.as_ref(), &repository, &request, number).await)
}

fn ensure_review_request_number(request: &domain::ChangeRequest, number: u64) -> Result<(), Error> {
    if request.number == number { Ok(()) } else { Err(invalid(REVIEW_DETAIL_NUMBER_INVALID)) }
}

pub(crate) fn empty_check_page() -> ProviderCheckPage {
    ProviderCheckPage { items: Vec::new(), next_cursor: None, diagnostics: Vec::new() }
}

fn empty_comment_page() -> ProviderCommentPage {
    ProviderCommentPage { items: Vec::new(), pending_review: None, next_cursor: None }
}

fn page_or_diagnostic<T>(
    page: Result<T, Error>,
    kind: ProviderReviewDiagnosticKind,
    empty: T,
    diagnostics: &mut Vec<ProviderReviewDiagnostic>,
) -> T {
    match page {
        Ok(page) => page,
        Err(error) => {
            diagnostics.push(ProviderReviewDiagnostic { kind, message: error.to_string() });
            empty
        }
    }
}

async fn review_status(
    connection: &dyn ProviderCommandConnection,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
    number: u64,
) -> ProviderReviewStatus {
    let (checks, statuses) = tokio::join!(
        collect_reference_check_pages(
            |cursor| connection.checks(repository, request, cursor, false),
            ReferenceCheckSelection::All,
        ),
        reference_checks(connection, repository, request, true),
    );
    let mut diagnostics = Vec::new();
    let checks = page_or_diagnostic(
        checks,
        ProviderReviewDiagnosticKind::Checks,
        empty_check_page(),
        &mut diagnostics,
    );
    let statuses = page_or_diagnostic(
        statuses,
        ProviderReviewDiagnosticKind::Statuses,
        empty_check_page(),
        &mut diagnostics,
    );
    let actions = if !connection.can_review() {
        Vec::new()
    } else {
        match connection.scope().instance().kind() {
            identity::ProviderKind::GitHub | identity::ProviderKind::Forgejo => vec![
                ProviderReviewAction::Comment,
                ProviderReviewAction::Approve,
                ProviderReviewAction::RequestChanges,
            ],
            identity::ProviderKind::GitLab => match connection.token_write_access().await {
                Ok(TokenWriteAccess::Granted) => {
                    match connection.approvals(repository, number).await {
                        Ok(CapabilityOutcome::Available(_)) => {
                            vec![ProviderReviewAction::Comment, ProviderReviewAction::Approve]
                        }
                        Ok(CapabilityOutcome::Unavailable { detail, .. }) => {
                            diagnostics.push(ProviderReviewDiagnostic {
                                kind: ProviderReviewDiagnosticKind::Approvals,
                                message: detail.to_string(),
                            });
                            vec![ProviderReviewAction::Comment]
                        }
                        Err(error) => {
                            diagnostics.push(ProviderReviewDiagnostic {
                                kind: ProviderReviewDiagnosticKind::Approvals,
                                message: error.to_string(),
                            });
                            vec![ProviderReviewAction::Comment]
                        }
                    }
                }
                Ok(TokenWriteAccess::ReadOnly) => {
                    diagnostics.push(ProviderReviewDiagnostic {
                        kind: ProviderReviewDiagnosticKind::TokenScope,
                        message: TOKEN_WRITE_SCOPE_MISSING.to_owned(),
                    });
                    Vec::new()
                }
                Ok(TokenWriteAccess::Unverifiable) => {
                    diagnostics.push(ProviderReviewDiagnostic {
                        kind: ProviderReviewDiagnosticKind::TokenScope,
                        message: TOKEN_WRITE_SCOPE_UNVERIFIABLE.to_owned(),
                    });
                    Vec::new()
                }
                Err(error) => {
                    diagnostics.push(ProviderReviewDiagnostic {
                        kind: ProviderReviewDiagnosticKind::TokenScope,
                        message: error.to_string(),
                    });
                    Vec::new()
                }
            },
        }
    };
    ProviderReviewStatus {
        head_oid: request.head_oid.clone(),
        checks,
        statuses,
        actions,
        diagnostics,
    }
}

pub async fn open_provider_review_impl(
    source: &impl ProviderCommandSource,
    repository: &ProviderRepository,
    number: u64,
    expected_head: &str,
) -> Result<
    (Arc<dyn ProviderCommandConnection>, identity::RepositoryIdentity, domain::ChangeRequest),
    Error,
> {
    let (connection, repository) = resolve_provider_review_read_target(source, repository).await?;
    let request = connection.request(&repository, number).await?;
    if request.number != number {
        return Err(invalid(REVIEW_PAGE_NUMBER_INVALID));
    }
    if request.head_oid != expected_head {
        return Err(invalid("The review head changed. Refresh before loading more."));
    }
    Ok((connection, repository, request))
}

pub async fn load_provider_review_page_impl(
    source: &impl ProviderCommandSource,
    repository: ProviderRepository,
    number: u64,
    expected_head: String,
    section: ProviderReviewSection,
    cursor: String,
) -> Result<ProviderReviewPage, Error> {
    let (connection, repository, request) =
        open_provider_review_impl(source, &repository, number, &expected_head).await?;
    let cursor = page_cursor(Some(cursor))?;
    let page = match section {
        ProviderReviewSection::Files => {
            ProviderReviewPage::Files(connection.files(&repository, number, cursor).await?)
        }
        ProviderReviewSection::Comments => {
            ProviderReviewPage::Comments(connection.comments(&repository, number, cursor).await?)
        }
        ProviderReviewSection::Checks => ProviderReviewPage::Checks(
            connection.checks(&repository, &request, cursor, false).await?,
        ),
        ProviderReviewSection::Statuses => ProviderReviewPage::Statuses(
            connection.checks(&repository, &request, cursor, true).await?,
        ),
    };
    Ok(page)
}

pub async fn submit_provider_review_impl(
    source: &impl ProviderCommandSource,
    request: ProviderReviewSubmit,
) -> Result<ProviderReviewReceipt, Error> {
    let verdict = review_verdict(request.action);
    let (_, repository) = resolve_current_provider_repository(source, &request.repository).await?;
    source
        .submit_review(repository, request.number, request.expected_head, verdict, request.body)
        .await
}

pub async fn write_provider_review_comment_impl(
    source: &impl ProviderCommandSource,
    write: ProviderCommentWrite,
) -> Result<ProviderReviewReceipt, Error> {
    let connection = source.connection(&write.repository().connection_id).await?;
    connection.write_review_comment(write).await
}

pub async fn post_provider_issue_comment_impl(
    source: &impl ProviderCommandSource,
    request: ProviderIssueCommentRequest,
) -> Result<ProviderIssueCommentOutcome, Error> {
    let connection = source.connection(&request.repository.connection_id).await?;
    connection.post_issue_comment(request).await
}

pub async fn run_provider_pull_request_action_impl(
    source: &impl ProviderCommandSource,
    request: ProviderPullRequestActionRequest,
) -> Result<ProviderPullRequestActionReceipt, Error> {
    let (_, repository) = resolve_current_provider_repository(source, &request.repository).await?;
    source
        .pull_request_action(repository, request.number, request.expected_head, request.action)
        .await
}

pub async fn get_provider_job_log_impl(
    source: &impl ProviderCommandSource,
    request: ProviderJobLogRequest,
) -> Result<ProviderJobLog, Error> {
    let (connection, repository) =
        resolve_provider_review_read_target(source, &request.repository).await?;
    let log =
        connection.job_log(&repository, &request.check_id, request.search_query.as_deref()).await?;
    Ok(job_log_dto(log))
}
