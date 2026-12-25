use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderProfile, ProviderRequestState};
use shared_types::pull_request_ipc::NormalizedPullRequest;
use shared_types::{
    BranchCreateRequest, BranchFastForwardRequest, CheckoutRequest, FetchRequest, PrQueryState,
    RefDeleteRequest, Stack, StackListing, StackProviderBinding, WorkspaceReview,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::transport::TransportOperation;

use git_engine::RepositoryCredentials;
use providers::contract::auth::ApiToken;

use crate::provider_service::ProviderService;

use crate::guarded_pull_request::preferred_remote;
use crate::pull_requests::{cached_pull_requests, normalize_pull_request};
use crate::repository_provider_links::{RepositoryLinkDiscovery, resolve_forward_link};
use crate::repository_pull_requests::{LinkPlan, NotLinkedReason, link_discovery, plan_link};
use crate::review_analysis::resolve_review_repository_record;
use crate::stack_commands::{
    self, LOCAL_BRANCH_REF_PREFIX, STACK_SERVICES, StackAdoptionRequest, StackJobContext,
};
use crate::stack_convert::stored_provider_kind_to_dto;
use crate::stack_panel::{adopt_candidate, find_submission_provider, read_stack_listing};
use crate::stack_provider_binding::bind_best_effort;
use crate::stack_submission::SubmissionProvider;
use crate::stack_submission_session::{
    CredentialWarningSink, SingleSourceCredentials, session_credentials,
};
use crate::team_document_endpoint::local_key_vault;

pub const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";
const REMOTE_STACK_ADOPT_PLAN: &str = "remote_stack_adopt_plan";
const REMOTE_STACK_BRANCH_MISSING: &str = "a stacked pull request has no head or base branch";
const REMOTE_STACK_REMOTE_MISSING: &str =
    "no remote of this repository matches the linked repository";
const REMOTE_STACK_ACCOUNT_MISSING: &str = "the linked provider account is missing";
const REMOTE_STACK_REMOTE_NAME_INVALID: &str = "the remote name is not a plain remote name";
const REMOTE_STACK_NOT_ADOPTABLE: &str =
    "the remote stack's branches do not form a stack candidate locally";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStackBranch {
    pub branch_name: String,
    pub number: i32,
    pub title: String,
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStack {
    pub trunk_branch: String,
    pub branches: Vec<RemoteStackBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteStackGap {
    Unlinked(NotLinkedReason),
    AmbiguousRemotes,
    CacheNotSynced,
    CacheIncomplete,
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteStackReadout {
    pub remote_name: Option<String>,
    pub stacks: Vec<RemoteStack>,
    pub gap: Option<RemoteStackGap>,
}

impl RemoteStackReadout {
    fn gap(gap: RemoteStackGap) -> Self {
        Self { remote_name: None, stacks: Vec::new(), gap: Some(gap) }
    }
}

pub fn pull_request_parents<'a: 'b, 'b, I>(
    pull_request: &'b NormalizedPullRequest,
    open_pull_requests: I,
) -> impl Iterator<Item = &'a NormalizedPullRequest> + 'b
where
    I: IntoIterator<Item = &'a NormalizedPullRequest>,
    I::IntoIter: 'b,
{
    let base = pull_request.display.base_branch.as_deref();
    open_pull_requests.into_iter().filter(move |parent| {
        base.is_some()
            && parent.id != pull_request.id
            && parent.display.head_branch.as_deref() == base
    })
}

fn chain_ending_at<'a>(
    leaf: &'a NormalizedPullRequest,
    open_pull_requests: &[&'a NormalizedPullRequest],
) -> Vec<&'a NormalizedPullRequest> {
    let mut chain = vec![leaf];
    let mut tip = leaf;
    while let Some(parent) = pull_request_parents(tip, open_pull_requests.iter().copied())
        .find(|parent| chain.iter().all(|seen| seen.id != parent.id))
    {
        chain.push(parent);
        tip = parent;
    }
    chain.reverse();
    chain
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackMember {
    pub number: u64,
    pub branch: String,
    pub title: String,
    pub state: PrQueryState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestStack {
    pub path: Vec<StackMember>,
    pub others: Vec<StackMember>,
}

fn open_chains(all: &[NormalizedPullRequest]) -> Vec<Vec<&NormalizedPullRequest>> {
    let open: Vec<&NormalizedPullRequest> = all
        .iter()
        .filter(|pull_request| {
            pull_request.state == PrQueryState::Open
                && pull_request.display.head_branch.is_some()
                && pull_request.display.base_branch.is_some()
        })
        .collect();
    let parents: BTreeSet<&str> = open
        .iter()
        .flat_map(|pull_request| pull_request_parents(pull_request, open.iter().copied()))
        .map(|parent| parent.id.as_str())
        .collect();
    open.iter()
        .copied()
        .filter(|pull_request| !parents.contains(pull_request.id.as_str()))
        .map(|leaf| chain_ending_at(leaf, &open))
        .collect()
}

fn targeting(all: &[NormalizedPullRequest], branch: Option<&str>) -> usize {
    all.iter().filter(|other| other.display.base_branch.as_deref() == branch).count()
}

fn with_settled_layers<'a>(
    mut chain: Vec<&'a NormalizedPullRequest>,
    all: &'a [NormalizedPullRequest],
) -> Vec<&'a NormalizedPullRequest> {
    while let Some(base) = chain.first().and_then(|root| root.display.base_branch.as_deref()) {
        let mut below =
            all.iter().filter(|other| other.display.head_branch.as_deref() == Some(base));
        let (Some(parent), None) = (below.next(), below.next()) else {
            break;
        };
        let merges_a_trunk =
            targeting(all, Some(base)) > targeting(all, parent.display.base_branch.as_deref());
        if parent.state == PrQueryState::Open
            || merges_a_trunk
            || chain.iter().any(|seen| seen.id == parent.id)
        {
            break;
        }
        chain.insert(0, parent);
    }
    chain
}

fn stack_paths(all: &[NormalizedPullRequest]) -> Vec<Vec<&NormalizedPullRequest>> {
    open_chains(all)
        .into_iter()
        .map(|chain| with_settled_layers(chain, all))
        .filter(|chain| chain.len() > 1)
        .collect()
}

fn member(pull_request: &NormalizedPullRequest) -> Result<StackMember> {
    let missing = || Error::Validation { reason: REMOTE_STACK_BRANCH_MISSING.to_owned() };
    Ok(StackMember {
        number: u64::try_from(pull_request.number).map_err(|_| missing())?,
        branch: pull_request.display.head_branch.clone().ok_or_else(missing)?,
        title: pull_request.title.clone(),
        state: pull_request.state.clone(),
    })
}

pub fn pull_request_stacks(
    all: &[NormalizedPullRequest],
    number: u64,
) -> Result<Vec<PullRequestStack>> {
    let paths = stack_paths(all);
    paths
        .iter()
        .filter(|path| path.iter().any(|layer| u64::try_from(layer.number) == Ok(number)))
        .map(|path| {
            let mut listed: BTreeSet<&str> = path.iter().map(|layer| layer.id.as_str()).collect();
            let others = paths
                .iter()
                .filter(|other| other.first().map(|root| &root.id) == path.first().map(|r| &r.id))
                .flatten()
                .filter(|layer| listed.insert(layer.id.as_str()))
                .map(|layer| member(layer))
                .collect::<Result<_>>()?;
            let path = path.iter().map(|layer| member(layer)).collect::<Result<_>>()?;
            Ok(PullRequestStack { path, others })
        })
        .collect()
}

pub fn mark_stacks<'a>(
    shown: impl IntoIterator<Item = &'a mut NormalizedPullRequest>,
    all: &[NormalizedPullRequest],
) {
    let mut places: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for path in stack_paths(all) {
        for (index, layer) in path.iter().enumerate() {
            let place = places.entry(layer.id.as_str()).or_insert((index + 1, path.len()));
            place.1 = place.1.max(path.len());
        }
    }
    for pull_request in shown {
        let Some((position, size)) = places.get(pull_request.id.as_str()) else {
            continue;
        };
        if pull_request.display.stack_position.is_none() {
            pull_request.display.stack_position = i64::try_from(*position).ok();
            pull_request.display.stack_size = i64::try_from(*size).ok();
        }
    }
}

pub async fn review_stacks(
    review: &WorkspaceReview,
    store: &store::SqlStore,
    provider: &ProviderService,
) -> Result<Vec<PullRequestStack>> {
    let (account, repository, _) =
        match resolve_review_repository_record(review, store, provider).await {
            Ok(found) => found,
            Err(Error::RecordNotFound { .. }) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
    let scope = store::PullRequestSyncScope {
        provider_account_id: account.id,
        provider_repository_id: repository.id,
    };
    pull_request_stacks(&cached_pull_requests(store, scope).await?, review.number)
}

fn remote_stack(chain: &[&NormalizedPullRequest]) -> Result<RemoteStack> {
    let missing = || Error::Validation { reason: REMOTE_STACK_BRANCH_MISSING.to_owned() };
    let root = chain.first().ok_or_else(missing)?;
    let trunk_branch = root.display.base_branch.clone().ok_or_else(missing)?;
    let branches = chain
        .iter()
        .map(|pull_request| {
            Ok(RemoteStackBranch {
                branch_name: pull_request.display.head_branch.clone().ok_or_else(missing)?,
                number: pull_request.number,
                title: pull_request.title.clone(),
                author: pull_request.author.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RemoteStack { trunk_branch, branches })
}

pub fn chain_remote_stacks(all_open: &[NormalizedPullRequest]) -> Result<Vec<RemoteStack>> {
    open_chains(all_open)
        .into_iter()
        .filter(|chain| chain.len() > 1)
        .map(|chain| remote_stack(&chain))
        .collect()
}

pub fn remote_only_stacks(
    open_pull_requests: &[NormalizedPullRequest],
    listing: &StackListing,
) -> Result<Vec<RemoteStack>> {
    let local: Vec<BTreeSet<&str>> = listing
        .stacks
        .iter()
        .chain(listing.candidates.iter().map(|candidate| &candidate.stack))
        .map(|stack| stack.nodes.iter().map(|node| node.branch_name.as_str()).collect())
        .collect();
    Ok(chain_remote_stacks(open_pull_requests)?
        .into_iter()
        .filter(|remote| {
            !local.iter().any(|names| {
                remote.branches.iter().all(|branch| names.contains(branch.branch_name.as_str()))
            })
        })
        .collect())
}

pub fn read_remote_stacks(
    cached: &Result<CachedOpenPullRequests>,
    listing: &StackListing,
) -> RemoteStackReadout {
    match cached {
        Ok(cached) => match cached_remote_stacks(cached, listing) {
            Ok(readout) => readout,
            Err(error) => RemoteStackReadout::gap(RemoteStackGap::Failed(error.to_string())),
        },
        Err(error) => RemoteStackReadout::gap(RemoteStackGap::Failed(error.to_string())),
    }
}

fn linked_remote_name(
    discovery: &RepositoryLinkDiscovery,
    host: &str,
    full_path: &str,
) -> Result<Option<String>> {
    let names: BTreeSet<&str> = discovery
        .identities
        .iter()
        .filter(|identity| {
            identity.host.eq_ignore_ascii_case(host)
                && identity.full_path.eq_ignore_ascii_case(full_path)
        })
        .map(|identity| identity.remote_name.as_str())
        .collect();
    if names.is_empty() {
        return Err(Error::Validation { reason: REMOTE_STACK_REMOTE_MISSING.to_owned() });
    }
    Ok(preferred_remote(&names).map(str::to_owned))
}

pub enum CachedOpenPullRequests {
    Unavailable(RemoteStackReadout),
    Ready {
        remote_name: String,
        provider: ProviderKind,
        repository: store::ProviderRepositoryRecord,
        open: Vec<store::PullRequestRecord>,
        gap: Option<RemoteStackGap>,
    },
}

pub async fn read_cached_open_pull_requests(
    store: &store::SqlStore,
    path: PathBuf,
) -> Result<CachedOpenPullRequests> {
    let unavailable = |gap| Ok(CachedOpenPullRequests::Unavailable(RemoteStackReadout::gap(gap)));
    let discovery = link_discovery(&path).await?;
    let outcome = resolve_forward_link(store, discovery.clone()).await?;
    let repository = match plan_link(outcome.resolution) {
        LinkPlan::Local => {
            return Ok(CachedOpenPullRequests::Unavailable(RemoteStackReadout::default()));
        }
        LinkPlan::NotLinked(NotLinkedReason::UnverifiedCandidate) => {
            return unavailable(RemoteStackGap::CacheNotSynced);
        }
        LinkPlan::NotLinked(reason) => return unavailable(RemoteStackGap::Unlinked(reason)),
        LinkPlan::Ambiguous(_) => return unavailable(RemoteStackGap::AmbiguousRemotes),
        LinkPlan::Connect { repository, .. } => repository,
    };
    let Some(remote_name) =
        linked_remote_name(&discovery, &repository.host, &repository.full_path)?
    else {
        return unavailable(RemoteStackGap::AmbiguousRemotes);
    };
    let account = store::RecordId::parse(&repository.provider_account_id)?;
    let cached = store
        .find_provider_repositories_by_accounts_and_full_path(
            vec![account.clone()],
            repository.full_path.clone(),
        )
        .await?;
    let Some(record) = cached.into_iter().next() else {
        return unavailable(RemoteStackGap::CacheNotSynced);
    };
    let provider = store
        .find_provider_account(account)
        .await?
        .ok_or_else(|| Error::Validation { reason: REMOTE_STACK_ACCOUNT_MISSING.to_owned() })?
        .provider_kind;
    let snapshot = store
        .read_pull_request_cache_filtered(
            store::PullRequestSyncScope {
                provider_account_id: record.provider_account_id.clone(),
                provider_repository_id: record.id.clone(),
            },
            Some(store::PullRequestState::Open),
            None,
        )
        .await?;
    let gap = match &snapshot.state {
        None => Some(RemoteStackGap::CacheNotSynced),
        Some(state)
            if snapshot.next_cursor.is_some()
                || !matches!(state.status, store::PullRequestSyncStatus::Complete) =>
        {
            Some(RemoteStackGap::CacheIncomplete)
        }
        Some(_) => None,
    };
    Ok(CachedOpenPullRequests::Ready {
        remote_name,
        provider: stored_provider_kind_to_dto(provider),
        repository: record,
        open: snapshot.items,
        gap,
    })
}

fn cached_remote_stacks(
    cached: &CachedOpenPullRequests,
    listing: &StackListing,
) -> Result<RemoteStackReadout> {
    let (remote_name, open, gap) = match cached {
        CachedOpenPullRequests::Unavailable(readout) => return Ok(readout.clone()),
        CachedOpenPullRequests::Ready { remote_name, open, gap, .. } => (remote_name, open, gap),
    };
    let open: Vec<NormalizedPullRequest> =
        open.iter().cloned().map(normalize_pull_request).collect();
    Ok(RemoteStackReadout {
        remote_name: Some(remote_name.clone()),
        stacks: remote_only_stacks(&open, listing)?,
        gap: gap.clone(),
    })
}

pub fn bind_cached_pull_requests(stack: &mut Stack, cached: &CachedOpenPullRequests) {
    let CachedOpenPullRequests::Ready { provider, repository, open, .. } = cached else {
        return;
    };
    for node in stack.nodes.iter_mut().filter(|node| node.provider_binding.is_none()) {
        let mut heads = open
            .iter()
            .filter(|record| record.facts.head_ref_name.as_deref() == Some(&node.branch_name));
        let (Some(record), None) = (heads.next(), heads.next()) else {
            continue;
        };
        let (Some(target), Ok(number)) =
            (record.facts.base_ref_name.clone(), u64::try_from(record.number))
        else {
            continue;
        };
        node.provider_binding = Some(StackProviderBinding {
            provider: *provider,
            account_id: repository.provider_account_id.as_str().to_owned(),
            remote_repository_id: repository.remote_repository_id.clone(),
            source_repository_id: None,
            change_request_number: number,
            last_seen_head_oid: record.head_oid.as_str().to_owned(),
            target_branch: target,
            state: ProviderRequestState::Open,
        });
    }
}

pub async fn adopt_remote_stack(
    session: &DashboardSession,
    path: PathBuf,
    remote_name: String,
    branches: Vec<String>,
    warnings: CredentialWarningSink,
) -> Result<Stack> {
    let credentials = SingleSourceCredentials(session_credentials(session, &path, false)?);
    adopt_remote_stack_with(
        session,
        path,
        remote_name,
        branches,
        Arc::new(credentials),
        stored_provider_token(),
        warnings,
    )
    .await
}

pub async fn adopt_remote_stack_with(
    session: &DashboardSession,
    path: PathBuf,
    remote_name: String,
    branches: Vec<String>,
    credentials: Arc<dyn RepositoryCredentials>,
    provider_token: ProviderTokenResolver,
    warnings: CredentialWarningSink,
) -> Result<Stack> {
    let repo_path =
        refresh_member_heads(session, &path, &remote_name, &branches, credentials, &warnings)
            .await?;
    let operations = run_blocking(REMOTE_STACK_ADOPT_PLAN, {
        let (remote_name, branches) = (remote_name.clone(), branches.clone());
        move || adoption_mutations(&repo_path, &remote_name, &branches)
    })
    .await?;
    for operation in operations {
        session.mutate(path.clone(), operation).await?;
    }
    let listing = read_stack_listing(session, path.clone()).await?;
    let candidate_id = find_remote_stack_candidate_id(&listing, &branches)?;
    match linked_provider_with(session, path.clone(), provider_token, Arc::clone(&warnings)).await {
        Some(provider) => {
            let store = session.store();
            let repo_path = stack_commands::path_to_utf8_owned(&path)?;
            session
                .stack_mutation(
                    path,
                    MutationInterruption::Unsupported,
                    move |canonical, context| {
                        adopt_and_bind_impl(
                            &store,
                            provider.as_ref(),
                            &repo_path,
                            &canonical,
                            candidate_id,
                            &context,
                            &warnings,
                        )
                    },
                )
                .await
        }
        None => adopt_candidate(session, path, candidate_id, None).await,
    }
}

fn find_remote_stack_candidate_id(listing: &StackListing, branches: &[String]) -> Result<String> {
    listing
        .candidates
        .iter()
        .find(|candidate| {
            let names: BTreeSet<&str> =
                candidate.stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
            branches.iter().all(|branch| names.contains(branch.as_str()))
        })
        .map(|candidate| candidate.stack.id.as_str().to_owned())
        .ok_or_else(|| Error::Validation { reason: REMOTE_STACK_NOT_ADOPTABLE.to_owned() })
}

pub async fn checkout_remote_tip(
    session: &DashboardSession,
    path: PathBuf,
    remote_name: String,
    branch_name: String,
    warnings: CredentialWarningSink,
) -> Result<()> {
    let branches = [branch_name];
    let credentials =
        Arc::new(SingleSourceCredentials(session_credentials(session, &path, false)?));
    let repo_path =
        refresh_member_heads(session, &path, &remote_name, &branches, credentials, &warnings)
            .await?;
    let [branch_name] = branches;
    let target = tracking_ref(&remote_name, &branch_name)?;
    run_blocking(REMOTE_STACK_ADOPT_PLAN, move || {
        remote_head(&repo_path, &remote_name, &branch_name)
    })
    .await?;
    session
        .mutate(path, MutationOperation::Checkout { request: CheckoutRequest { target } })
        .await?;
    Ok(())
}

async fn refresh_member_heads(
    session: &DashboardSession,
    path: &Path,
    remote_name: &str,
    branches: &[String],
    credentials: Arc<dyn RepositoryCredentials>,
    warnings: &CredentialWarningSink,
) -> Result<String> {
    for branch in branches {
        tracking_ref(remote_name, branch)?;
    }
    let repo_path = stack_commands::path_to_utf8_owned(path)?;
    let (drop_path, drop_remote, drop_branches) =
        (repo_path.clone(), remote_name.to_owned(), branches.to_vec());
    session
        .stack_mutation(path.to_path_buf(), MutationInterruption::Unsupported, move |_, context| {
            context.checkpoint()?;
            drop_stale_tracking_refs(&drop_path, &drop_remote, &drop_branches)
        })
        .await?;
    fetch_member_heads(session, path, remote_name, branches, credentials, warnings).await?;
    Ok(repo_path)
}

fn tracking_ref(remote_name: &str, branch_name: &str) -> Result<String> {
    if remote_name.is_empty() || remote_name.contains('/') {
        return Err(Error::Validation { reason: REMOTE_STACK_REMOTE_NAME_INVALID.to_owned() });
    }
    let tracking = format!("{REMOTE_BRANCH_REF_PREFIX}{remote_name}/{branch_name}");
    git_engine::validated_fetch_refspec(&format!(
        "+{LOCAL_BRANCH_REF_PREFIX}{branch_name}:{tracking}"
    ))?;
    Ok(tracking)
}

fn remote_head(repo_path: &str, remote_name: &str, branch: &str) -> Result<String> {
    git_engine::resolve_revision(repo_path, &tracking_ref(remote_name, branch)?).map_err(|error| {
        match error {
            Error::RevisionNotFound { .. } => Error::RemoteBranchUnavailable {
                branch_name: branch.to_owned(),
                remote_name: remote_name.to_owned(),
            },
            other => other,
        }
    })
}

fn drop_stale_tracking_refs(repo_path: &str, remote_name: &str, branches: &[String]) -> Result<()> {
    for branch in branches {
        let ref_name = tracking_ref(remote_name, branch)?;
        match git_engine::resolve_revision(repo_path, &ref_name) {
            Ok(_) => {
                git_engine::delete_ref(
                    repo_path,
                    &RefDeleteRequest { ref_name, expected_old_oid: None, allow_protected: false },
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )?;
            }
            Err(Error::RevisionNotFound { .. }) => {}
            Err(other) => return Err(other),
        }
    }
    Ok(())
}

pub fn member_fetch_request(remote_name: &str, branches: &[String]) -> Result<FetchRequest> {
    let refspecs = branches
        .iter()
        .map(|branch| {
            Ok(format!("+{LOCAL_BRANCH_REF_PREFIX}{branch}:{}", tracking_ref(remote_name, branch)?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(FetchRequest {
        remote_name: remote_name.to_owned(),
        refspecs,
        prune: false,
        download_tags: false,
    })
}

async fn fetch_member_heads(
    session: &DashboardSession,
    path: &Path,
    remote_name: &str,
    branches: &[String],
    credentials: Arc<dyn RepositoryCredentials>,
    warnings: &CredentialWarningSink,
) -> Result<()> {
    let request = member_fetch_request(remote_name, branches)?;
    let settlement = session
        .transport(
            path.to_path_buf(),
            TransportOperation::Fetch { request },
            credentials.for_repository(path, Arc::default()),
            Arc::new(local_key_vault()),
            None,
        )
        .await;
    if let Some(warning) = settlement.warning {
        warnings(warning);
    }
    settlement.result?.into_fetch_remote()?;
    Ok(())
}

pub type ProviderTokenResolver =
    Box<dyn FnOnce(&ProviderProfile) -> Result<Option<ApiToken>> + Send>;

fn stored_provider_token() -> ProviderTokenResolver {
    Box::new(|_| Ok(None))
}

pub async fn linked_provider(
    session: &DashboardSession,
    path: PathBuf,
    warnings: CredentialWarningSink,
) -> Option<Arc<dyn SubmissionProvider>> {
    linked_provider_with(session, path, stored_provider_token(), warnings).await
}

async fn linked_provider_with(
    session: &DashboardSession,
    path: PathBuf,
    provider_token: ProviderTokenResolver,
    warnings: CredentialWarningSink,
) -> Option<Arc<dyn SubmissionProvider>> {
    match find_submission_provider(session, path, provider_token, Arc::clone(&warnings)).await {
        Ok(provider) => provider,
        Err(error) => {
            warnings(error.to_string());
            None
        }
    }
}

pub fn adopt_and_bind_impl(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    canonical: &Path,
    candidate_id: String,
    context: &dyn StackJobContext,
    warnings: &CredentialWarningSink,
) -> Result<Stack> {
    let adopted = stack_commands::adopt_stack_candidate_impl(
        &STACK_SERVICES,
        Arc::clone(store),
        repo_path.to_owned(),
        StackAdoptionRequest { candidate_id, into_stack_id: None, trunk_branch: None },
        canonical.to_path_buf(),
        context,
    )?;
    Ok(bind_best_effort(store, provider, repo_path, adopted, warnings))
}

fn adoption_mutations(
    repo_path: &str,
    remote_name: &str,
    branches: &[String],
) -> Result<Vec<MutationOperation>> {
    let mut operations = Vec::new();
    for branch in branches {
        let remote_oid = remote_head(repo_path, remote_name, branch)?;
        match git_engine::resolve_revision(repo_path, &format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"))
        {
            Ok(local_oid) if local_oid == remote_oid => {}
            Ok(local_oid) => operations.extend(reconcile_local_branch(
                repo_path,
                branch,
                &local_oid,
                &remote_oid,
            )?),
            Err(Error::RevisionNotFound { .. }) => {
                operations.push(MutationOperation::CreateBranch {
                    request: BranchCreateRequest {
                        start_point: remote_oid,
                        branch_name: branch.clone(),
                    },
                });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(operations)
}

fn reconcile_local_branch(
    repo_path: &str,
    branch: &str,
    local_oid: &str,
    remote_oid: &str,
) -> Result<Option<MutationOperation>> {
    let divergence = git_engine::branch_divergences(
        repo_path,
        remote_oid,
        std::slice::from_ref(&local_oid.to_owned()),
    )?;
    match divergence.as_slice() {
        [Some((_, 0))] => Ok(None),
        [Some((0, _))] => Ok(Some(MutationOperation::FastForwardBranch {
            request: BranchFastForwardRequest {
                branch_name: branch.to_owned(),
                target: Some(remote_oid.to_owned()),
                expected_tip_oid: Some(local_oid.to_owned()),
            },
        })),
        [Some((ahead, behind))] => Err(Error::RemoteBranchDiverged {
            branch_name: branch.to_owned(),
            ahead: *ahead,
            behind: *behind,
        }),
        _ => Err(Error::RevisionInvalid { revision: local_oid.to_owned() }),
    }
}
