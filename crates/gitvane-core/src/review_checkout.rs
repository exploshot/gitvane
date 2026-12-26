use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::time::SystemClock;
use shared_errors::{Error, Result};
use shared_types::forge_repository::normalized_remote_identity;
use shared_types::provider::{ProviderKind, ProviderRepository};
use shared_types::remote_clone::{CloneTransport, CloneUrl};
use shared_types::review_draft_ipc::{
    ReviewDraftDto, ReviewDraftVerdictDto, SubmitReviewDraftRequest,
};
use shared_types::{
    FetchOutcome, FetchRequest, PullRequestHeadSource, RefDeleteRequest, RemoteEntry,
};
use store::engine::REVIEW_DRAFTS;
use store::{
    DiffSide, PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_TABLE, RecordId,
    SqlStore, StoredProviderKind,
};
use workspace_runtime::automatic_review::running_reviews;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::pull_request_checkout::{
    PullRequestCheckoutInput, PullRequestCheckoutPlan, plan_pull_request_checkout,
};
use workspace_runtime::reads::ReadOperation;
pub use workspace_runtime::reads::default_remote_name;
use workspace_runtime::transport::TransportOperation;

use crate::cli_provider::require_draft_for_checkout_impl;
use crate::provider_commands::{
    ProviderCommandSource, repository_identity, resolve_current_provider_repository,
};
use crate::provider_service::ProviderService;
use crate::review_drafts::{
    review_draft_request, save_review_draft_impl, submit_review_draft_at_revision,
};
use crate::stack_journal::block_on;
use crate::stack_submission_session::session_credentials;

pub const PR_CHECKOUT_NO_REMOTE: &str =
    "This repository has no remote to fetch the pull request from";
const PR_CHECKOUT_ADDRESS: &str =
    "The provider reports no address GitVane can fetch this pull request from";
const GIT_SUFFIX: &str = ".git";
const HIDDEN_REPOSITORY_STATUS: [u16; 2] = [403, 404];
const WEB_SCHEME_PREFIX: &str = "http";
const BRANCH_SOURCE_PREFIX: &str = "+refs/heads/";
const REVIEW_BRANCHES: &str = "review branches";
const PR_NUMBER_UNREPRESENTABLE: &str =
    "stored pull request number is not representable as an unsigned index";
const REVIEW_SIDES: [&str; 2] = ["source", "target"];

pub async fn fetch_pull_request(
    session: &DashboardSession,
    path: PathBuf,
    request: FetchRequest,
) -> Result<FetchOutcome> {
    let credentials = session_credentials(session, &path, false)?;
    let settlement = session
        .transport(
            path,
            TransportOperation::Fetch { request },
            credentials,
            Arc::new(crate::team_document_endpoint::local_key_vault()),
            None,
        )
        .await;
    settlement.result?.into_fetch_remote()
}

pub async fn resolve_revision(
    session: &DashboardSession,
    path: PathBuf,
    revision: String,
) -> Result<String> {
    session.read(path, ReadOperation::ResolveRevision { revision }).await?.into_resolve_revision()
}

pub async fn plan_pull_request_fetch(
    session: &DashboardSession,
    path: &Path,
    provider: ProviderKind,
    number: u64,
    head_branch: Option<String>,
    expected_head: String,
) -> Result<PullRequestCheckoutPlan> {
    let remotes =
        session.read(path.to_path_buf(), ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let remote_name = default_remote_name(&remotes, None)
        .ok_or_else(|| Error::Validation { reason: PR_CHECKOUT_NO_REMOTE.to_owned() })?
        .to_owned();
    plan_pull_request_checkout(PullRequestCheckoutInput {
        provider,
        remote_name,
        number,
        head_branch,
        expected_head,
        head: PullRequestHeadSource::Unknown {},
        maintainers_can_edit: None,
    })
}

pub struct PullRequestToCheckOut {
    pub provider: ProviderKind,
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
    pub remote_name: Option<String>,
}

pub async fn plan_pull_request_for_checkout(
    source: &impl ProviderCommandSource,
    remotes: &[RemoteEntry],
    target: PullRequestToCheckOut,
) -> Result<PullRequestCheckoutPlan> {
    let PullRequestToCheckOut { provider, repository, number, expected_head, remote_name } = target;
    let (connection, repository) = resolve_current_provider_repository(source, &repository).await?;
    let identity = repository_identity(connection.scope(), &repository)?;
    let request = connection.request(&identity, number).await?;
    let branch = request.source.branch_name().map(str::to_owned);
    let base = remote_name.or_else(|| base_remote(remotes, &repository.web_url).map(str::to_owned));
    let fork_path =
        match (request.from_fork, request.source.full_path, request.source.repository_id) {
            (true, Some(path), _) => Some(path),
            (true, None, Some(id)) => match connection.repository_by_remote_id(&id).await {
                Ok(summary) => Some(summary.full_path),
                Err(Error::ProviderResponse { status_code, .. })
                    if HIDDEN_REPOSITORY_STATUS.contains(&status_code) =>
                {
                    None
                }
                Err(error) => return Err(error),
            },
            _ => None,
        };
    let head = match (request.from_fork, fork_path, &branch, &base) {
        (false, _, Some(branch), Some(remote)) => {
            PullRequestHeadSource::Tracked { remote: remote.clone(), branch: branch.clone() }
        }
        (true, Some(path), Some(branch), _) => PullRequestHeadSource::Fork {
            base_remote: base.clone(),
            base_path: repository.full_path.clone(),
            url: fork_web_url(&repository.web_url, &repository.full_path, &path)?,
            path,
            branch: branch.clone(),
        },
        _ => PullRequestHeadSource::Unknown {},
    };
    let head_branch = branch.filter(|_| !matches!(head, PullRequestHeadSource::Unknown {}));
    let remote_name = match base {
        Some(name) => name,
        None => web_clone_url(&repository.web_url)?,
    };
    plan_pull_request_checkout(PullRequestCheckoutInput {
        provider,
        remote_name,
        number,
        head_branch,
        expected_head,
        head,
        maintainers_can_edit: request.maintainers_can_edit,
    })
}

pub fn base_remote<'a>(remotes: &'a [RemoteEntry], web_url: &str) -> Option<&'a str> {
    let wanted = normalized_remote_identity(web_url)?;
    let (_, wanted_path) = wanted.split_once('/')?;
    let identity = |remote: &RemoteEntry| normalized_remote_identity(&remote.sanitized_url);
    if let Some(exact) = remotes.iter().find(|remote| identity(remote).as_ref() == Some(&wanted)) {
        return Some(&exact.name);
    }
    let aliases: Vec<&str> = remotes
        .iter()
        .filter(|remote| {
            !remote.sanitized_url.starts_with(WEB_SCHEME_PREFIX)
                && identity(remote).is_some_and(|held| {
                    held.split_once('/').is_some_and(|(_, path)| path == wanted_path)
                })
        })
        .map(|remote| remote.name.as_str())
        .collect();
    match (default_remote_name(remotes, None), aliases.as_slice()) {
        (Some(preferred), aliases) if aliases.contains(&preferred) => Some(preferred),
        (_, [only]) => Some(only),
        _ => None,
    }
}

fn web_clone_url(web_url: &str) -> Result<String> {
    let url = CloneUrl::try_from(format!("{web_url}{GIT_SUFFIX}"))?;
    if url.transport() != CloneTransport::Https {
        return Err(Error::Validation { reason: PR_CHECKOUT_ADDRESS.to_owned() });
    }
    Ok(url.into())
}

fn fork_web_url(base_web_url: &str, base_path: &str, fork_path: &str) -> Result<String> {
    let (root, _) = base_web_url
        .len()
        .checked_sub(base_path.len())
        .and_then(|start| base_web_url.split_at_checked(start))
        .filter(|(_, path)| path.eq_ignore_ascii_case(base_path))
        .ok_or_else(|| Error::Validation { reason: PR_CHECKOUT_ADDRESS.to_owned() })?;
    web_clone_url(&format!("{root}{fork_path}"))
}

pub async fn ensure_pull_request_head(
    session: &DashboardSession,
    path: PathBuf,
    number: u64,
    head: String,
    provider: impl Future<Output = Result<ProviderKind>>,
) -> Result<()> {
    match resolve_revision(session, path.clone(), head.clone()).await {
        Ok(_) => return Ok(()),
        Err(Error::RevisionNotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let plan = plan_pull_request_fetch(session, &path, provider.await?, number, None, head).await?;
    fetch_pull_request(session, path.clone(), plan.fetch).await?;
    resolve_revision(session, path, plan.expected_head).await.map(drop)
}

pub async fn fetch_recorded_base(
    session: &DashboardSession,
    store: &SqlStore,
    path: PathBuf,
    review_draft_id: &str,
    on_file: &[String],
) -> Result<()> {
    let id = RecordId::parse(review_draft_id)?;
    let comments = store.list_draft_comments(id.clone()).await?;
    if !comments.iter().any(|stored| {
        stored.comment.side == DiffSide::Original
            && !on_file.iter().any(|chosen| chosen == stored.comment.id.as_str())
    }) {
        return Ok(());
    }
    let missing =
        |table: &'static str| Error::RecordNotFound { table, detail: review_draft_id.to_owned() };
    let draft = store.find_review_draft(id).await?.ok_or_else(|| missing(REVIEW_DRAFTS.name()))?;
    let record = store
        .find_pull_request(draft.pull_request_id)
        .await?
        .ok_or_else(|| missing(PULL_REQUEST_TABLE))?;
    let branch = record.facts.base_ref_name.or(record.display.base_branch);
    let (Some(base), Some(branch)) = (record.base_oid, branch) else {
        return Ok(());
    };
    match resolve_revision(session, path.clone(), base.as_str().to_owned()).await {
        Err(Error::RevisionNotFound { .. }) => {}
        resolved => return resolved.map(drop),
    }
    let repository = store
        .find_provider_repository(record.provider_repository_id)
        .await?
        .ok_or_else(|| missing(PROVIDER_REPOSITORY_TABLE))?;
    let account = store
        .find_provider_account(repository.provider_account_id)
        .await?
        .ok_or_else(|| missing(PROVIDER_ACCOUNT_TABLE))?;
    let number = u64::try_from(record.number)
        .map_err(|_| Error::Validation { reason: PR_NUMBER_UNREPRESENTABLE.to_owned() })?;
    fetch_review_branches(
        session,
        &path,
        provider_kind_of(account.provider_kind),
        number,
        record.head_oid.as_str(),
        None,
        Some(&branch),
    )
    .await
}

pub(crate) fn provider_kind_of(kind: StoredProviderKind) -> ProviderKind {
    match kind {
        StoredProviderKind::GitHub => ProviderKind::GitHub,
        StoredProviderKind::GitLab => ProviderKind::GitLab,
        StoredProviderKind::Forgejo => ProviderKind::Forgejo,
    }
}

fn review_branch_ref(remote: &str, number: u64, side: &str) -> String {
    git_engine::review_branch_ref(remote, &format!("{number}-{side}"))
}

pub async fn fetch_review_branches(
    session: &DashboardSession,
    path: &Path,
    provider: ProviderKind,
    number: u64,
    head: &str,
    source: Option<&str>,
    target: Option<&str>,
) -> Result<()> {
    let mut fetch: Option<FetchRequest> = None;
    for (branch, side) in [source, target].into_iter().zip(REVIEW_SIDES) {
        let Some(branch) = branch else { continue };
        let plan = plan_pull_request_fetch(
            session,
            path,
            provider,
            number,
            Some(branch.to_owned()),
            head.to_owned(),
        )
        .await?;
        let remote = plan.fetch.remote_name;
        let destination = review_branch_ref(&remote, number, side);
        let refspec = format!("{BRANCH_SOURCE_PREFIX}{}:{destination}", plan.branch_name);
        fetch
            .get_or_insert_with(|| FetchRequest {
                remote_name: remote,
                refspecs: Vec::new(),
                prune: false,
                download_tags: false,
            })
            .refspecs
            .push(refspec);
    }
    if let Some(request) = fetch {
        fetch_pull_request(session, path.to_path_buf(), request).await?;
    }
    Ok(())
}

pub async fn forget_review_branches(
    session: &DashboardSession,
    path: &Path,
    common: &Path,
    only: Option<u64>,
) -> Result<()> {
    let running: Vec<_> = running_reviews(&session.store())?
        .into_iter()
        .filter(|(directory, _)| Path::new(directory) == common)
        .map(|(_, review)| Some(review.number))
        .collect();
    let repository = path
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.to_path_buf() })?
        .to_owned();
    let held =
        run_blocking(REVIEW_BRANCHES, move || git_engine::review_branches(&repository)).await?;
    for (ref_name, oid) in held {
        let number = review_number(&ref_name);
        if running.contains(&number) || only.is_some_and(|only| number != Some(only)) {
            continue;
        }
        let request =
            RefDeleteRequest { ref_name, expected_old_oid: Some(oid), allow_protected: false };
        session.mutate(path.to_path_buf(), MutationOperation::DeleteRef { request }).await?;
    }
    Ok(())
}

fn review_number(ref_name: &str) -> Option<u64> {
    let (_, name) = ref_name.rsplit_once('/')?;
    name.split_once('-')?.0.parse().ok()
}

pub struct DraftSubmission {
    pub path: PathBuf,
    pub draft: ReviewDraftDto,
    pub verdict: ReviewDraftVerdictDto,
    pub body: String,
    pub repository: ProviderRepository,
    pub number: u64,
    pub on_file: Vec<String>,
}

pub async fn submit_review_draft_for_checkout(
    session: &DashboardSession,
    store: Arc<SqlStore>,
    provider: Arc<ProviderService>,
    submission: DraftSubmission,
    admit: impl FnOnce() -> Result<()> + Send + 'static,
) -> Result<bool> {
    let DraftSubmission { path, draft, verdict, body, repository, number, on_file } = submission;
    let request = review_draft_request(draft, verdict, body, &SystemClock)?;
    let saved = save_review_draft_impl(&store, request).await?;
    let common = session.stack_identity(&path)?;
    let request = SubmitReviewDraftRequest { review_draft_id: saved.id, repository, number };
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |_, _| {
            block_on(async {
                require_draft_for_checkout_impl(&store, &common, &request.review_draft_id).await?;
                admit()?;
                let receipt = submit_review_draft_at_revision(
                    &store,
                    &*provider,
                    &SystemClock,
                    request,
                    saved.revision,
                    &on_file,
                )
                .await?;
                Ok(receipt.confirmed)
            })
        })
        .await
}
