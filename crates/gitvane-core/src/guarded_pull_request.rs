use std::collections::BTreeSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::auth::ApiToken;
use providers::transport::SpendCaller;
use shared_errors::{Error, PullRequestStartRejection, Result};
use shared_types::RemoteBranchReviewUnavailableReason;
use shared_types::multiplan::ProviderPrIdentity;
use store::{ProviderRepositoryRecord, RepositoryProviderLinkRecord, SqlStore};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::jobs::JobContext;
use workspace_runtime::multiplan_actions::link_pull_request;

use crate::cli_provider::{
    CreatedPullRequest, HeadlessConnection, LinkedAccount, PullRequestCreation,
};
use crate::new_pull_request::{PullRequestRequests, offered_text};
use crate::repository_provider_links::{
    ORIGIN_REMOTE_NAME, RemoteBranchReviewSnapshotOutcome, RepositoryLinkDiscovery,
    provider_origin_port, remote_matches_repository, repository_link_discovery,
    require_remote_url_linked, snapshot_remote_branch_review_at, start_refused,
};
use crate::stack_journal::block_on;

pub const REPOSITORY_MISMATCH: &str =
    "provider review repository does not match the linked checkout";
const REMOTE_REF_PREFIX: &str = "refs/remotes";
const DISCOVERY_OPERATION: &str = "pull_request_remote_discovery";
const REQUESTS_NOT_SET: &str = "reviewers or labels were not set";
const DESCRIPTION_OPERATION: &str = "pull_request_description";
const SNAPSHOT_OPERATION: &str = "pull_request_remote_branch_snapshot";

pub type GuardedOperation<T> = Box<dyn FnOnce(PathBuf, JobContext) -> Result<T> + Send>;

pub struct PullRequestProposal {
    pub head_branch: String,
    pub head_oid: String,
    pub base_branch: Option<String>,
    pub stack_parent: Option<String>,
    pub remote_name: Option<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

pub async fn discover_remotes(
    repository_path: &Path,
    canonical_git_dir: &Path,
) -> Result<RepositoryLinkDiscovery> {
    let repository_path = repository_path.to_path_buf();
    let canonical_git_dir = canonical_git_dir.to_path_buf();
    run_blocking(DISCOVERY_OPERATION, move || {
        repository_link_discovery(&repository_path, &canonical_git_dir)
    })
    .await
}

pub fn linked_remote_name(
    discovery: &RepositoryLinkDiscovery,
    (host, port, full_path): (&str, u16, &str),
    requested: Option<String>,
) -> Result<String> {
    let names: BTreeSet<&str> = discovery
        .identities
        .iter()
        .filter(|identity| match &requested {
            Some(name) => identity.remote_name == *name,
            None => remote_matches_repository(identity, host, port, full_path),
        })
        .map(|identity| identity.remote_name.as_str())
        .collect();
    if names.is_empty() {
        return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
    }
    preferred_remote(&names)
        .map(str::to_owned)
        .ok_or_else(|| start_refused(PullRequestStartRejection::RemoteAmbiguous))
}

pub(crate) fn preferred_remote<'a>(names: &BTreeSet<&'a str>) -> Option<&'a str> {
    match names.iter().collect::<Vec<_>>()[..] {
        [only] => Some(only),
        _ => names.get(ORIGIN_REMOTE_NAME).copied(),
    }
}

pub struct PreparedPullRequest {
    linked: LinkedAccount,
    connection: HeadlessConnection,
    creation: PullRequestCreation,
    canonical_git_dir: PathBuf,
    remote_name: String,
    plan_link: Option<PlanLink>,
    requests: PullRequestRequests,
}

pub struct PlanLink {
    pub multiplan_id: String,
    pub pr_key: String,
}

pub async fn linked_repository_link(
    sql: &SqlStore,
    canonical_git_dir: &Path,
    cached: &ProviderRepositoryRecord,
) -> Result<RepositoryProviderLinkRecord> {
    let mismatch = || Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() };
    let link = sql
        .find_repository_provider_link_by_provider_repository(cached.id.clone())
        .await?
        .ok_or_else(mismatch)?;
    let local =
        sql.find_repository(link.local_repository_id.clone()).await?.ok_or_else(mismatch)?;
    if canonical_git_dir.to_str() != Some(local.canonical_git_dir.as_str()) {
        return Err(mismatch());
    }
    Ok(link)
}

pub async fn guarded_provider_write<T, Fut, Failure, WriteFut>(
    sql: Arc<SqlStore>,
    expected_link: RepositoryProviderLinkRecord,
    cached: ProviderRepositoryRecord,
    write: impl FnOnce() -> WriteFut + Send + 'static,
    lease: impl FnOnce(GuardedOperation<T>) -> Fut,
) -> std::result::Result<T, Failure>
where
    T: Send + 'static,
    Fut: Future<Output = std::result::Result<T, Failure>>,
    WriteFut: Future<Output = Result<T>>,
{
    let operation: GuardedOperation<T> = Box::new(move |_: PathBuf, context: JobContext| {
        context.checkpoint()?;
        let _guard =
            block_on(sql.lock_provider_repository(expected_link.provider_repository_id.clone()))?;
        let current_link = block_on(sql.find_repository_provider_link_by_local_repository(
            expected_link.local_repository_id.clone(),
        ))?;
        let current_repository =
            block_on(sql.find_provider_repository(expected_link.provider_repository_id.clone()))?;
        if current_link.as_ref() != Some(&expected_link)
            || current_repository.as_ref() != Some(&cached)
        {
            return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() });
        }
        context.checkpoint()?;
        block_on(write())
    });
    lease(operation).await
}

impl PreparedPullRequest {
    pub async fn prepare(
        sql: &Arc<SqlStore>,
        linked: LinkedAccount,
        token: Option<ApiToken>,
        canonical_git_dir: PathBuf,
        discovery: Option<RepositoryLinkDiscovery>,
        proposal: PullRequestProposal,
    ) -> Result<Self> {
        let connection = linked.connect(sql, token, SpendCaller::Cli)?;
        let base_branch = match proposal.base_branch.or(proposal.stack_parent) {
            Some(base) => base,
            None => linked.default_branch(sql, &connection).await?,
        };
        if proposal.head_branch == base_branch {
            return Err(start_refused(PullRequestStartRejection::DefaultBranch));
        }
        let discovery = match discovery {
            Some(discovery) => discovery,
            None => {
                let git_dir = canonical_git_dir.clone();
                run_blocking(DISCOVERY_OPERATION, move || {
                    let git_dir_text = git_dir.to_str().ok_or_else(|| {
                        Error::RepositoryPathUnavailable { path: git_dir.clone() }
                    })?;
                    let checkout = git_engine::checkout_of_git_directory(git_dir_text)?;
                    repository_link_discovery(&checkout, &git_dir)
                })
                .await?
            }
        };
        let repository = (
            linked.account.host.as_str(),
            provider_origin_port(&linked.account.origin)?,
            linked.full_path.as_str(),
        );
        let remote_name = linked_remote_name(&discovery, repository, proposal.remote_name)?;
        let remote_ref = format!("{REMOTE_REF_PREFIX}/{remote_name}/{}", proposal.head_branch);
        let git_dir = canonical_git_dir.clone();
        let snapshot = run_blocking(SNAPSHOT_OPERATION, move || {
            snapshot_remote_branch_review_at(&git_dir, remote_ref)
        })
        .await?;
        let snapshot = match snapshot {
            RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) => snapshot,
            RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
            ) => return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch)),
            RemoteBranchReviewSnapshotOutcome::Unavailable(_) => {
                return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
            }
        };
        if snapshot.observed_oid != proposal.head_oid {
            return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch));
        }
        require_remote_url_linked(
            &snapshot.remote_url,
            linked.account.host.as_str(),
            &linked.account.origin,
            &linked.full_path,
        )?;
        let creation = PullRequestCreation {
            head_branch: proposal.head_branch,
            base_branch,
            head_oid: proposal.head_oid,
            title: proposal.title,
            body: proposal.body,
            draft: proposal.draft,
        };
        Ok(Self {
            linked,
            connection,
            creation,
            canonical_git_dir,
            remote_name,
            plan_link: None,
            requests: PullRequestRequests::default(),
        })
    }

    pub async fn describe_from_repository(&mut self, checkout: &Path) -> Result<()> {
        let checkout = checkout.to_path_buf();
        let remote = self.remote_name.clone();
        let head = self.creation.head_branch.clone();
        let base = self.creation.base_branch.clone();
        let kind = self.linked.profile.account.kind;
        self.creation.body = run_blocking(DESCRIPTION_OPERATION, move || {
            offered_text(&checkout, (&remote, &remote), &head, Some(&base), kind)
                .map(|text| text.body)
        })
        .await?;
        Ok(())
    }

    pub fn with_requests(mut self, requests: PullRequestRequests) -> Self {
        self.requests = requests;
        self
    }

    pub fn with_plan_link(mut self, plan_link: PlanLink) -> Self {
        self.plan_link = Some(plan_link);
        self
    }

    pub fn creation(&self) -> &PullRequestCreation {
        &self.creation
    }

    pub fn repository(&self) -> &str {
        &self.linked.full_path
    }

    pub async fn create<Fut, Failure>(
        self,
        sql: &Arc<SqlStore>,
        lease: impl FnOnce(GuardedOperation<CreatedPullRequest>) -> Fut,
    ) -> std::result::Result<CreatedPullRequest, Failure>
    where
        Fut: Future<Output = std::result::Result<CreatedPullRequest, Failure>>,
        Failure: From<Error>,
    {
        let cached = self.linked.cached_repository(sql).await?;
        let expected_link = linked_repository_link(sql, &self.canonical_git_dir, &cached).await?;
        let write_sql = Arc::clone(sql);
        let linked_repository = cached.clone();
        guarded_provider_write(
            Arc::clone(sql),
            expected_link,
            cached,
            move || async move {
                let mut created = self
                    .linked
                    .create_pull_request(&write_sql, &self.connection, &self.creation)
                    .await?;
                if let Some(number) = created.number
                    && !self.requests.is_empty()
                    && let Err(error) = self
                        .linked
                        .request_for(
                            &write_sql,
                            &self.connection,
                            number,
                            &self.creation.head_oid,
                            &self.requests,
                        )
                        .await
                {
                    created.detail = Some(format!("{REQUESTS_NOT_SET}: {error}"));
                }
                if let (Some(plan), Some(remote_id)) = (self.plan_link, created.remote_id.clone()) {
                    link_pull_request(
                        &write_sql,
                        &plan.multiplan_id,
                        &plan.pr_key,
                        ProviderPrIdentity {
                            provider_account_id: linked_repository
                                .provider_account_id
                                .as_str()
                                .to_owned(),
                            repository_remote_id: linked_repository.remote_repository_id,
                            remote_pull_request_id: remote_id,
                        },
                    )
                    .map_err(|source| Error::PullRequestCreatedLinkFailed {
                        created: created_description(&created),
                        source: Box::new(source),
                    })?;
                }
                Ok(created)
            },
            lease,
        )
        .await
    }
}

fn created_description(created: &CreatedPullRequest) -> String {
    [created.number.map(|number| format!("#{number}")), created.web_url.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}
